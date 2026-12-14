use cpal::{
    ErrorKind, FromSample, Sample, SampleFormat, SizedSample, Stream,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    collections::VecDeque,
    fs::File,
    io::BufWriter,
    path::Path,
    sync::{Arc, Mutex, mpsc::SyncSender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const RATE: u32 = 24_000;
const PACKET_FRAMES: usize = RATE as usize / 20;

#[derive(Debug)]
pub struct Packet {
    /// 0 = microphone, 1 = WASAPI loopback.
    pub source: usize,
    /// First sample's position on the recording clock, excluding pauses.
    pub ms: u64,
    pub pcm: Vec<i16>,
}

const SPEC: hound::WavSpec = hound::WavSpec {
    channels: 1,
    sample_rate: RATE,
    bits_per_sample: 16,
    sample_format: hound::SampleFormat::Int,
};
type Shared = Arc<Mutex<Mix>>;

pub fn outputs() -> Vec<(String, String)> {
    let Ok(devices) = cpal::default_host().output_devices() else {
        return vec![];
    };
    devices
        .filter_map(|device| {
            Some((
                device.id().ok()?.to_string(),
                device.description().ok()?.name().to_owned(),
            ))
        })
        .collect()
}

pub struct Recorder {
    streams: Vec<Stream>,
    mix: Shared,
    writer: Option<JoinHandle<Result<(), String>>>,
}

impl Recorder {
    pub fn start(
        path: &Path,
        mic: bool,
        system: bool,
        output: Option<String>,
        tx: SyncSender<Packet>,
    ) -> Result<Self, String> {
        if !mic && !system {
            return Err("Wybierz źródło dźwięku.".into());
        }
        let mix = Shared::default();
        let host = cpal::default_host();
        let mut streams = vec![];
        for (index, enabled) in [mic, system].into_iter().enumerate() {
            if !enabled {
                continue;
            }
            // WASAPI enables loopback when an input stream opens on a render endpoint.
            let (label, device) = if index == 0 {
                ("Mikrofon", host.default_input_device())
            } else {
                (
                    "Dźwięk systemu",
                    match output.as_deref() {
                        Some(id) => host
                            .output_devices()
                            .map_err(|e| format!("Dźwięk systemu: {e}"))?
                            .find(|dev| {
                                dev.id().is_ok_and(|device_id| device_id.to_string() == id)
                            }),
                        None => host.default_output_device(),
                    },
                )
            };
            let device = device.ok_or_else(|| format!("{label}: nie znaleziono urządzenia."))?;
            let explain = |e| format!("{label}: {e}");
            let config = if index == 0 {
                device.default_input_config()
            } else {
                device.default_output_config()
            }
            .map_err(explain)?;
            let open = match config.sample_format() {
                SampleFormat::U8 => input::<u8>,
                SampleFormat::I16 => input::<i16>,
                SampleFormat::I24 => input::<cpal::I24>,
                SampleFormat::I32 => input::<i32>,
                SampleFormat::I64 => input::<i64>,
                SampleFormat::F32 => input::<f32>,
                SampleFormat::F64 => input::<f64>,
                _ => return Err(format!("{label}: nieobsługiwany format dźwięku.")),
            };
            let stream =
                open(&device, config.into(), index, label, mix.clone()).map_err(explain)?;
            stream.play().map_err(explain)?;
            streams.push(stream);
        }
        let file =
            File::create_new(path).map_err(|e| format!("Nie można utworzyć nagrania: {e}"))?;
        let wav = hound::WavWriter::new(BufWriter::new(file), SPEC).map_err(write_error)?;
        let state = mix.clone();
        let writer = thread::Builder::new()
            .spawn(move || {
                save(wav, &state, [mic, system], tx).map_err(|e| {
                    let message = write_error(e);
                    state.lock().unwrap().error = Some(message.clone());
                    message
                })
            })
            .map_err(|e| format!("Nie można rozpocząć zapisu: {e}"))?;
        let recorder = Self {
            streams,
            mix,
            writer: Some(writer),
        };
        recorder.pause(false);
        Ok(recorder)
    }

    pub fn levels(&self) -> [f32; 2] {
        let mix = self.mix.lock().unwrap();
        mix.peaks.map(|peak| match peak {
            Some((level, when)) if when.elapsed() < Duration::from_millis(250) => level,
            _ => 0.0,
        })
    }

    pub fn error(&self) -> Option<String> {
        self.mix.lock().unwrap().error.clone()
    }

    pub fn elapsed_ms(&self) -> u64 {
        self.mix.lock().unwrap().elapsed(Instant::now()).as_millis() as u64
    }

    pub fn pause(&self, paused: bool) {
        self.mix.lock().unwrap().pause(paused, Instant::now());
    }

    pub fn stop(mut self) -> Result<(), String> {
        self.finish()
    }

    fn finish(&mut self) -> Result<(), String> {
        if let Some(writer) = self.writer.take() {
            self.pause(true);
            self.mix.lock().unwrap().done = true;
            self.streams.clear();
            writer
                .join()
                .map_err(|_| "Przerwano zapis nagrania.".to_string())??;
        }
        Ok(())
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

fn input<T: SizedSample + 'static>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    index: usize,
    label: &'static str,
    mix: Shared,
) -> Result<Stream, cpal::Error>
where
    f32: FromSample<T>,
{
    let errors = mix.clone();
    let mut converter = Converter::default();
    let mut samples = Vec::new();
    let channels = config.channels as usize;
    let rate = config.sample_rate;
    device.build_input_stream(
        config,
        move |data: &[T], info| {
            let time = info.timestamp();
            let now = Instant::now();
            let delay = time.callback.duration_since(time.capture);
            let mut state = mix.lock().unwrap();
            if state.started.is_none() {
                converter = Converter::default();
                return;
            }
            samples.clear();
            converter.convert(data, channels, rate, &mut samples);
            state.add(index, &samples, now, delay);
        },
        move |e| {
            if !matches!(e.kind(), ErrorKind::Xrun | ErrorKind::RealtimeDenied) {
                errors
                    .lock()
                    .unwrap()
                    .error
                    .get_or_insert_with(|| format!("{label}: {e}"));
            }
        },
        None,
    )
}

// Average each output interval in mono. Carry fractional input frames across callbacks.
#[derive(Default)]
struct Converter {
    used: u32,
    sum: f32,
}

impl Converter {
    fn convert<T: Sample>(&mut self, data: &[T], channels: usize, rate: u32, out: &mut Vec<f32>)
    where
        f32: FromSample<T>,
    {
        for frame in data.chunks_exact(channels) {
            let mono = frame.iter().map(|&s| f32::from_sample(s)).sum::<f32>() / channels as f32;
            let mut left = RATE;
            while left > 0 {
                let part = left.min(rate - self.used);
                self.sum += mono * part as f32;
                self.used += part;
                left -= part;
                if self.used == rate {
                    out.push(self.sum / rate as f32);
                    *self = Self::default();
                }
            }
        }
    }
}

fn frames(time: Duration) -> usize {
    (time.as_nanos() * RATE as u128 / 1_000_000_000) as usize
}

#[derive(Default)]
struct Mix {
    started: Option<Instant>,
    previous: Duration,
    peaks: [Option<(f32, Instant)>; 2],
    cursor: [usize; 2],
    pending: VecDeque<[f32; 2]>,
    written: usize,
    done: bool,
    error: Option<String>,
}

impl Mix {
    fn elapsed(&self, now: Instant) -> Duration {
        self.previous
            + self
                .started
                .map_or(Duration::ZERO, |t| now.duration_since(t))
    }

    fn pause(&mut self, paused: bool, now: Instant) {
        if paused {
            self.previous = self.elapsed(now);
            self.started = None;
            self.peaks = [None; 2];
            let end = frames(self.previous);
            self.pending.truncate(end.saturating_sub(self.written));
            self.cursor = [end; 2];
        } else {
            self.started.get_or_insert(now);
        }
    }

    fn add(&mut self, index: usize, samples: &[f32], now: Instant, delay: Duration) {
        let Some(started) = self.started else { return };
        // Discard any prefix captured before start or during a pause.
        let active = now.duration_since(started);
        let skip = frames(delay.saturating_sub(active));
        if skip >= samples.len() {
            return;
        }
        let samples = &samples[skip..];
        let stamp = frames(self.previous + active.saturating_sub(delay));
        let cursor = self.cursor[index];
        // Ignore small timestamp jitter, then resynchronize on drift or a real gap.
        let start = if cursor.abs_diff(stamp) < RATE as usize / 500 {
            cursor
        } else {
            stamp
        };
        let end = start + samples.len();
        if end <= self.written || end <= cursor {
            return;
        }
        if end - self.written > RATE as usize * 5 {
            self.error = Some("Zapis nagrania nie nadąża za dźwiękiem.".into());
            return;
        }
        self.pending
            .resize(self.pending.len().max(end - self.written), [0.0; 2]);
        let mut peak = 0.0_f32;
        for pos in start.max(self.written).max(cursor)..end {
            let sample = samples[pos - start];
            self.pending[pos - self.written][index] = sample;
            peak = peak.max(sample.abs());
        }
        self.peaks[index] = Some((peak.min(1.0), now));
        self.cursor[index] = end;
    }

    fn take(&mut self, now: Instant) -> Vec<[f32; 2]> {
        // Leave 100 ms for late packets. Idle loopback devices need not emit silence.
        let lag = if self.done { 0 } else { RATE as usize / 10 };
        let until = frames(self.elapsed(now)).saturating_sub(lag);
        let mut count = until.saturating_sub(self.written).min(RATE as usize);
        if !self.done {
            count -= count % PACKET_FRAMES;
        }
        self.written += count;
        (0..count)
            .map(|_| self.pending.pop_front().unwrap_or_default())
            .collect()
    }
}

fn pcm16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16
}

fn transmit(tx: &SyncSender<Packet>, enabled: [bool; 2], first: usize, samples: &[[f32; 2]]) {
    for (offset, batch) in samples.chunks(PACKET_FRAMES).enumerate() {
        let ms = (first + offset * PACKET_FRAMES) as u64 * 1000 / u64::from(RATE);
        for (source, active) in enabled.iter().copied().enumerate() {
            if active {
                let mut pcm = vec![0; PACKET_FRAMES];
                for (out, frame) in pcm.iter_mut().zip(batch) {
                    *out = pcm16(frame[source]);
                }
                // A slow or disconnected transcriber must never stall local recording.
                let _ = tx.try_send(Packet { source, ms, pcm });
            }
        }
    }
}

fn write_error(e: hound::Error) -> String {
    format!("Błąd zapisu nagrania: {e}")
}

fn save(
    mut wav: hound::WavWriter<impl std::io::Write + std::io::Seek>,
    mix: &Shared,
    enabled: [bool; 2],
    tx: SyncSender<Packet>,
) -> hound::Result<()> {
    let mut checkpoint = 0;
    loop {
        let (first, samples, done) = {
            let mut state = mix.lock().unwrap();
            (state.written, state.take(Instant::now()), state.done)
        };
        if done && samples.is_empty() {
            return wav.finalize();
        }
        transmit(&tx, enabled, first, &samples);
        checkpoint += samples.len();
        for [mic, system] in samples {
            wav.write_sample(pcm16(mic + system))?;
        }
        if checkpoint >= RATE as usize * 5 {
            wav.flush()?;
            checkpoint = 0;
        }
        if !done {
            thread::sleep(Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;

    #[test]
    fn finalization_flushes_the_tail_and_sets_the_wav_length() {
        let mix = Shared::default();
        {
            let mut state = mix.lock().unwrap();
            let start = Instant::now();
            let period = Duration::from_millis(10);
            state.pause(false, start);
            state.add(0, &[0.5; 240], start + period, period);
            state.pause(true, start + period);
            state.done = true;
        }
        let mut bytes = std::io::Cursor::new(Vec::new());
        let (tx, rx) = sync_channel(1);
        save(
            hound::WavWriter::new(&mut bytes, SPEC).unwrap(),
            &mix,
            [true, false],
            tx,
        )
        .unwrap();
        let packet = rx.recv().unwrap();
        assert_eq!(packet.pcm.len(), 1200);
        assert!(packet.pcm[..240].iter().all(|&s| s == 16384));
        assert!(packet.pcm[240..].iter().all(|&s| s == 0));
        bytes.set_position(0);
        let wav = hound::WavReader::new(bytes).unwrap();
        assert_eq!(wav.spec(), SPEC);
        assert_eq!(wav.duration(), 240);
        assert!(wav.into_samples::<i16>().all(|v| v.unwrap() == 16384));
    }

    #[test]
    fn live_sources_are_separate_and_time_aligned() {
        let (tx, rx) = sync_channel(4);
        let mut mix = Mix::default();
        let start = Instant::now();
        mix.pause(false, start);
        let period = Duration::from_millis(100);
        mix.add(0, &[0.5; 2400], start + period, period);
        mix.add(1, &[-0.25; 2400], start + period, period);
        assert!(mix.take(start + period).is_empty());
        let data = mix.take(start + Duration::from_millis(210));
        transmit(&tx, [true, true], 0, &data);
        for (source, ms, value) in [(0, 0, 16384), (1, 0, -8192), (0, 50, 16384), (1, 50, -8192)] {
            let packet = rx.try_recv().unwrap();
            assert_eq!((packet.source, packet.ms), (source, ms));
            assert_eq!(packet.pcm, vec![value; 1200]);
        }
        transmit(&tx, [false, true], mix.written, &data[..1200]);
        let packet = rx.try_recv().unwrap();
        assert_eq!((packet.source, packet.ms), (1, 100));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn unavailable_live_consumer_does_not_interrupt_local_wav() {
        for disconnected in [true, false] {
            let (tx, rx) = sync_channel(1);
            let receiver = (!disconnected).then_some(rx);
            let mix = Shared::default();
            {
                let mut state = mix.lock().unwrap();
                state.previous = Duration::from_millis(150);
                state.pending = VecDeque::from(vec![[0.75, -0.5]; 3600]);
                state.done = true;
            }
            let mut bytes = std::io::Cursor::new(Vec::new());
            save(
                hound::WavWriter::new(&mut bytes, SPEC).unwrap(),
                &mix,
                [true, true],
                tx,
            )
            .unwrap();
            bytes.set_position(0);
            let wav = hound::WavReader::new(bytes).unwrap();
            assert_eq!(wav.spec().sample_rate, 24_000);
            assert_eq!(wav.duration(), 3600);
            assert!(wav.into_samples::<i16>().all(|v| v.unwrap() == 8192));
            if let Some(rx) = receiver {
                assert_eq!(rx.try_iter().count(), 1);
            }
        }
    }

    #[test]
    fn mono_resampling_keeps_fractional_phase() {
        let mut converter = Converter::default();
        let mut samples = vec![];
        for _ in 0..100 {
            converter.convert(&[16384_i16, 0].repeat(441), 2, 44100, &mut samples);
        }
        assert_eq!(samples.len(), 24_000);
        assert!(samples.iter().all(|&s| (s - 0.25).abs() < 1e-5));
    }

    #[test]
    fn timestamps_mix_late_audio_and_fill_a_gap() {
        let mut mix = Mix::default();
        let now = Instant::now();
        mix.pause(false, now);
        let ms = Duration::from_millis;
        mix.add(0, &[0.75; 240], now + ms(10), ms(10));
        mix.add(1, &[0.5; 240], now + ms(50), ms(50));
        mix.add(0, &[-0.5; 240], now + ms(110), ms(10));
        mix.pause(true, now + ms(110));
        mix.done = true;
        let pcm = mix
            .take(now + ms(120))
            .into_iter()
            .map(|[a, b]| pcm16(a + b))
            .collect::<Vec<_>>();
        assert_eq!(pcm.len(), 2640);
        assert!(pcm[..240].iter().all(|&s| s == i16::MAX));
        assert!(pcm[240..2400].iter().all(|&s| s == 0));
        assert!(pcm[2400..].iter().all(|&s| s == -16384));
    }

    #[test]
    fn pause_cuts_time_and_discards_buffered_audio() {
        let mut mix = Mix::default();
        let now = Instant::now();
        let ms = Duration::from_millis;
        mix.pause(false, now);
        mix.pause(true, now + ms(10));
        mix.add(0, &[0.9; 240], now + ms(30), ms(10));
        mix.pause(false, now + ms(1000));
        let mut packet = vec![0.9; 240];
        packet.extend([0.25; 240]);
        mix.add(0, &packet, now + ms(1010), ms(20));
        mix.done = true;
        let pcm = mix
            .take(now + ms(1010))
            .into_iter()
            .map(|[a, b]| pcm16(a + b))
            .collect::<Vec<_>>();
        assert_eq!(pcm.len(), 480);
        assert!(pcm[..240].iter().all(|&s| s == 0));
        assert!(pcm[240..].iter().all(|&s| s == 8192));
    }
}
