//! The recorder and both Whisper lanes run off the GPUI thread.
use crate::{
    audio::{Packet, Recorder},
    speech::{self, Language},
    whisper,
};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

pub enum Source {
    Devices(Vec<String>),
    File(PathBuf, Option<u64>),
}

pub enum Command {
    Pause(bool),
    Select([Option<String>; 2]),
    Stop,
}

#[derive(Clone, Debug)]
pub struct Caption {
    pub ms: u64,
    pub source: usize,
    pub text: String,
}

pub enum Event {
    Started(Option<PathBuf>, bool),
    Meter(u64, [f32; 2]),
    Selected(Result<[Option<String>; 2], String>),
    Caption(Caption, u64),
    Warning(String),
    Draining,
}

pub struct Session {
    pub commands: Sender<Command>,
    pub events: Receiver<Event>,
    pub worker: thread::JoinHandle<Result<(), String>>,
}

pub fn start(source: Source, transcribe: bool, language: Language) -> io::Result<Session> {
    let (commands, rx) = mpsc::channel();
    let (tx, events) = mpsc::channel();
    let worker = thread::Builder::new()
        .name("minuta-capture".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            rt.block_on(run(source, transcribe, language, rx, tx))
        })?;
    Ok(Session {
        commands,
        events,
        worker,
    })
}

pub fn home() -> Result<PathBuf, String> {
    std::env::var_os("LOCALAPPDATA")
        .map(|p| PathBuf::from(p).join("Minuta-GPUI"))
        .ok_or_else(|| "Local app data folder unavailable".into())
}

