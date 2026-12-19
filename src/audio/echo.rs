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
}

#[derive(Default)]
pub(super) struct Processor {
    mode: EchoMode,
    generation: usize,
    classic: Option<PlaybackEcho>,
    subtraction: Subtraction,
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
        if self.mode == EchoMode::Subtract {
            self.subtraction.apply(frames, &mut mic);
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
struct Subtraction {
    history: Vec<f32>,
    candidate: Option<usize>,
    previous: Option<(usize, f32)>,
}

impl Subtraction {
    fn apply(&mut self, frames: &[[f32; 2]], mic: &mut [f32; PACKET_FRAMES]) {
        const MAX: usize = DELAY * 3;
        self.history.resize(MAX + PACKET_FRAMES, 0.);
        self.history.copy_within(PACKET_FRAMES.., 0);
        let tail = &mut self.history[MAX..];
        tail.fill(0.);
        for (out, frame) in tail.iter_mut().zip(frames) {
            *out = frame[1];
        }
        let fit = self.fit(mic);
        let previous = self.previous.take();
        self.previous = fit;
        if fit.is_none() && previous.is_none() {
            return;
        }
        // Crossfade the estimates over 5 ms, including when a match starts
        // or ends. Bound the tail so a silent mic never receives playback.
        let fade = RATE as usize / 200;
        let limit = (dot(mic, mic) / PACKET_FRAMES as f32).sqrt() * 2.;
        for (i, sample) in mic.iter_mut().take(frames.len()).enumerate() {
            let estimate = |p: Option<(usize, f32)>| {
                p.map_or(0., |(start, gain)| self.history[start + i] * gain)
            };
            let weight = (i.min(fade) as f32) / (fade as f32);
            let old = if fit.is_none() {
                estimate(previous).clamp(-limit, limit)
            } else {
                estimate(previous)
            };
            *sample -= old * (1. - weight) + estimate(fit) * weight;
        }
    }

    fn fit(&mut self, mic: &[f32]) -> Option<(usize, f32)> {
        let prior = self.candidate.take();
        if self.history.iter().all(|&x| x == 0.) {
            return None;
        }
        let down = |x: &[f32]| {
            x.as_chunks::<3>()
                .0
                .iter()
                .map(|p| p[0] + p[1] + p[2])
                .collect::<Vec<_>>()
        };
        let m = down(mic);
        let r = down(&self.history);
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
        if best < 0.4f32.powi(2) * power {
            return None;
        }
        let mut score = 0.7f32.powi(2) * dot(mic, mic);
        let mut fit = None;
        for i in start.saturating_sub(3)..=(start + 3).min(DELAY * 3) {
            let reference = &self.history[i..i + PACKET_FRAMES];
            let level = dot(reference, reference);
            let cross = dot(mic, reference);
            if level > 0. && cross * cross > score * level {
                score = cross * cross / level;
                fit = Some((i, (cross / level).clamp(-1., 1.)));
            }
        }
        let (index, gain) = fit?;
        self.candidate = Some(index);
        // A single packet can match an unrelated vowel at one of many lags.
        prior
            .filter(|old| old.abs_diff(index) <= 3)
            .map(|_| (index, gain))
    }
}

#[cfg(test)]
mod tests;
