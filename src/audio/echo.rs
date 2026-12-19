use super::{BLOCK, DELAY, PACKET_FRAMES, PlaybackEcho, RATE, dot};
use aec3::{nodes::audio::AudioFormat, pipelines::linear};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EchoMode {
    #[default]
    Classic,
    Subtract,
    Aec3,
    Nlms,
}

#[derive(Default)]
pub(super) struct Processor {
    mode: EchoMode,
    generation: usize,
    classic: Option<PlaybackEcho>,
    alignment: Alignment,
    previous: Option<(usize, f32)>,
    nlms: Nlms,
    adaptive: Option<linear::LinearPipeline>,
}

impl Processor {
    pub(super) fn select(&mut self, mode: EchoMode, generation: usize) {
        if (self.mode, self.generation) == (mode, generation) {
            return;
        }
        *self = Self {
            mode,
            generation,
            ..Self::default()
        };
        if mode == EchoMode::Aec3 {
            let format = AudioFormat::ten_ms(RATE, 1);
            self.adaptive = linear::builder(format, format)
                .enable_gain_controller2(false)
                .enable_noise_suppression(false)
                .enable_post_filter(false)
                .build()
                .ok();
        }
    }

    pub(super) fn fallback(&self) -> bool {
        self.mode == EchoMode::Aec3 && self.adaptive.is_none()
    }

    pub(super) fn process(&mut self, frames: &[[f32; 2]]) -> [f32; PACKET_FRAMES] {
        let mut mic = [0.; PACKET_FRAMES];
        for (out, frame) in mic.iter_mut().zip(frames) {
            *out = frame[0];
        }
        if matches!(self.mode, EchoMode::Subtract | EchoMode::Nlms) {
            let fit = self.alignment.update(frames, &mic, self.mode);
            if self.mode == EchoMode::Nlms {
                self.nlms.apply(&self.alignment.history, fit, &mut mic);
            } else {
                self.subtract(frames.len(), fit, &mut mic);
            }
            return mic;
        }
        if let Some(pipeline) = self.adaptive.as_mut() {
            if let Some(output) = cancel(pipeline, frames) {
                return output;
            }
            // Fall back for this route if the DSP graph cannot process a frame.
            self.adaptive = None;
        }
        let gain = self
            .classic
            .get_or_insert_with(PlaybackEcho::new)
            .mic_gain(frames);
        mic.map(|x| x * gain)
    }
}

fn cancel(
    pipeline: &mut linear::LinearPipeline,
    frames: &[[f32; 2]],
) -> Option<[f32; PACKET_FRAMES]> {
    const N: usize = RATE as usize / 100;
    let mut output = [0.; PACKET_FRAMES];
    for (chunk, out) in frames.chunks(N).zip(output.chunks_mut(N)) {
        let mut render = [0.; N];
        let mut capture = [0.; N];
        for (i, [m, r]) in chunk.iter().copied().enumerate() {
            render[i] = r;
            capture[i] = m;
        }
        pipeline.handle_render_frame(&render).ok()?;
        if !pipeline.process_capture_frame(&capture, out).ok()? {
            // The graph is still buffering. Keep adapting on the next frame.
            out.copy_from_slice(&capture);
        }
        if !out.iter().all(|v| v.is_finite()) {
            return None;
        }
    }
    Some(output)
}

// Fit one delayed, signed copy of playback to the microphone. Search at
// 8 kHz, then refine at the capture rate so we can subtract actual samples.
#[derive(Default)]
struct Alignment {
    history: Vec<f32>,
    candidate: Option<usize>,
}

impl Processor {
    fn subtract(&mut self, len: usize, fit: Option<(usize, f32)>, mic: &mut [f32; PACKET_FRAMES]) {
        let history = &self.alignment.history[TAPS..];
        let previous = self.previous.take();
        self.previous = fit;
        if fit.is_none() && previous.is_none() {
            return;
        }
        // Crossfade the estimates over 5 ms, including when a match starts
        // or ends. Bound the tail so a silent mic never receives playback.
        let fade = RATE as usize / 200;
        let limit = (dot(mic, mic) / PACKET_FRAMES as f32).sqrt() * 2.;
        for (i, sample) in mic.iter_mut().take(len).enumerate() {
            let estimate =
                |p: Option<(usize, f32)>| p.map_or(0., |(start, gain)| history[start + i] * gain);
            let weight = (i.min(fade) as f32) / (fade as f32);
            let old = if fit.is_none() {
                estimate(previous).clamp(-limit, limit)
            } else {
                estimate(previous)
            };
            *sample -= old * (1. - weight) + estimate(fit) * weight;
        }
    }
}