fn directory() -> Result<PathBuf, String> {
    let root = home()?.join("Meetings");
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let dir = root.join(chrono::Local::now().format("%Y%m%d%H%M%S%3f").to_string());
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

// Accept current stereo recordings and earlier mono exports. Pace packets
// by the recording clock without playing sound on a physical device.
struct FileInput {
    reader: hound::WavReader<io::BufReader<fs::File>>,
    limit: u64,
    frames: u64,
    levels: [f32; 2],
}
impl FileInput {
    fn open(path: &Path, seconds: Option<u64>) -> Result<Self, String> {
        let reader = hound::WavReader::open(path).map_err(|e| e.to_string())?;
        let spec = reader.spec();
        if !matches!(spec.channels, 1 | 2)
            || spec.sample_rate != 24000
            || spec.bits_per_sample != 16
            || spec.sample_format != hound::SampleFormat::Int
        {
            return Err("Choose a mono or stereo 24 kHz, 16-bit Minuta WAV.".into());
        }
        let limit =
            (reader.duration() as u64).min(seconds.unwrap_or(u64::MAX).saturating_mul(24000));
        if limit == 0 {
            return Err("Empty recording".into());
        }
        Ok(Self {
            reader,
            limit,
            frames: 0,
            levels: [0.; 2],
        })
    }

    fn next(&mut self) -> Result<[Packet; 2], String> {
        let len = (self.limit - self.frames).min(1200) as usize;
        let mut packets = std::array::from_fn(|source| Packet {
            source,
            ms: self.frames / 24,
            pcm: vec![0; 1200],
        });
        let first = usize::from(self.reader.spec().channels == 1);
        let mut samples = self.reader.samples::<i16>();
        for i in 0..len {
            for p in &mut packets[first..] {
                let s = samples
                    .next()
                    .ok_or("Truncated recording")?
                    .map_err(|e| e.to_string())?;
                p.pcm[i] = s;
                self.levels[p.source] = self.levels[p.source].max(s.unsigned_abs() as f32 / 32768.);
            }
        }
        self.frames += len as u64;
        Ok(packets)
    }
}

// Audio timestamps stop during pauses. A turn ending before a pause can
// still be in Whisper's queue while the recording clock is stopped.
fn caption_delay(wall: Duration, end_ms: u64, resumes: &[(u64, Duration)]) -> u64 {
    let prior = resumes
        .iter()
        .rev()
        .find(|(at, _)| *at < end_ms)
        .map_or(Duration::ZERO, |(_, total)| *total);
    wall.saturating_sub(prior + Duration::from_millis(end_ms))
        .as_millis() as u64
}

async fn run(
    source: Source,
    transcribe: bool,
    language: Language,
    commands: Receiver<Command>,
    events: Sender<Event>,
) -> Result<(), String> {
    if transcribe {
        whisper::check()?;
    }
    let (send, packets) = mpsc::sync_channel(240);
    let (mut recorder, mut file, dir) = match source {
        Source::Devices(ids) => {
            let dir = directory()?;
            let recorder = Recorder::start(&dir.join("audio.wav"), ids, send)?;
            (Some(recorder), None, Some(dir))
        }
        Source::File(path, seconds) => {
            drop(send);
            (None, Some(FileInput::open(&path, seconds)?), None)
        }
    };
    let started = Instant::now();
    let mut resumes = Vec::new();
    let mono = file
        .as_ref()
        .is_some_and(|input| input.reader.spec().channels == 1);
    let _ = events.send(Event::Started(dir.clone(), mono));
    let mut lanes = Vec::new();
    let mut jobs = tokio::task::JoinSet::new();
    let (results, recognized) = mpsc::channel();
    let activity = speech::Activity::default();
    if transcribe {
        for index in 0..2 {
            let (tx, mut rx) = tokio::sync::mpsc::channel(240);
            lanes.push(tx);
            let results = results.clone();
            let activity = activity.clone();
            jobs.spawn(async move {
                speech::stream(index, &mut rx, language, activity, |ms, end, result| {
                    results
                        .send(result.map(|text| {
                            (
                                Caption {
                                    ms,
                                    source: index,
                                    text,
                                },
                                end,
                            )
                        }))
                        .map_err(|e| e.to_string())
                })
                .await
            });
        }
    }
    drop(results);
    let mut elapsed = 0;
    let mut last_meter = Instant::now();
    let mut last_error = None;
    let mut warn = |s: String| {
        if last_error.as_ref() != Some(&s) {
            let _ = events.send(Event::Warning(s.clone()));
            last_error = Some(s);
        }
    };
    let mut captions = Vec::new();
    let mut publish = |resumes: &[(u64, Duration)], warn: &mut dyn FnMut(String)| {
        for result in recognized.try_iter() {
            match result {
                Err(e) => warn(e),
                Ok((line, end)) => {
                    if let Some(dir) = &dir {
                        upsert(&mut captions, line.clone());
                        if let Err(e) = save(dir, &captions) {
                            warn(e.to_string())
                        }
                    }
                    let delay = caption_delay(started.elapsed(), end, resumes);
                    let _ = events.send(Event::Caption(line, delay));
                }
            }
        }
    };
    let mut paused = false;
    let mut hold = Duration::ZERO;
    let mut since = started;
    loop {
        let stop = match commands.recv_timeout(Duration::from_millis(10)) {
            Ok(Command::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => true,
            Ok(Command::Select(ids)) => {
                if let Some(r) = &mut recorder {
                    let selected = r
                        .select(ids.iter().flatten().cloned().collect())
                        .map(|()| ids);
                    let _ = events.send(Event::Selected(selected));
                }
                false
            }
            Ok(Command::Pause(value)) => {
                if let Some(r) = &recorder {
                    r.pause(value);
                }
                if value && !paused {
                    since = Instant::now();
                }
                if !value && paused {
                    hold += since.elapsed();
                    resumes.push((elapsed, hold));
                }
                paused = value;
                false
            }
            Err(mpsc::RecvTimeoutError::Timeout) => false,
        };
        let mut done = stop;
        let mut forward = |packet: Packet| {
            if transcribe {
                activity.observe(&packet);
            }
            if transcribe && lanes[packet.source].try_send(packet).is_err() {
                warn("Transcription is behind. A caption may be missing.".into());
            }
        };
        if let Some(r) = &recorder {
            if stop {
                r.pause(true);
            }
            elapsed = r.elapsed_ms();
            for p in packets.try_iter() {
                forward(p);
            }
            if let Some(error) = r.error() {
                warn(error);
            }
        } else if let Some(input) = &mut file {
            let clock = if paused {
                since.duration_since(started)
            } else {
                started.elapsed()
            };
            elapsed = clock.saturating_sub(hold).as_millis() as u64;
            while input.frames < input.limit
                && (input.frames + 1200).min(input.limit) <= elapsed * 24
            {
                match input.next() {
                    Ok(pair) => pair.into_iter().for_each(&mut forward),
                    Err(e) => {
                        warn(e);
                        done = true;
                        break;
                    }
                }
            }
            done |= input.frames >= input.limit;
            elapsed = elapsed.min(input.limit / 24);
        }
        publish(&resumes, &mut warn);
        if done || last_meter.elapsed() >= Duration::from_millis(140) {
            let levels = match &recorder {
                Some(r) => r.levels(),
                None => std::mem::take(&mut file.as_mut().unwrap().levels),
            };
            let _ = events.send(Event::Meter(elapsed, levels));
            last_meter = Instant::now();
        }
        if done {
            break;
        }
    }
    let _ = events.send(Event::Draining);
    if let Some(r) = recorder.take() {
        if let Err(e) = r.stop() {
            warn(e);
        }
        // The writer emits the remaining 100 ms as it finalizes the WAV.
        if transcribe {
            for p in packets.try_iter() {
                activity.observe(&p);
                if lanes[p.source].send(p).await.is_err() {
                    warn("Transcription ended early.".into());
                }
            }
        }
    }
    drop(lanes);
    while let Some(joined) = jobs.join_next().await {
        if let Err(e) = joined.map_err(|e| e.to_string()).and_then(|r| r) {
            warn(e);
        }
        publish(&resumes, &mut warn);
    }
    publish(&resumes, &mut warn);
    if let Some(dir) = &dir
        && transcribe
    {
        save(dir, &captions).map_err(|e| e.to_string())?;
    }
    last_error.map_or(Ok(()), Err)
}

// File checkpoints and the virtual list use the same identity and ordering.
pub fn upsert(lines: &mut Vec<Caption>, line: Caption) -> (usize, bool) {
    let key = (line.ms, line.source);
    match lines.binary_search_by_key(&key, |row| (row.ms, row.source)) {
        Ok(i) => {
            lines[i] = line;
            (i, true)
        }
        Err(i) => {
            lines.insert(i, line);
            (i, false)
        }
    }
}

fn save(dir: &Path, lines: &[Caption]) -> io::Result<()> {
    let temp = dir.join("transcript.tmp");
    let mut f = io::BufWriter::new(fs::File::create(&temp)?);
    for line in lines {
        writeln!(
            f,
            "[{:02}:{:02}] {} · {}",
            line.ms / 60000,
            line.ms / 1000 % 60,
            ["Me", "Others"][line.source],
            line.text
        )?;
    }
    f.flush()?;
    drop(f);
    fs::rename(temp, dir.join("transcript.txt"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn caption_delay_counts_only_pauses_after_the_segment_ended() {
        let ms = Duration::from_millis;
        // A 3s pause at audio time 2s, then a 1s pause at audio time 6s.
        let resumes = [(2000, ms(3000)), (6000, ms(4000))];
        assert_eq!(caption_delay(ms(4500), 2000, &[]), 2500);
        assert_eq!(caption_delay(ms(5500), 2000, &resumes[..1]), 3500);
        assert_eq!(caption_delay(ms(11000), 5500, &resumes), 2500);
        assert_eq!(caption_delay(ms(11000), 6500, &resumes), 500);
    }

    #[test]
    fn revisions_keep_other_sources_and_replace_the_live_row() {
        let mut lines = Vec::new();
        for (source, text) in [(1, "remote"), (0, "draft"), (0, "corrected")] {
            upsert(
                &mut lines,
                Caption {
                    ms: 30,
                    source,
                    text: text.into(),
                },
            );
        }
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "corrected");
        assert_eq!(lines[1].text, "remote");
    }

    fn fixture(path: &Path, frames: usize) {
        let mut wav = hound::WavWriter::create(
            path,
            hound::WavSpec {
                channels: 2,
                sample_rate: 24_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for _ in 0..frames {
            wav.write_sample(-2000_i16).unwrap();
            wav.write_sample(6000_i16).unwrap();
        }
        wav.finalize().unwrap();
    }

    #[test]
    fn archived_channels_have_separate_clocks_and_zero_padded_tails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input.wav");
        fixture(&path, 1300);
        let mut input = FileInput::open(&path, None).unwrap();
        let first = input.next().unwrap();
        assert_eq!((first[0].source, first[1].source), (0, 1));
        assert_eq!(first[0].pcm[0], -2000);
        let last = input.next().unwrap();
        assert_eq!(
            (last[1].ms, last[1].pcm[99], last[1].pcm[100]),
            (50, 6000, 0)
        );
        assert_eq!(input.frames, input.limit);
    }

    #[test]
    fn file_input_leaves_the_archive_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audio.wav");
        fixture(&path, 2400);
        let original = fs::read(&path).unwrap();
        let session = start(Source::File(path.clone(), None), false, Language::Polish).unwrap();
        session.worker.join().unwrap().unwrap();
        let events: Vec<_> = session.events.try_iter().collect();
        assert!(matches!(events[0], Event::Started(None, false)));
        assert!(matches!(events[1],Event::Meter(100,[a,b]) if a>0. && b>a));
        assert!(matches!(events[2], Event::Draining));
        assert_eq!(fs::read(path).unwrap(), original);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    #[ignore = "opens the Windows default output for a short loopback recording"]
    fn loopback_pause_and_finalize() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("capture.wav");
        let (tx, rx) = mpsc::sync_channel(240);
        let recorder = Recorder::start(&path, vec!["default-output".into()], tx).unwrap();
        thread::sleep(Duration::from_millis(500));
        recorder.pause(true);
        let paused = recorder.elapsed_ms();
        thread::sleep(Duration::from_millis(200));
        assert_eq!(recorder.elapsed_ms(), paused);
        recorder.pause(false);
        thread::sleep(Duration::from_millis(500));
        recorder.pause(true);
        let duration = recorder.elapsed_ms();
        assert!(recorder.error().is_none());
        recorder.stop().unwrap();
        let wav = hound::WavReader::open(path).unwrap();
        assert_eq!(wav.spec().channels, 2);
        assert_eq!(wav.spec().sample_rate, 24000);
        assert_eq!(u64::from(wav.duration()) / 24, duration);
        assert!(duration >= 900);
        let packets: Vec<_> = rx.into_iter().collect();
        assert!(packets.len() >= 18 && packets.iter().all(|p| p.source == 1));
    }
}
