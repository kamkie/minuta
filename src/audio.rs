use cpal::{
    ErrorKind, FromSample, Sample, SampleFormat, SizedSample, Stream,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io::BufWriter,
    path::Path,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const RATE: u32 = 24_000;
const COMMAND_TAIL: Duration = Duration::from_millis(275);
const PACKET_FRAMES: usize = RATE as usize / 20;

#[derive(Debug)]
pub struct Packet {
    /// 0 = microphone, 1 = WASAPI loopback.
    pub source: usize,
    /// First sample's position on the recording clock, excluding pauses.
    pub ms: u64,
    pub pcm: Vec<i16>,
}

pub(crate) const SPEC: hound::WavSpec = hound::WavSpec {
    channels: 2,
    sample_rate: RATE,
    bits_per_sample: 16,
    sample_format: hound::SampleFormat::Int,
};
type Shared = Arc<Mutex<Mix>>;

/// Where the recording clock stood at any time. The mixer places samples by when
/// they were captured and keeps this history, so it holds however late the packets
/// arrive. The clock stands still while recording is paused.
#[derive(Clone, Default)]
pub struct Clock(Arc<Mutex<Vec<Running>>>);
/// The packets of a recording and the clock they were captured by.
pub struct Incoming {
    pub packets: Receiver<Packet>,
    pub clock: Clock,
}
#[cfg(test)]
impl From<Receiver<Packet>> for Incoming {
    // A recording that starts now.
    fn from(packets: Receiver<Packet>) -> Self {
        let clock = Clock::default();
        clock.run(true, Instant::now());
        Self { packets, clock }
    }
}
struct Running {
    from: Instant,
    start: Duration,
    // When recording was paused or stopped, and the position it had reached.
    until: Option<(Instant, Duration)>,
}
impl Clock {
    pub(crate) fn run(&self, running: bool, now: Instant) {
        let mut history = self.0.lock().unwrap();
        let open = history.last_mut().filter(|r| r.until.is_none());
        match (running, open) {
            (false, Some(r)) => {
                r.until = Some((now, r.start + now.saturating_duration_since(r.from)));
            }
            (true, None) => {
                let last = history.last().and_then(|r| r.until);
                history.push(Running {
                    from: now,
                    start: last.map_or(Duration::ZERO, |u| u.1),
                    until: None,
                });
            }
            _ => {}
        }
    }
    /// The position in ms. All audio before it had been captured by then, and no
    /// audio after it.
    pub fn at(&self, time: Instant) -> u64 {
        let history = self.0.lock().unwrap();
        let Some(r) = history.iter().rfind(|r| r.from <= time) else {
            return 0;
        };
        let position = match r.until {
            Some((until, end)) if time >= until => end,
            _ => r.start + time.duration_since(r.from),
        };
        position.as_millis() as u64
    }
    /// Silence fills up the last packet after Stop.
    pub fn fill(&self, end: u64) {
        let mut history = self.0.lock().unwrap();
        if let Some((_, reached)) = history.last_mut().and_then(|r| r.until.as_mut()) {
            *reached = Duration::from_millis(end).max(*reached);
        }
    }
}

fn physical(host: &cpal::Host) -> HashMap<String, cpal::Device> {
    host.devices()
        .into_iter()
        .flatten()
        .filter_map(|device| {
            let id = device.id().ok()?.to_string();
            Some((id, device))
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
}

#[derive(Default, Clone, PartialEq, Eq)]
pub struct Inventory {
    pub channels: [Vec<Device>; 2],
    pub defaults: [Option<String>; 2],
}

pub type Choices = [Vec<String>; 2];
pub type Routes = [Option<String>; 2];
pub type EchoControl = Arc<AtomicBool>;

pub fn echo_control(enabled: bool) -> EchoControl {
    Arc::new(AtomicBool::new(enabled))
}

pub fn devices() -> Inventory {
    let host = cpal::default_host();
    let mut list = Inventory {
        defaults: [host.default_input_device(), host.default_output_device()]
            .map(|dev| dev?.id().ok().map(|id| id.to_string())),
        ..Default::default()
    };
    for (id, device) in physical(&host) {
        if let Ok(description) = device.description() {
            list.channels[usize::from(!device.supports_input())].push(Device {
                id,
                name: description.name().to_owned(),
            });
        }
    }
    for channel in &mut list.channels {
        channel.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    }
    list
}

pub fn no_source() -> String {
    crate::i18n::tr(
        "No audio source available. Connect a device or enable a channel in Audio.",
        "Brak źródła dźwięku. Podłącz urządzenie lub włącz kanał w panelu Dźwięk.",
    )
    .into()
}

type DeviceError = Arc<Mutex<Option<String>>>;

struct Capture {
    _stream: Stream,
    key: usize,
    group: usize,
    error: DeviceError,
}

impl Capture {
    fn open(device: &cpal::Device, key: usize, mix: Shared) -> Result<Self, String> {
        // An input stream on a WASAPI render endpoint enables loopback.
        let index = usize::from(!device.supports_input());
        let label = [
            crate::i18n::tr("Microphone", "Mikrofon"),
            crate::i18n::tr("System audio", "Dźwięk systemu"),
        ][index];
        let error = DeviceError::default();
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
            _ => {
                return Err(localized_format!(
                    crate::i18n::current(),
                    "{label}: unsupported audio format.",
                    "{label}: nieobsługiwany format dźwięku."
                ));
            }
        };
        let stream =
            open(device, config.into(), key, label, mix, error.clone()).map_err(explain)?;
        stream.play().map_err(explain)?;

        Ok(Self {
            _stream: stream,
            key,
            group: index,
            error,
        })
    }
}

pub struct Recorder {
    streams: HashMap<String, Capture>,
    next_key: usize,
    mix: Shared,
    writer: Option<JoinHandle<Result<(), String>>>,
}

impl Recorder {
    #[cfg(test)]
    pub(crate) fn recorded(duration: Duration) -> Self {
        let mix = Shared::default();
        mix.lock().unwrap().previous = duration;
        Self {
            streams: HashMap::new(),
            next_key: 0,
            mix,
            writer: None,
        }
    }

    pub fn hold(&self) -> Result<PrivateAudio, String> {
        self.mix.lock().unwrap().hold(Instant::now())
    }

    pub fn release(&self, command: bool) {
        let now = Instant::now();
        self.mix
            .lock()
            .unwrap()
            .release(if command { now + COMMAND_TAIL } else { now });
    }

    pub fn start(
        path: &Path,
        ids: Choices,
        tx: SyncSender<Packet>,
        echo: EchoControl,
    ) -> Result<Self, String> {
        let mut recorder = Self {
            streams: HashMap::new(),
            mix: Shared::default(),
            next_key: 0,
            writer: None,
        };
        recorder.select(ids)?;
        let file = File::create_new(path).map_err(|e| {
            localized_format!(
                crate::i18n::current(),
                "Could not create the recording: {e}",
                "Nie można utworzyć nagrania: {e}"
            )
        })?;
        let wav = hound::WavWriter::new(BufWriter::new(file), SPEC).map_err(write_error)?;
        let state = recorder.mix.clone();
        let writer = thread::Builder::new()
            .spawn(move || {
                save(wav, &state, tx, &echo).map_err(|e| {
                    let message = write_error(e);
                    state.lock().unwrap().error = Some(message.clone());
                    message
                })
            })
            .map_err(|e| {
                localized_format!(
                    crate::i18n::current(),
                    "Could not start writing the recording: {e}",
                    "Nie można rozpocząć zapisu: {e}"
                )
            })?;
        recorder.writer = Some(writer);
        recorder.pause(false);
        Ok(recorder)
    }

    pub fn select(&mut self, choices: Choices) -> Result<(), String> {
        let available = physical(&cpal::default_host());
        // Try each channel independently. Staged streams are inaudible until
        // their keys enter the mixer together. A failed preference can fall
        // through to the current stream without interrupting the other channel.
        let mut selected = HashMap::new();
        let mut failure = None;
        for (group, ids) in choices.into_iter().enumerate() {
            for id in ids {
                let Some(device) = available.get(&id) else {
                    continue;
                };
                if usize::from(!device.supports_input()) != group {
                    continue;
                }
                if self
                    .streams
                    .get(&id)
                    .is_some_and(|s| s.error.lock().unwrap().is_none())
                {
                    selected.insert(id.clone(), self.streams.remove(&id).unwrap());
                    break;
                }
                let key = self.next_key;
                self.next_key += 1;
                match Capture::open(device, key, self.mix.clone()) {
                    Ok(capture) if capture.error.lock().unwrap().is_none() => {
                        selected.insert(id, capture);
                        break;
                    }
                    Ok(capture) => failure = capture.error.lock().unwrap().clone(),
                    Err(e) => failure = Some(e),
                }
            }
        }
        // During a full disconnect the writer keeps time until a device returns.
        if selected.is_empty() && self.writer.is_none() {
            return Err(failure.unwrap_or_else(no_source));
        }
        let routes = selected.values().map(|s| (s.key, s.group)).collect();
        self.mix.lock().unwrap().route(routes, Instant::now());
        self.streams = selected;
        Ok(())
    }

    pub fn routes(&self) -> Routes {
        let mut routes = Routes::default();
        for (id, stream) in &self.streams {
            if stream.error.lock().unwrap().is_none() {
                routes[stream.group] = Some(id.clone());
            }
        }
        routes
    }

    pub fn mic_signal(&self) -> bool {
        self.mix.lock().unwrap().mic_signal
    }

    pub fn levels(&self) -> [f32; 2] {
        let mix = self.mix.lock().unwrap();
        mix.peaks.map(|peak| match peak {
            Some((level, when)) if when.elapsed() < Duration::from_millis(250) => level,
            _ => 0.0,
        })
    }

    pub fn device_failed(&self) -> bool {
        self.streams
            .values()
            .any(|s| s.error.lock().unwrap().is_some())
    }
    pub fn error(&self) -> Option<String> {
        self.mix.lock().unwrap().error.clone().or_else(|| {
            self.streams
                .values()
                .find_map(|s| s.error.lock().unwrap().clone())
        })
    }

    pub fn elapsed_ms(&self) -> u64 {
        self.mix.lock().unwrap().elapsed(Instant::now()).as_millis() as u64
    }

    pub fn pause(&self, paused: bool) {
        self.mix.lock().unwrap().pause(paused, Instant::now());
    }

    /// The clock of the packets, also after they have been sent.
    pub fn clock(&self) -> Clock {
        self.mix.lock().unwrap().clock.clone()
    }

    pub fn capture_stats(&self) -> [CaptureStats; 2] {
        self.mix.lock().unwrap().stats
    }

    pub fn stop(mut self) -> Result<(), String> {
        self.finish()
    }

    fn finish(&mut self) -> Result<(), String> {
        if let Some(writer) = self.writer.take() {
            self.pause(true);
            self.mix.lock().unwrap().done = true;
            self.streams.clear();
            writer.join().map_err(|_| {
                crate::i18n::tr("Recording interrupted.", "Przerwano zapis nagrania.").to_string()
            })??;
        }
        Ok(())
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

// WASAPI timestamps the first sample on the same clock as Stream::now().
// The device's callback clock can advance in 20 ms steps even as 10 ms
// buffers arrive. Pair the clocks once, before play, so callback jitter
// cannot move samples on the recording timeline.
struct CaptureClock {
    stream: cpal::StreamInstant,
    host: Instant,
}

impl CaptureClock {
    fn sample(stream: &Stream) -> Self {
        // A preemption here would offset this device for the entire recording.
        // Use the midpoint of the tightest of three host-clock brackets.
        let (_, clock) = std::array::from_fn::<_, 3, _>(|_| {
            let before = Instant::now();
            let stamp = stream.now();
            let span = before.elapsed();
            (
                span,
                Self {
                    stream: stamp,
                    host: before + span / 2,
                },
            )
        })
        .into_iter()
        .min_by_key(|(span, _)| *span)
        .unwrap();
        clock
    }

    fn delay(&self, now: Instant, timestamp: cpal::InputStreamTimestamp) -> Duration {
        let capture = timestamp.capture;
        let elapsed = now.duration_since(self.host);
        match capture.checked_duration_since(self.stream) {
            Some(offset) => elapsed.saturating_sub(offset),
            None => elapsed + self.stream.duration_since(capture),
        }
    }
}

fn input<T: SizedSample + 'static>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    index: usize,
    label: &'static str,
    mix: Shared,
    errors: DeviceError,
) -> Result<Stream, cpal::Error>
where
    f32: FromSample<T>,
{
    let mut converter = Converter::default();
    let mut samples = Vec::new();
    let channels = config.channels as usize;
    let rate = config.sample_rate;
    let anchor = Arc::new(OnceLock::<CaptureClock>::new());
    let clock = anchor.clone();
    let stream = device.build_input_stream(
        config,
        move |data: &[T], info| {
            let Some(clock) = clock.get() else { return };
            let now = Instant::now();
            let delay = clock.delay(now, info.timestamp());
            let mut state = mix.lock().unwrap();
            if state.started.is_none() || !state.tracks.contains_key(&index) {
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
                    .get_or_insert_with(|| format!("{label}: {e}"));
            }
        },
        None,
    )?;
    anchor.get_or_init(|| CaptureClock::sample(&stream));
    Ok(stream)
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

#[derive(Clone, Copy, Default, serde::Serialize)]
pub struct CaptureStats {
    first_input_ms: Option<u64>,
    first_signal_ms: Option<u64>,
    trimmed_frames: u64,
    input_frames: u64,
    gap_frames: u64,
    discarded_frames: u64,
}

pub struct PrivateAudio {
    pub packets: tokio::sync::mpsc::Receiver<Packet>,
    pub incomplete: Arc<AtomicBool>,
}

struct CaptureWindow {
    start: usize,
    end: Option<usize>,
    tx: tokio::sync::mpsc::Sender<Packet>,
    incomplete: Arc<AtomicBool>,
    partial: Vec<i16>,
    sent: usize,
}

impl CaptureWindow {
    fn send_packet(&mut self) {
        let mut pcm = std::mem::take(&mut self.partial);
        pcm.resize(PACKET_FRAMES, 0);
        let ms = (self.sent * 1000 / RATE as usize) as u64;
        self.sent += PACKET_FRAMES;
        if self.tx.try_send(Packet { source: 0, ms, pcm }).is_err() {
            self.incomplete.store(true, Ordering::Relaxed);
        }
    }
}

#[derive(Default)]
struct Mix {
    clock: Clock,
    private: VecDeque<CaptureWindow>,
    stats: [CaptureStats; 2],
    route_generation: usize,
    mic_signal: bool,
    started: Option<Instant>,
    previous: Duration,
    peaks: [Option<(f32, Instant)>; 2],
    // Each physical stream owns its own sample position, including within a group.
    tracks: HashMap<usize, (usize, usize)>,
    enabled: [bool; 2],
    pending: VecDeque<[f32; 2]>,
    written: usize,
    done: bool,
    error: Option<String>,
}

impl Mix {
    fn hold(&mut self, now: Instant) -> Result<PrivateAudio, String> {
        if self
            .private
            .back()
            .and_then(|p| p.end)
            .is_some_and(|end| end > frames(self.elapsed(now)))
        {
            return Err(crate::i18n::tr(
                "Finishing the previous voice command",
                "Kończę poprzednie polecenie głosowe",
            )
            .into());
        }
        if self.started.is_none()
            || !self.enabled[0]
            || self.private.back().is_some_and(|p| p.end.is_none())
        {
            return Err(crate::i18n::tr(
                "Select an active microphone first.",
                "Najpierw wybierz aktywny mikrofon.",
            )
            .into());
        }
        let (tx, packets) = tokio::sync::mpsc::channel(240);
        let incomplete = Arc::new(AtomicBool::new(false));
        self.private.push_back(CaptureWindow {
            start: frames(self.elapsed(now)),
            end: None,
            tx,
            incomplete: incomplete.clone(),
            partial: Vec::new(),
            sent: 0,
        });
        Ok(PrivateAudio {
            packets,
            incomplete,
        })
    }

    fn release(&mut self, now: Instant) {
        let end = frames(self.elapsed(now));
        if let Some(window) = self.private.back_mut() {
            window.end = Some(window.end.map_or(end, |prior| prior.min(end)));
        }
    }

    // Apply the capture-clock interval before the writer and meeting recognizer
    // see a frame. Late callbacks can cross either boundary within a packet.
    fn separate(&mut self, first: usize, samples: &mut [[f32; 2]]) {
        let through = first + samples.len();
        for w in &mut self.private {
            let start = w.start.max(first);
            let end = through.min(w.end.unwrap_or(through));
            if start < end {
                for frame in &mut samples[start - first..end - first] {
                    if w.partial.is_empty() {
                        w.partial.reserve(PACKET_FRAMES);
                    }
                    w.partial.push(pcm16(std::mem::take(&mut frame[0])));
                    if w.partial.len() == PACKET_FRAMES {
                        w.send_packet();
                    }
                }
            }
            if w.end.is_some_and(|end| end <= through) && !w.partial.is_empty() {
                w.send_packet();
            }
        }
        self.private
            .retain(|w| w.end.is_none_or(|end| end > through));
    }

    fn route(&mut self, routes: HashMap<usize, usize>, now: Instant) {
        self.mic_signal &= routes
            .iter()
            .any(|(key, group)| *group == 0 && self.tracks.contains_key(key));
        let end = frames(self.elapsed(now));
        if routes.len() != self.tracks.len()
            || routes
                .iter()
                .any(|(key, group)| self.tracks.get(key).map(|(old, _)| old) != Some(group))
        {
            self.route_generation += 1;
        }
        self.enabled = [false; 2];
        self.tracks = routes
            .into_iter()
            .map(|(key, group)| {
                self.enabled[group] = true;
                let position = self.tracks.get(&key).map_or(end, |&(_, pos)| pos);
                (key, (group, position))
            })
            .collect();
        self.peaks = [None; 2];
    }

    fn elapsed(&self, now: Instant) -> Duration {
        self.previous
            + self
                .started
                .map_or(Duration::ZERO, |t| now.duration_since(t))
    }

    fn pause(&mut self, paused: bool, now: Instant) {
        self.clock.run(!paused, now);
        if paused {
            self.release(now);
            self.previous = self.elapsed(now);
            self.started = None;
            self.mic_signal = false;
            self.peaks = [None; 2];
            let end = frames(self.previous);
            self.pending.truncate(end.saturating_sub(self.written));
            for (_, cursor) in self.tracks.values_mut() {
                *cursor = end;
            }
        } else {
            self.started.get_or_insert(now);
        }
    }

    fn add(&mut self, key: usize, samples: &[f32], now: Instant, delay: Duration) {
        let Some(started) = self.started else { return };
        let Some((group, position)) = self.tracks.get_mut(&key) else {
            return;
        };
        let index = *group;
        let stats = &mut self.stats[index];
        // Discard any prefix captured before start or during a pause.
        let active = now.duration_since(started);
        let skip = frames(delay.saturating_sub(active));
        stats.trimmed_frames += skip.min(samples.len()) as u64;
        if skip >= samples.len() {
            return;
        }
        let samples = &samples[skip..];
        let stamp = frames(self.previous + active.saturating_sub(delay));
        let cursor = *position;
        // Ignore small timestamp jitter, then resynchronize on drift or a real gap.
        let start = if cursor.abs_diff(stamp) < RATE as usize / 500 {
            cursor
        } else {
            stamp
        };
        let end = start + samples.len();
        let first = start.max(self.written).max(cursor);
        stats.input_frames += samples.len() as u64;
        stats.discarded_frames += (first.min(end) - start) as u64;
        if end <= self.written || end <= cursor {
            return;
        }
        if end - self.written > RATE as usize * 5 {
            stats.discarded_frames += (end - first) as u64;
            self.error = Some(
                crate::i18n::tr(
                    "Writing the recording cannot keep up with the audio.",
                    "Zapis nagrania nie nadąża za dźwiękiem.",
                )
                .into(),
            );
            return;
        }
        stats.gap_frames += start.saturating_sub(cursor) as u64;
        stats
            .first_input_ms
            .get_or_insert(first as u64 * 1000 / u64::from(RATE));
        self.pending
            .resize(self.pending.len().max(end - self.written), [0.0; 2]);
        let mut peak = 0.0_f32;
        for pos in first..end {
            let sample = samples[pos - start];
            let mixed = &mut self.pending[pos - self.written][index];
            *mixed += sample;
            peak = peak.max(mixed.abs());
        }
        self.peaks[index] = Some((peak.min(1.0), now));
        if peak >= 1.0 / 32767.0 {
            self.mic_signal |= index == 0;
            if stats.first_signal_ms.is_none()
                && let Some(offset) = self
                    .pending
                    .range(first - self.written..end - self.written)
                    .position(|frame| frame[index].abs() >= 1.0 / 32767.0)
            {
                stats.first_signal_ms = Some((first + offset) as u64 * 1000 / u64::from(RATE));
            }
        }
        *position = end;
    }

    fn take(&mut self, now: Instant) -> Vec<[f32; 2]> {
        // Leave 100 ms for late packets. Idle loopback devices need not emit silence.
        let lag = if self.done { 0 } else { RATE as usize / 10 };
        let until = frames(self.elapsed(now)).saturating_sub(lag);
        let mut count = until.saturating_sub(self.written).min(RATE as usize);
        if !self.done {
            count -= count % PACKET_FRAMES;
        }
        let mut samples: Vec<_> = (0..count)
            .map(|_| self.pending.pop_front().unwrap_or_default())
            .collect();
        self.separate(self.written, &mut samples);
        self.written += count;
        samples
    }
}

fn pcm16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16
}

// Compare the microphone with recent playback before the speech detector can
// open a turn on a speaker echo. Only the recognition copy is filtered.
const BLOCK: usize = PACKET_FRAMES / 3; // 50 ms at 8 kHz
const WINDOW: usize = 7 * BLOCK;
const DELAY: usize = 5 * BLOCK; // up to 250 ms
// Require a quieter mic copy (at most 40% of playback amplitude) and
// normalized correlation on both the full window and the latest packet.
const MAX_ECHO_POWER: f32 = 0.4 * 0.4;
const MATCH: f32 = 0.28;
const ROOM_MEMORY: u16 = 500; // 25 seconds at 50 ms per packet
const JITTER: usize = 10; // 1.25 ms at 8 kHz

struct PlaybackEcho {
    mic: Vec<f32>,
    output: Vec<f32>,
    last: [f32; 2],
    low_fraction: [f32; 3],
    bass: Vec<f32>,
    bass_mic: [f32; BLOCK],
    room_delay: usize,
    remaining: u16, // Includes the packet that establishes the delay.
}

impl PlaybackEcho {
    fn new() -> Self {
        Self {
            mic: vec![0.; WINDOW],
            output: vec![0.; WINDOW + DELAY],
            last: [0.; 2],
            low_fraction: [0.; 3],
            bass: vec![0.; DELAY / 4 + BLOCK],
            bass_mic: [0.; BLOCK],
            room_delay: 0,
            remaining: 0,
        }
    }

    // The differenced signal underweights a low-pitched local voice.
    // Require a second match on the 2 kHz downsampled signal as well.
    fn matches_bass(&self, current: &[f32], power: f32) -> bool {
        self.bass[3 * BLOCK / 4..].windows(current.len()).any(|p| {
            let level = p.iter().map(|x| x * x).sum::<f32>();
            if level <= 0. || power > 0.49 * level {
                return false;
            }
            let cross = p.iter().zip(current).map(|(x, y)| x * y).sum::<f32>();
            cross * cross >= 0.25 * level * power
        })
    }

    // A soft low-frequency reflection can survive differencing and open a
    // short mic turn. Check the preceding 150 ms AND the newest 50 ms at
    // one acoustic delay. A near-end interruption breaks the second match.
    fn reflected_voice(&self) -> bool {
        let recent = 3 * BLOCK / 4;
        let matches = |mic: &[f32], reference: &[f32], threshold: f32| {
            let level = reference.iter().map(|x| x * x).sum::<f32>();
            let power = mic.iter().map(|x| x * x).sum::<f32>();
            let cross = mic.iter().zip(reference).map(|(x, y)| x * y).sum::<f32>();
            power > 0.
                && power <= 0.30 * level
                && cross * cross >= threshold * threshold * power * level
        };
        self.bass
            .windows(BLOCK)
            .take(DELAY / 4 - BLOCK / 4 + 1)
            .any(|p| {
                matches(&self.bass_mic[recent..], &p[recent..], 0.51)
                    && matches(&self.bass_mic[..recent], &p[..recent], 0.46)
            })
    }

    fn reflected_burst(&self, energy: f32, threshold: f32) -> bool {
        let power = dot(&self.mic, &self.mic);
        let tail = WINDOW - BLOCK;
        let current = &self.mic[tail..];
        let mut reference = dot(&self.output[..WINDOW], &self.output[..WINDOW]);
        for (i, playback) in self.output.windows(WINDOW).enumerate() {
            if i > 0 {
                reference += playback[WINDOW - 1].powi(2) - self.output[i - 1].powi(2);
            }
            if reference <= 0.
                || power > MAX_ECHO_POWER * reference
                || dot(&self.mic, playback).powi(2) < threshold.powi(2) * power * reference
            {
                continue;
            }
            // Up to 16 ms between paths at 8 kHz.
            let center = i + tail;
            let nearby = &self.output[center - 128..(center + BLOCK + 128).min(self.output.len())];
            if nearby.windows(BLOCK).any(|p| {
                let level = dot(p, p);
                energy <= 0.36 * level
                    && dot(current, p).powi(2) >= threshold.powi(2) * energy * level
            }) {
                return true;
            }
        }
        false
    }

    fn mic_gain(&mut self, frames: &[[f32; 2]]) -> f32 {
        self.remaining = self.remaining.saturating_sub(1);
        self.mic.copy_within(BLOCK.., 0);
        self.output.copy_within(BLOCK.., 0);
        let tail = WINDOW - BLOCK;
        self.mic[tail..].fill(0.);
        self.output[DELAY + tail..].fill(0.);
        // First differences reduce accidental matches between sustained vowels.
        for (i, chunk) in frames.as_chunks::<3>().0.iter().enumerate() {
            let sum = |ch: usize| chunk[0][ch] + chunk[1][ch] + chunk[2][ch];
            let next = [sum(0), sum(1)];
            self.mic[tail + i] = next[0] - self.last[0];
            self.output[DELAY + tail + i] = next[1] - self.last[1];
            self.last = next;
        }
        let energy = dot(&self.mic[tail..], &self.mic[tail..]);
        // Differencing deliberately discounts low frequencies. Check the raw
        // mic for a new voiced component that the delay search could miss.
        let mic_power = frames.iter().map(|p| p[0] * p[0]).sum::<f32>();
        self.bass.copy_within(BLOCK / 4.., 0);
        let newest = self.bass.len() - BLOCK / 4;
        self.bass[newest..].fill(0.);
        let mut bass = [0.; BLOCK / 4];
        for (i, c) in frames.as_chunks::<12>().0.iter().enumerate() {
            bass[i] = c.iter().map(|p| p[0]).sum::<f32>();
            self.bass[newest + i] = c.iter().map(|p| p[1]).sum::<f32>();
        }
        self.bass_mic.copy_within(BLOCK / 4.., 0);
        self.bass_mic[3 * BLOCK / 4..].copy_from_slice(&bass);
        let low_power = bass.iter().map(|x| x * x).sum::<f32>() / 12.;
        let fraction = low_power / mic_power.max(f32::EPSILON);
        let previous = self.low_fraction.iter().copied().fold(0., f32::max);
        self.low_fraction.rotate_left(1);
        self.low_fraction[2] = fraction;
        if self.output[tail..].iter().all(|&s| s == 0.) {
            self.remaining = 0;
            return 1.;
        }
        if energy == 0. {
            return 1.;
        }
        // Find a stable acoustic delay over 350 ms. Check the current 50 ms
        // separately so a greeting or interruption can immediately break through.
        // A room reflection rarely matches sample-for-sample. Check a shorter
        // window too, with a tighter level guard on the current packet.
        let speech_power = frames.len() as f32 * (115. / i16::MAX as f32).powi(2);
        // Preserve a sustained quiet voice too. After its onset it will
        // already be included in the rolling low-frequency baseline.
        let bass_match =
            self.remaining > 0 && low_power > 0. && self.matches_bass(&bass, low_power * 12.);
        let reflected = |s: &Self, threshold| {
            s.remaining > ROOM_MEMORY - 11
                && mic_power <= 25. * speech_power
                && bass_match
                && s.reflected_burst(energy, threshold)
        };
        if self.remaining > 0
            && previous > 0.
            && low_power > speech_power
            && fraction > 2.5 * previous
        {
            // A sudden onset normally belongs to the local speaker. Require
            // stronger evidence on both windows to override that protection.
            return if reflected(self, 0.44) { 0. } else { 1. };
        }
        let loud = mic_power > speech_power;
        // A packet above twice the speech threshold would still trigger speech
        // at half amplitude. Preserve it in full on uncertain room matches.
        let gain = self.room_gain(energy, mic_power <= 4. * speech_power);
        if gain == 0.
            || (mic_power <= 4. * speech_power && fraction > 0.20 && self.reflected_voice())
        {
            return 0.;
        }
        // A confirmed room match takes precedence over a weak bass
        // correlation when playback arrives along several paths.
        if self.remaining > 0 && low_power > speech_power && fraction > 0.35 && !bass_match {
            return 1.;
        }
        // TV speakers can switch the dominant reflection between packets.
        // Confirm playback over the whole window and independently on the
        // new packet. Do not extend the learned delay with a weaker match.
        if loud && reflected(self, 0.32) {
            return 0.;
        }
        // A louder reflection can move between paths while the room is active.
        // Require independent correlation in both windows at the same delay.
        if self.remaining > ROOM_MEMORY - 15 && mic_power <= 9. * speech_power {
            let recent = &self.mic[WINDOW - BLOCK..];
            let past = &self.mic[WINDOW - 4 * BLOCK..WINDOW - BLOCK];
            let p = dot(past, past);
            if p > 0.
                && self.output[WINDOW - 4 * BLOCK..self.output.len() - BLOCK]
                    .windows(4 * BLOCK)
                    .enumerate()
                    .any(|(i, window)| {
                        let same_delay = mic_power <= 6.25 * speech_power
                            && self.room_delay.abs_diff(DELAY - i) <= JITTER;
                        let current_min: f32 = if same_delay { 0.40 } else { 0.52 };
                        let history_min: f32 = if same_delay { 0.15 } else { 0.18 };
                        let (prior, now) = window.split_at(3 * BLOCK);
                        let r = dot(now, now);
                        energy <= 0.36 * r
                            && dot(recent, now).powi(2) >= current_min.powi(2) * energy * r
                            && {
                                let level = dot(prior, prior);
                                level > 0.
                                    && p <= 0.36 * level
                                    && dot(past, prior).powi(2) >= history_min.powi(2) * p * level
                            }
                    })
            {
                return 0.10;
            }
        }
        let current = &self.mic[tail..];
        let current_match: f32 = if loud { 0.9 } else { 0.13 };
        let power = dot(&self.mic, &self.mic);
        let mut reference = dot(&self.output[..WINDOW], &self.output[..WINDOW]);
        for (i, playback) in self.output.windows(WINDOW).enumerate() {
            if i > 0 {
                reference += playback[WINDOW - 1].powi(2) - self.output[i - 1].powi(2);
            }
            if reference <= 0.
                || power > MAX_ECHO_POWER * reference
                || dot(&self.mic, playback).powi(2) < MATCH.powi(2) * power * reference
            {
                continue;
            }
            // Allow a little clock jitter around the matching delay.
            let start = tail + i;
            let nearby =
                &self.output[start - JITTER..(start + BLOCK + JITTER).min(self.output.len())];
            if nearby.windows(BLOCK).any(|samples| {
                let level = dot(samples, samples);
                energy <= MAX_ECHO_POWER * level
                    && dot(current, samples).powi(2) >= current_match.powi(2) * energy * level
            }) {
                return 0.;
            }
        }
        gain
    }

    fn room_gain(&mut self, energy: f32, allow_softening: bool) -> f32 {
        // Match the previous 150 ms and the current 50 ms independently at one delay.
        // A new local voice must break through immediately, even over playback.
        const HISTORY: usize = 4 * BLOCK;
        // A quieter copy (at least 14 dB down) can be distorted by the room.
        // Look only at delays of 50–250 ms, never simultaneous near-end audio.
        const ROOM_POWER: f32 = 0.20 * 0.20;
        let mic = &self.mic[WINDOW - HISTORY..];
        let current = &mic[HISTORY - BLOCK..];
        let past = &mic[..HISTORY - BLOCK];
        let power = dot(past, past);
        let mut gain = 1.;
        let mut reference = dot(
            &self.output[WINDOW - BLOCK..WINDOW],
            &self.output[WINDOW - BLOCK..WINDOW],
        );
        for (i, playback) in self.output[WINDOW - HISTORY..self.output.len() - BLOCK]
            .windows(HISTORY)
            .enumerate()
        {
            let recent = &playback[HISTORY - BLOCK..];
            if i > 0 {
                reference += recent[BLOCK - 1].powi(2) - playback[HISTORY - BLOCK - 1].powi(2);
            }
            let delay = DELAY - i;
            // Allow 8 ms of drift around a confirmed reflection through pauses while playback remains active.
            let nearby = allow_softening
                && self.remaining > ROOM_MEMORY - 11
                && self.room_delay.abs_diff(delay) <= 64;
            let limit = if nearby { MAX_ECHO_POWER } else { ROOM_POWER };
            if energy > reference * limit {
                continue;
            }
            let score = dot(current, recent).powi(2);
            if score < 0.18f32.powi(2) * energy * reference {
                continue;
            }
            // After a quiet stretch the history has no energy. A strong match
            // at the learned delay is sufficient to suppress the first echo.
            if past[..BLOCK].iter().all(|&s| s == 0.)
                && self.remaining > 0
                && self.room_delay.abs_diff(delay) <= 64
                && energy <= reference * ROOM_POWER
                && score >= 0.45f32.powi(2) * energy * reference
            {
                return 0.;
            }
            let prior = &playback[..HISTORY - BLOCK];
            let level = dot(prior, prior);
            // If playback was nearly a direct copy, a drop in correlation
            // can be an interruption. Leave those delays to the direct test.
            let prior_match = dot(past, prior).powi(2);
            if power == 0.
                || power > MAX_ECHO_POWER * level
                || prior_match >= 0.85f32.powi(2) * power * level
            {
                continue;
            }
            if energy <= reference * ROOM_POWER
                && prior_match >= 0.19f32.powi(2) * power * level
                && energy * level <= 2. * power * reference
            {
                self.room_delay = delay;
                self.remaining = ROOM_MEMORY;
                return 0.;
            }
            // A weaker match may contain a quiet interruption. Reduce the
            // recognition level without muting it or refreshing the delay.
            if nearby
                && score >= 0.25f32.powi(2) * energy * reference
                && prior_match >= 0.15f32.powi(2) * power * level
                && energy * level <= 3. * power * reference
            {
                // Residual matched playback should stay below the adaptive
                // opening threshold, even after a long muted stretch.
                gain = 0.15;
            }
        }
        gain
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    // Independent accumulators let the compiler vectorize the delay search.
    debug_assert_eq!(a.len(), b.len());
    debug_assert!(a.len().is_multiple_of(8));
    let mut lanes = [0.; 8];
    for (x, y) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
        for i in 0..8 {
            lanes[i] += x[i] * y[i];
        }
    }
    lanes.iter().sum()
}

/// Run archived stereo frames through the same mic filter as live capture.
pub(crate) fn filtered_mic(stereo: &[i16]) -> Vec<i16> {
    let mut playback = PlaybackEcho::new();
    let mut frames = [[0.; 2]; PACKET_FRAMES];
    let mut pcm = Vec::with_capacity(stereo.len() / 2);
    for chunk in stereo.as_chunks::<2>().0.chunks(PACKET_FRAMES) {
        let batch = &mut frames[..chunk.len()];
        for (frame, pair) in batch.iter_mut().zip(chunk) {
            *frame = pair.map(|s| s as f32 / i16::MAX as f32);
        }
        let gain = playback.mic_gain(batch);
        pcm.extend(batch.iter().map(|frame| pcm16(frame[0] * gain)));
    }
    pcm
}

/// Record a tone between two positions through the real mixer, from this time on.
/// Gives every packet with the ms after which the writer sends it. The microphone
/// delivers sound in time, also while the writer stalls between two times. A pause
/// is a position and a length. All times are multiples of 50 ms.
#[cfg(test)]
pub(crate) fn capture(
    zero: Instant,
    tone: (u64, u64),
    end: u64,
    pause: Option<(u64, u64)>,
    stall: Option<(u64, u64)>,
) -> (Vec<(u64, Packet)>, Clock) {
    let at = |ms| zero + Duration::from_millis(ms);
    let mut mix = Mix::default();
    mix.route(HashMap::from([(0, 0)]), zero);
    mix.pause(false, zero);
    let (tx, rx) = std::sync::mpsc::sync_channel(240);
    let mut echo = PlaybackEcho::new();
    let mut packets = vec![];
    let through = end + pause.map_or(0, |p| p.1);
    for ms in (50..=through).step_by(50) {
        let position = mix.elapsed(at(ms - 50)).as_millis() as u64;
        let loud = (tone.0..tone.1).contains(&position);
        let sound = [if loud { 3000. / 32767. } else { 0. }; PACKET_FRAMES];
        mix.add(0, &sound, at(ms), Duration::from_millis(50));
        if let Some((from, length)) = pause {
            if ms == from {
                mix.pause(true, at(ms));
            } else if ms == from + length {
                mix.pause(false, at(ms));
            }
        }
        if ms == through {
            mix.pause(true, at(ms));
            mix.done = true;
        } else if stall.is_some_and(|s| (s.0..s.1).contains(&ms)) {
            continue;
        }
        loop {
            let first = mix.written;
            let batch = mix.take(at(ms));
            assert!(transmit(&mut echo, false, &tx, mix.enabled, first, &batch));
            packets.extend(rx.try_iter().map(|p| (ms, p)));
            if !mix.done || batch.is_empty() {
                break;
            }
        }
    }
    assert!(mix.error.is_none());
    let heard = packets.iter().filter(|(_, p)| p.pcm[0] == 3000);
    let heard: Vec<_> = heard.map(|(_, p)| p.ms).collect();
    assert_eq!(heard, (tone.0..tone.1).step_by(50).collect::<Vec<_>>());
    (packets, mix.clock)
}

/// Pass finished frames through the live writer to get its WAV and packets.
#[cfg(test)]
pub fn record_frames(
    path: &Path,
    frames: &[[f32; 2]],
    tx: SyncSender<Packet>,
) -> Result<(), String> {
    let mix = Shared::default();
    {
        let mut state = mix.lock().unwrap();
        state.enabled = [true; 2];
        state.previous = Duration::from_millis(frames.len() as u64 * 1000 / u64::from(RATE));
        state.pending = frames.to_vec().into();
        state.done = true;
    }
    let wav = hound::WavWriter::create(path, SPEC).map_err(write_error)?;
    save(wav, &mix, tx, &echo_control(false)).map_err(write_error)
}

#[cfg(test)]
pub fn replay_packets(path: &Path) -> Vec<Packet> {
    let samples = crate::recording::replay(path)
        .map(|v| v as f32 / i16::MAX as f32)
        .collect::<Vec<_>>();
    let frames = samples.as_chunks::<2>().0;
    let (tx, rx) = std::sync::mpsc::sync_channel(2 * frames.len().div_ceil(PACKET_FRAMES));
    assert!(transmit(
        &mut PlaybackEcho::new(),
        true,
        &tx,
        [true, true],
        0,
        frames
    ));
    rx.try_iter().collect()
}

fn transmit(
    playback: &mut PlaybackEcho,
    filter_echo: bool,
    tx: &SyncSender<Packet>,
    enabled: [bool; 2],
    first: usize,
    samples: &[[f32; 2]],
) -> bool {
    let mut delivered = true;
    for (offset, batch) in samples.chunks(PACKET_FRAMES).enumerate() {
        let ms = (first + offset * PACKET_FRAMES) as u64 * 1000 / u64::from(RATE);
        let mic_gain = if filter_echo {
            playback.mic_gain(batch)
        } else {
            1.
        };
        for (source, active) in enabled.iter().copied().enumerate() {
            // Drain any audio captured just before a group was disabled.
            if active || batch.iter().any(|frame| frame[source] != 0.0) {
                let mut pcm = vec![0; PACKET_FRAMES];
                let gain = if source == 0 { mic_gain } else { 1. };
                if gain != 0. {
                    for (out, frame) in pcm.iter_mut().zip(batch) {
                        *out = pcm16(frame[source] * gain);
                    }
                }
                // A slow or disconnected transcriber must never stall local recording.
                delivered &= tx.try_send(Packet { source, ms, pcm }).is_ok();
            }
        }
    }
    delivered
}

fn write_error(e: hound::Error) -> String {
    localized_format!(
        crate::i18n::current(),
        "Could not write the recording: {e}",
        "Błąd zapisu nagrania: {e}"
    )
}

fn save(
    mut wav: hound::WavWriter<impl std::io::Write + std::io::Seek>,
    mix: &Shared,
    tx: SyncSender<Packet>,
    echo: &EchoControl,
) -> hound::Result<()> {
    let mut playback = PlaybackEcho::new();
    let mut state_key = (echo.load(Ordering::Relaxed), 0usize);
    let mut checkpoint = 0;
    loop {
        let (first, samples, done, enabled, generation) = {
            let mut state = mix.lock().unwrap();
            (
                state.written,
                state.take(Instant::now()),
                state.done,
                state.enabled,
                state.route_generation,
            )
        };
        if done && samples.is_empty() {
            return wav.finalize();
        }
        let filter_echo = echo.load(Ordering::Relaxed);
        if (filter_echo, generation) != state_key {
            if filter_echo {
                playback = PlaybackEcho::new();
            }
            state_key = (filter_echo, generation);
        }
        if !transmit(&mut playback, filter_echo, &tx, enabled, first, &samples) {
            mix.lock().unwrap().error.get_or_insert_with(|| {
                crate::i18n::tr(
                    "Some audio was skipped in the transcript. WAV recording continues.",
                    "Pominięto część dźwięku w transkrypcji. Nagranie WAV jest nadal zapisywane.",
                )
                .into()
            });
        }
        checkpoint += samples.len();
        for [mic, system] in samples {
            wav.write_sample(pcm16(mic))?;
            wav.write_sample(pcm16(system))?;
        }
        if checkpoint >= RATE as usize {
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

    fn routed() -> Mix {
        let mut mix = Mix::default();
        mix.route(HashMap::from([(0, 0), (1, 1)]), Instant::now());
        mix
    }

    #[test]
    fn held_microphone_uses_capture_time_and_keeps_remote_audio() {
        let mut mix = routed();
        let start = Instant::now();
        mix.pause(false, start);
        let at = |ms| start + Duration::from_millis(ms);
        let mut secret = mix.hold(at(25)).unwrap();
        assert!(mix.hold(at(30)).is_err());
        mix.release(at(75));
        // Both streams arrive after release, and the interval straddles two packets.
        mix.add(0, &vec![0.4; 2400], at(100), Duration::from_millis(100));
        mix.add(1, &vec![0.5; 2400], at(100), Duration::from_millis(100));
        let public = mix.take(at(200));
        assert_eq!(public.len(), 2400);
        for (i, p) in public.iter().enumerate() {
            assert_eq!(p[1], 0.5);
            assert_eq!(p[0], if (600..1800).contains(&i) { 0.0 } else { 0.4 });
        }
        assert_eq!(
            secret.packets.try_recv().unwrap().pcm,
            vec![pcm16(0.4); 1200]
        );
        assert!(secret.packets.is_closed());
    }

    #[test]
    fn command_release_tail_stays_private_and_preserves_playback() {
        let mut mix = routed();
        let start = Instant::now();
        mix.pause(false, start);
        let mut audio = mix.hold(start).unwrap();
        mix.release(start + Duration::from_millis(125) + COMMAND_TAIL);
        assert_eq!(
            mix.hold(start + Duration::from_millis(250)).err().unwrap(),
            crate::i18n::tr(
                "Finishing the previous voice command",
                "Kończę poprzednie polecenie głosowe"
            )
        );
        let mut public = vec![[0.4, 0.2]; 12000];
        mix.separate(0, &mut public);
        assert_eq!(public[..9600], vec![[0., 0.2]; 9600]);
        assert_eq!(public[9600..], vec![[0.4, 0.2]; 2400]);
        let mut words = vec![];
        while let Ok(packet) = audio.packets.try_recv() {
            words.extend(packet.pcm);
        }
        assert_eq!(words, vec![pcm16(0.4); 9600]);
        assert!(audio.packets.is_closed());
    }

    #[test]
    fn private_packets_span_writer_batches_without_silence_or_overlap() {
        let mut mix = routed();
        let start = Instant::now();
        mix.pause(false, start);
        let at = |ms| start + Duration::from_millis(ms);
        let mut secret = mix.hold(at(25)).unwrap();
        mix.pending = vec![[0.4, 0.2]; 3600].into();
        mix.release(at(125));
        assert_eq!(mix.take(at(150)).len(), 1200);
        assert!(secret.packets.try_recv().is_err());
        assert_eq!(mix.take(at(250)).len(), 2400);
        for ms in [0, 50] {
            let packet = secret.packets.try_recv().unwrap();
            assert_eq!(packet.ms, ms);
            assert_eq!(packet.pcm, vec![pcm16(0.4); 1200]);
        }
        assert!(secret.packets.is_closed());
    }

    #[test]
    fn dropped_voice_receiver_does_not_expose_a_cancelled_turn() {
        let mut mix = routed();
        let start = Instant::now();
        mix.pause(false, start);
        drop(mix.hold(start).unwrap());
        mix.pending = vec![[1., 0.2]; 2400].into();
        mix.pause(true, start + Duration::from_millis(100));
        mix.done = true;
        let public = mix.take(start + Duration::from_millis(100));
        assert_eq!(public, vec![[0., 0.2]; 2400]);
        assert!(mix.private.is_empty());
    }
    #[test]
    fn mic_signal_waits_for_nonzero_input() {
        let mut mix = routed();
        let start = Instant::now();
        let tick = Duration::from_millis(10);
        mix.pause(false, start);
        mix.add(0, &[0.; 240], start + tick, tick);
        mix.add(1, &[0.5; 240], start + tick, tick);
        assert!(!mix.mic_signal);
        assert_eq!(mix.stats[0].first_input_ms, Some(0));
        assert_eq!(mix.stats[0].first_signal_ms, None);
        let mut input = [0.; 240];
        input[120] = 0.1;
        mix.add(0, &input, start + tick * 2, tick);
        assert!(mix.mic_signal);
        assert_eq!(mix.stats[0].first_signal_ms, Some(15));
        assert_eq!(mix.stats[1].first_signal_ms, Some(0));
        mix.pause(true, start + tick * 3);
        assert!(!mix.mic_signal);
    }

    #[test]
    fn switching_mixes_independent_streams_and_keeps_the_clock() {
        let mut mix = Mix::default();
        let start = Instant::now();
        let ms = Duration::from_millis;
        mix.route(HashMap::from([(1, 0), (2, 0), (3, 1), (4, 1)]), start);
        mix.pause(false, start);
        for key in 1..=5 {
            // Key 5 is staged and cannot affect the live mix yet.
            mix.add(key, &[0.125; 1200], start + ms(50), ms(50));
        }
        mix.route(HashMap::from([(2, 0), (5, 0)]), start + ms(50));
        assert_eq!(mix.enabled, [true, false]);
        for key in 1..=5 {
            mix.add(key, &[0.25; 1200], start + ms(100), ms(50));
        }
        mix.pause(true, start + ms(100));
        mix.route(HashMap::from([(3, 1)]), start + ms(150));
        assert!(mix.started.is_none());
        assert_eq!(mix.elapsed(start + ms(200)), ms(100));
        mix.done = true;
        let samples = mix.take(start + ms(200));
        assert_eq!(samples.len(), 2400);
        assert!(samples[..1200].iter().all(|&s| s == [0.25, 0.25]));
        assert!(samples[1200..].iter().all(|&s| s == [0.50, 0.0]));
    }

    #[test]
    fn finalization_flushes_the_tail_and_sets_the_wav_length() {
        let mix = Arc::new(Mutex::new(routed()));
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
            tx,
            &echo_control(true),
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
        assert!(
            wav.into_samples::<i16>()
                .enumerate()
                .all(|(i, v)| v.unwrap() == [16384, 0][i % 2])
        );
    }

    #[test]
    fn delayed_playback_does_not_open_a_mic_turn_or_erase_an_interruption() {
        let n = PACKET_FRAMES;
        let mut seed = 41_u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed as i32 as f32) / i32::MAX as f32
        };
        let mut frames = vec![[0., 0.]; 20 * n];
        for frame in &mut frames[..14 * n] {
            frame[1] = 0.2 * noise();
        }
        // Open the microphone during playback. Its quiet copy is inverted
        // and delayed by 141 ms. A local speaker cuts in, then speaks alone.
        for i in 6 * n..frames.len() {
            frames[i][0] = match i / n {
                12 => 0.03 * noise() - 0.12 * frames[i - 141 * 24][1],
                18 => 0.03 * noise(),
                _ => -0.12 * frames[i - 141 * 24][1],
            };
        }
        let mix = Arc::new(Mutex::new(routed()));
        {
            let mut state = mix.lock().unwrap();
            state.previous = Duration::from_secs(1);
            state.pending = frames.clone().into();
            state.done = true;
        }
        let (tx, rx) = sync_channel(40);
        let mut bytes = std::io::Cursor::new(Vec::new());
        save(
            hound::WavWriter::new(&mut bytes, SPEC).unwrap(),
            &mix,
            tx,
            &echo_control(true),
        )
        .unwrap();
        let mut detector = crate::live::Detector::default();
        for (i, batch) in frames.chunks_exact(n).enumerate() {
            let mic = rx.recv().unwrap();
            let output = rx.recv().unwrap();
            assert_eq!(
                (mic.source, output.source, mic.ms, output.ms),
                (0, 1, i as u64 * 50, i as u64 * 50)
            );
            assert!(output.pcm.iter().zip(batch).all(|(&s, p)| s == pcm16(p[1])));
            if matches!(i, 12 | 18) {
                assert!(mic.pcm.iter().zip(batch).all(|(&s, p)| s == pcm16(p[0])));
            } else if i < 12 {
                assert!(!detector.speech(&mic.pcm, false));
            }
        }
        bytes.set_position(0);
        let wav = hound::WavReader::new(bytes).unwrap();
        assert!(
            wav.into_samples::<i16>()
                .map(|s| s.unwrap())
                .eq(frames.into_iter().flatten().map(pcm16))
        );
    }

    #[test]
    fn delayed_speakerphone_bleed_does_not_open_mic_turns() {
        for delay in [120, 250] {
            let mut playback = PlaybackEcho::new();
            let samples: Vec<_> = (0..24000)
                .map(|i| ((i as f32 * 0.123).sin() + (i as f32 * 0.037).cos()) * 0.06)
                .collect();
            let frames: Vec<_> = samples
                .iter()
                .enumerate()
                .map(|(i, &s)| {
                    [
                        i.checked_sub(24 * delay)
                            .map_or(0., |j| samples[j] * 10f32.powf(-14. / 20.)),
                        s,
                    ]
                })
                .collect();
            for batch in frames.chunks(PACKET_FRAMES) {
                if batch.iter().any(|v| v[0] != 0.) {
                    assert_eq!(playback.mic_gain(batch), 0.);
                } else {
                    playback.mic_gain(batch);
                }
            }
            assert_eq!(playback.mic_gain(&[[0.2, 0.02]; PACKET_FRAMES]), 1.);
        }
    }

    #[test]
    fn bass_reflection_needs_both_history_and_a_matching_latest_packet() {
        let mut filter = PlaybackEcho::new();
        let mut seed = 29u32;
        for v in &mut filter.bass {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *v = seed as i32 as f32 / i32::MAX as f32;
        }
        for (i, v) in filter.bass_mic.iter_mut().enumerate() {
            *v = filter.bass[210 + i] * 0.42;
        }
        assert!(filter.reflected_voice());
        filter.bass_mic[3 * BLOCK / 4..].reverse();
        assert!(!filter.reflected_voice());
    }

    #[test]
    fn reflected_playback_is_filtered_but_an_interruption_survives() {
        let mut seed = 11u32;
        let signal: Vec<f32> = (0..24000)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed as i32 as f32) * 0.16 / i32::MAX as f32
            })
            .collect();
        let mut filter = PlaybackEcho::new();
        let mut caught = 0;
        for (i, chunk) in signal.chunks(PACKET_FRAMES).enumerate() {
            let frames: Vec<_> = chunk
                .iter()
                .enumerate()
                .map(|(j, &sample)| {
                    let n = i * PACKET_FRAMES + j;
                    let delayed = |ms| n.checked_sub(ms * 24usize).map_or(0., |k| signal[k]);
                    let echo = 0.10 * delayed(145) + 0.085 * delayed(153) + 0.08 * delayed(169);
                    let voice = if i >= 14 { 0.5 * signal[n - 400] } else { 0. };
                    [echo + voice, sample]
                })
                .collect();
            let gain = filter.mic_gain(&frames);
            if (7..14).contains(&i) {
                caught += usize::from(gain == 0.);
            }
            if i >= 14 {
                assert_eq!(gain, 1.);
            }
        }
        assert!(caught >= 6);
    }

    #[test]
    fn only_a_recent_matching_reflection_softens_a_louder_copy() {
        let mut seed = 41u32;
        let signal: Vec<f32> = (0..PACKET_FRAMES * 30)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed as i32 as f32) * 0.03 / i32::MAX as f32
            })
            .collect();
        let mut filter = PlaybackEcho::new();
        for (i, chunk) in signal.chunks(PACKET_FRAMES).enumerate() {
            let frames: Vec<_> = chunk
                .iter()
                .enumerate()
                .map(|(j, &sample)| {
                    let n = i * PACKET_FRAMES + j;
                    let delayed = |ms| n.checked_sub(ms * 24usize).map_or(0., |k| signal[k]);
                    let scale = if i < 10 { 0.10 } else { 0.16 };
                    let echo = scale * (delayed(145) + delayed(153) + delayed(169));
                    let reply = match i {
                        14 => 0.5 * signal[n - 400],
                        // A quiet voiced reply just above the speech threshold.
                        15..=17 => 0.006 * (j as f32 * 0.046).sin(),
                        _ => 0.,
                    };
                    [echo + reply, sample]
                })
                .collect();
            let gain = filter.mic_gain(&frames);
            match i {
                9 => assert_eq!(gain, 0.),
                12 | 13 => assert!(gain <= 0.15),
                24.. => assert_eq!(gain, 1.),
                14..=17 => assert_eq!(gain, 1.),
                _ => {}
            }
        }
    }

    #[test]
    fn bass_heavy_room_echo_still_refreshes_the_learned_delay() {
        let mut seed = 41_u32;
        let mut sample = 0.;
        let signal: Vec<f32> = (0..PACKET_FRAMES * 24)
            .map(|i| {
                if i % 12 == 0 {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    sample = seed as i32 as f32 * 0.1 / i32::MAX as f32;
                }
                sample
            })
            .collect();
        let mut echo = PlaybackEcho::new();
        for (i, chunk) in signal.chunks(PACKET_FRAMES).enumerate() {
            let frames: Vec<_> = chunk
                .iter()
                .enumerate()
                .map(|(j, &s)| {
                    let t = i * PACKET_FRAMES + j;
                    let mic = [88, 103, 127, 148, 167, 191]
                        .into_iter()
                        .filter_map(|delay| t.checked_sub(delay * 24).map(|p| signal[p]))
                        .sum::<f32>()
                        * 0.055;
                    [mic, s]
                })
                .collect();
            let gain = echo.mic_gain(&frames);
            if i >= 9 {
                assert_eq!(gain, 0.);
                assert_eq!(echo.remaining, ROOM_MEMORY);
            }
        }
    }

    #[test]
    fn live_sources_are_separate_and_time_aligned() {
        let (tx, rx) = sync_channel(4);
        let mut mix = routed();
        let start = Instant::now();
        mix.pause(false, start);
        let period = Duration::from_millis(100);
        mix.add(0, &[0.5; 2400], start + period, period);
        mix.add(1, &[-0.25; 2400], start + period, period);
        assert!(mix.take(start + period).is_empty());
        let data = mix.take(start + Duration::from_millis(210));
        let mut playback = PlaybackEcho::new();
        transmit(&mut playback, true, &tx, [true, true], 0, &data);
        for (source, ms, value) in [(0, 0, 16384), (1, 0, -8192), (0, 50, 16384), (1, 50, -8192)] {
            let packet = rx.try_recv().unwrap();
            assert_eq!((packet.source, packet.ms), (source, ms));
            assert_eq!(packet.pcm, vec![value; 1200]);
        }
        transmit(
            &mut playback,
            true,
            &tx,
            [false, true],
            mix.written,
            &[[0.0, -0.25]; 1200],
        );
        let packet = rx.try_recv().unwrap();
        assert_eq!((packet.source, packet.ms), (1, 100));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn unavailable_live_consumer_does_not_interrupt_local_wav() {
        for disconnected in [true, false] {
            let (tx, rx) = sync_channel(1);
            let receiver = (!disconnected).then_some(rx);
            let mix = Arc::new(Mutex::new(routed()));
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
                tx,
                &echo_control(true),
            )
            .unwrap();
            assert!(mix.lock().unwrap().error.is_some());
            bytes.set_position(0);
            let wav = hound::WavReader::new(bytes).unwrap();
            assert_eq!(wav.spec().sample_rate, 24_000);
            assert_eq!(wav.duration(), 3600);
            assert!(
                wav.into_samples::<i16>()
                    .enumerate()
                    .all(|(i, v)| v.unwrap() == [24575, -16384][i % 2])
            );
            if let Some(rx) = receiver {
                assert_eq!(rx.try_iter().count(), 1);
            }
        }
    }

    #[test]
    #[ignore = "read-only M4 stereo playback"]
    fn playback_gate_replay() {
        let path = std::path::PathBuf::from(std::env::var_os("MINUTA_COMMENTARY_DIR").unwrap())
            .join("audio.flac");
        let mut detector = crate::live::Detector::default();
        let mut counts = [0; 2];
        for packet in replay_packets(&path).iter().filter(|p| p.source == 0) {
            let on = detector.speech(&packet.pcm, false);
            if on && (128000..202000).contains(&packet.ms) {
                counts[usize::from(packet.ms >= 180000)] += 1;
            }
        }
        println!("active packets 128-180s and 180-202s {counts:?}");
        assert!(counts[0] > 0);
        assert_eq!(counts[1], 0);
    }

    #[test]
    fn playback_after_twenty_seconds_keeps_local_interruptions() {
        let mut echo = PlaybackEcho::new();
        let mut seed = 123u32;
        let mut detector = crate::live::Detector::default();
        let mut output = Vec::new();
        for packet in 0..431 {
            let mut frames = [[0.; 2]; PACKET_FRAMES];
            for frame in &mut frames {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let sample = (seed as f32 / u32::MAX as f32 - 0.5) * 0.18;
                output.push(sample);
                let delayed = |ms: usize| {
                    output
                        .len()
                        .checked_sub(ms * 24 + 1)
                        .map_or(0., |i| output[i])
                };
                let reflection = 0.11 * delayed(145) + 0.085 * delayed(153);
                frame[1] = sample;
                frame[0] = if (10..410).contains(&packet) {
                    0.
                } else if packet == 429 {
                    0.006 * (output.len() as f32 * 0.15).sin() + reflection
                } else if packet == 430 {
                    0.12 + reflection
                } else {
                    reflection
                };
            }
            let gain = echo.mic_gain(&frames);
            let pcm = frames.map(|p| pcm16(p[0] * gain));
            let speech = detector.speech(&pcm, false);
            if packet >= 410 {
                assert_eq!(speech, packet >= 429, "packet {packet} gain {gain}");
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
    fn ten_ms_mic_packets_survive_a_twenty_ms_callback_clock() {
        let mut mix = routed();
        let start = Instant::now();
        let ms = Duration::from_millis;
        mix.pause(false, start);
        let clock = CaptureClock {
            host: start,
            stream: cpal::StreamInstant::ZERO,
        };
        for i in 0..100 {
            let stamp = cpal::InputStreamTimestamp {
                capture: clock.stream + ms(i * 10),
                callback: clock.stream + ms((i / 2) * 20 + 10),
            };
            // Alternating device delays of 10 and 0 ms, with a late pair
            // delivered together on the host. Every packet has a distinct tag.
            let now = start + ms((i + 1) * 10 + if i == 30 { 10 } else { 0 });
            let tag = (i + 1) as f32 / 128.;
            mix.add(0, &[tag; 240], now, clock.delay(now, stamp));
        }
        mix.done = true;
        let pcm = mix.take(start + ms(1000));
        assert_eq!(pcm.len(), 24000);
        for (i, packet) in pcm.as_chunks::<240>().0.iter().enumerate() {
            assert!(packet.iter().all(|p| p[0] == (i + 1) as f32 / 128.));
        }
        assert_eq!(mix.stats[0].input_frames, 24000);
        assert_eq!(mix.stats[0].gap_frames, 0);
        assert_eq!(mix.stats[0].discarded_frames, 0);
    }

    #[test]
    fn capture_clock_keeps_real_gaps_and_trims_overlaps() {
        let mut mix = routed();
        let start = Instant::now();
        mix.pause(false, start);
        let ms = Duration::from_millis;
        let clock = CaptureClock {
            host: start + ms(5),
            stream: cpal::StreamInstant::ZERO + ms(5),
        };
        let now = start + ms(45);
        for t in [0, 20, 25] {
            let stamp = cpal::InputStreamTimestamp {
                capture: cpal::StreamInstant::ZERO + ms(t),
                callback: cpal::StreamInstant::ZERO + ms(40),
            };
            mix.add(0, &[0.5; 240], now, clock.delay(now, stamp));
        }
        mix.done = true;
        let pcm = mix.take(start + ms(35));
        assert!(pcm[..240].iter().all(|p| p[0] == 0.5));
        assert!(pcm[240..480].iter().all(|p| p[0] == 0.));
        assert!(pcm[480..].iter().all(|p| p[0] == 0.5));
        assert_eq!(mix.stats[0].gap_frames, 240);
        assert_eq!(mix.stats[0].discarded_frames, 120);
        assert_eq!(mix.stats[1].input_frames, 0);
    }

    #[test]
    fn timing_separates_start_trimming_from_writer_backlog() {
        let mut mix = routed();
        let now = Instant::now();
        mix.pause(false, now);
        mix.add(0, &[0.5; 240], now, Duration::from_secs(1));
        mix.add(0, &[0.5; 240], now + Duration::from_secs(6), Duration::ZERO);
        assert_eq!(mix.stats[0].trimmed_frames, 240);
        assert_eq!(mix.stats[0].input_frames, 240);
        assert_eq!(mix.stats[0].discarded_frames, 240);
        assert_eq!(mix.stats[0].gap_frames, 0);
        assert!(mix.error.is_some());
    }

    #[test]
    fn timestamps_mix_late_audio_and_fill_a_gap() {
        let mut mix = routed();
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
        let mut mix = routed();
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

    #[test]
    fn disabling_echo_suppression_passes_mic_through_while_wav_stays_raw() {
        let mut seed = 1u64;
        let mut noise = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((seed >> 33) as f32 / (1u64 << 31) as f32) * 2.0 - 1.0
        };
        let mut frames = vec![[0.0f32; 2]; PACKET_FRAMES * 14];
        for frame in &mut frames {
            frame[1] = 0.25 * noise();
        }
        let delay = 141 * 24;
        for i in delay..frames.len() {
            frames[i][0] = -0.15 * frames[i - delay][1];
        }
        let run = |enabled: bool| {
            let (tx, rx) = sync_channel(64);
            let mix = Arc::new(Mutex::new(routed()));
            {
                let mut state = mix.lock().unwrap();
                state.previous = Duration::from_millis(700);
                state.pending = VecDeque::from(frames.clone());
                state.done = true;
            }
            let mut bytes = std::io::Cursor::new(Vec::new());
            save(
                hound::WavWriter::new(&mut bytes, SPEC).unwrap(),
                &mix,
                tx,
                &echo_control(enabled),
            )
            .unwrap();
            let mic_packets: Vec<_> = rx.try_iter().filter(|p| p.source == 0).collect();
            (mic_packets, bytes.into_inner())
        };
        let (filtered, wav_on) = run(true);
        let (raw, wav_off) = run(false);
        assert_eq!(wav_on, wav_off);
        let filtered_last = &filtered.last().unwrap().pcm;
        let raw_last = &raw.last().unwrap().pcm;
        assert!(filtered_last.iter().all(|&s| s == 0));
        assert!(raw_last.iter().any(|&s| s != 0));
    }

    #[test]
    fn route_generation_changes_only_when_active_streams_change() {
        let mut mix = Mix::default();
        let now = Instant::now();
        mix.route(HashMap::from([(0, 0), (1, 1)]), now);
        assert_eq!(mix.route_generation, 1);
        mix.route(HashMap::from([(0, 0), (1, 1)]), now);
        assert_eq!(mix.route_generation, 1);
        mix.route(HashMap::from([(2, 0), (1, 1)]), now);
        assert_eq!(mix.route_generation, 2);
        mix.route(HashMap::from([(2, 0)]), now);
        assert_eq!(mix.route_generation, 3);
    }
}