impl Alignment {
    fn update(&mut self, frames: &[[f32; 2]], mic: &[f32], mode: EchoMode) -> Option<(usize, f32)> {
        const MAX: usize = DELAY * 3;
        // Keep the FIR tail before the delay search window, including at 250 ms.
        self.history.resize(TAPS + MAX + PACKET_FRAMES, 0.);
        self.history.copy_within(PACKET_FRAMES.., 0);
        let history = &mut self.history[TAPS..];
        let tail = &mut history[MAX..];
        tail.fill(0.);
        for (out, frame) in tail.iter_mut().zip(frames) {
            *out = frame[1];
        }
        let prior = self.candidate.take();
        if history.iter().all(|&x| x == 0.) {
            return None;
        }
        let down = |x: &[f32]| {
            x.as_chunks::<3>()
                .0
                .iter()
                .map(|p| p[0] + p[1] + p[2])
                .collect::<Vec<_>>()
        };
        let mut m = down(mic);
        let mut r = down(history);
        let nlms = mode == EchoMode::Nlms;
        if nlms {
            // Room reflections weaken the direct match. Compare transients
            // so that unrelated sustained vowels don't dominate the search.
            for samples in [&mut m, &mut r] {
                for i in (1..samples.len()).rev() {
                    samples[i] -= samples[i - 1];
                }
                samples[0] = 0.;
            }
        }
        let power = dot(&m, &m);
        if power == 0. {
            return None;
        }
        let mut best = 0.;
        let mut start = 0;
        for (i, chunk) in r.windows(BLOCK).enumerate() {
            let level = dot(chunk, chunk);
            let cross = dot(&m, chunk);
            if level > 0. && cross * cross > best * level {
                best = cross * cross / level;
                start = i * 3;
            }
        }
        // Reject accidental matches and limit subtraction during double talk.
        let minimum = if nlms { 0.30f32 } else { 0.4 };
        if best < minimum.powi(2) * power {
            return None;
        }
        let mic_power = dot(mic, mic);
        let mut score = if nlms { 0.15f32 } else { 0.7 }.powi(2) * mic_power;
        let mut fit = None;
        for i in start.saturating_sub(3)..=(start + 3).min(DELAY * 3) {
            let reference = &history[i..i + PACKET_FRAMES];
            let level = dot(reference, reference);
            if nlms && mic_power > super::MAX_ECHO_POWER * level {
                continue;
            }
            let cross = dot(mic, reference);
            if level > 0. && cross * cross > score * level {
                score = cross * cross / level;
                fit = Some((i, (cross / level).clamp(-1., 1.)));
            }
        }
        let (index, gain) = fit?;
        self.candidate = Some(index);
        // A single packet can match an unrelated vowel at one of many lags.
        let tolerance = if nlms { 3 * super::JITTER } else { 3 };
        prior
            .filter(|old| old.abs_diff(index) <= tolerance)
            .map(|_| (index, gain))
    }
}

// 32 ms at 24 kHz. Leave 2 ms before the strongest path for earlier arrivals.
const TAPS: usize = RATE as usize * 32 / 1000;

#[derive(Default)]
struct Nlms {
    anchor: Option<usize>,
    weights: Vec<f32>,
}

impl Nlms {
    fn apply(
        &mut self,
        history: &[f32],
        fit: Option<(usize, f32)>,
        mic: &mut [f32; PACKET_FRAMES],
    ) {
        if let Some((index, gain)) = fit
            && self
                .anchor
                .is_none_or(|old| old.abs_diff(index) > 3 * super::JITTER)
        {
            self.anchor = Some(index);
            self.weights = vec![0.; TAPS];
            self.weights[TAPS - 1 - Self::lead(index)] = gain;
        }
        let Some(anchor) = self.anchor else { return };
        // Oldest sample first. The last tap never reaches future playback.
        let start = anchor + Self::lead(anchor) + 1;
        let mut residual = [0.; PACKET_FRAMES];
        // Predict this packet with the previous coefficients. A local reply
        // must not train the filter that is used to subtract from that reply.
        let mut next = [0.; TAPS];
        next.copy_from_slice(&self.weights);
        for (i, x) in history[start..]
            .windows(TAPS)
            .take(PACKET_FRAMES)
            .enumerate()
        {
            residual[i] = mic[i] - dot(&self.weights, x);
            // Freeze learning on uncertain alignment (including double talk).
            // Regularization limits the update during gaps in playback.
            if fit.is_some() {
                let error = mic[i] - dot(&next, x);
                let step = 0.35 * error / (dot(x, x) + 0.001);
                for (w, &sample) in next.iter_mut().zip(x) {
                    *w += step * sample;
                }
            }
        }
        self.weights.copy_from_slice(&next);
        // A stale path must not add playback when a device goes quiet.
        const FRAME: usize = RATE as usize / 100;
        for (raw, clean) in mic.chunks_mut(FRAME).zip(residual.chunks(FRAME)) {
            if dot(clean, clean) < 0.9 * dot(raw, raw) {
                raw.copy_from_slice(clean);
            }
        }
    }

    fn lead(index: usize) -> usize {
        (DELAY * 3 - index).min(RATE as usize / 500)
    }
}

#[cfg(test)]
mod tests;
