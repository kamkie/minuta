use crate::audio::Packet;
use std::sync::{Arc, Mutex};
type Result<T> = std::result::Result<T, String>;
use std::{
    collections::VecDeque,
    io::Cursor,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncWriteExt, process::Command, sync::mpsc, time::timeout};

pub(crate) fn runtime() -> Result<PathBuf> {
    let root = crate::runtime_dir("whisper").ok_or(crate::i18n::tr(
        "App folder not found.",
        "Brak folderu aplikacji.",
    ))?;
    for name in [
        "whisper-cli.exe",
        "model.bin",
        "whisper.dll",
        "ggml.dll",
        "ggml-base.dll",
    ] {
        if !root.join(name).is_file() {
            return Err(localized_format!(
                crate::i18n::current(),
                "Missing whisper/{name}. Run whisper.ps1.",
                "Brakuje pliku whisper/{name}. Uruchom whisper.ps1."
            ));
        }
    }
    Ok(root)
}

pub fn check() -> Result<()> {
    runtime().map(|_| ())
}

// Each source has its own queue. Limit continuous speech to eight seconds.
#[derive(Default)]
struct Turn {
    packets: VecDeque<Packet>,
    active: bool,
    quiet: usize,
}

impl Turn {
    fn push(&mut self, packet: Packet, detection: Detection) -> bool {
        let voiced = detection.voiced(&packet);
        self.packets.push_back(packet);
        if voiced {
            self.active = true;
            self.quiet = 0;
        } else if self.active {
            self.quiet += 1;
        } else if self.packets.len() > detection.preroll {
            self.packets.pop_front();
        }
        self.quiet >= detection.silence || self.packets.len() >= 160
    }

    fn finish(&mut self) -> Option<(u64, Vec<i16>)> {
        let turn = std::mem::take(self);
        if !turn.active {
            return None;
        }
        let ms = turn.packets.front()?.ms;
        let pcm = turn.packets.into_iter().flat_map(|p| p.pcm).collect();
        Some((ms, pcm))
    }
}

fn wav(pcm: &[i16]) -> hound::Result<Vec<u8>> {
    let mut buffer = Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(
        &mut buffer,
        hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    // Two equal 16 kHz intervals span three 24 kHz samples.
    for triplet in pcm.as_chunks::<3>().0 {
        let a = i32::from(triplet[0]);
        let b = i32::from(triplet[1]);
        let c = i32::from(triplet[2]);
        writer.write_sample(((2 * a + b) / 3) as i16)?;
        writer.write_sample(((b + 2 * c) / 3) as i16)?;
    }
    // Whisper needs at least one second of input for short replies.
    for _ in writer.duration()..16_000 {
        writer.write_sample(0_i16)?;
    }
    writer.finalize()?;
    Ok(buffer.into_inner())
}

fn language(languages: &[String]) -> &str {
    match languages {
        [one] if !one.trim().is_empty() => one.trim(),
        _ => "auto",
    }
}

pub(crate) async fn recognize(
    root: &Path,
    audio: &[u8],
    lang: &str,
    prompt: &str,
    allow_gpu: bool,
) -> Result<String> {
    let mut cmd = Command::new(root.join("whisper-cli.exe"));
    cmd.current_dir(root)
        .args([
            "--no-prints",
            "-nt",
            "-m",
            "model.bin",
            "-l",
            lang,
            // With stdin as input, b5130 defaults the output basename to "-" and
            // suppresses segment callbacks. No output file format is enabled.
            "-of",
            "transcript",
            "-f",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    if !allow_gpu {
        cmd.arg("-ng");
    }
    if !prompt.trim().is_empty() {
        cmd.arg("--prompt")
            .arg(prompt.trim().chars().take(500).collect::<String>());
    }
    let task = async {
        let mut child = cmd.spawn().map_err(|e| {
            localized_format!(
                crate::i18n::current(),
                "Could not start Whisper: {e}",
                "Nie można uruchomić Whisper: {e}"
            )
        })?;
        let mut pipe = child.stdin.take().ok_or(crate::i18n::tr(
            "Whisper has no audio input.",
            "Brak wejścia audio Whisper.",
        ))?;
        let write = async move {
            pipe.write_all(audio).await?;
            pipe.shutdown().await
        };
        let (_, output) = tokio::try_join!(write, child.wait_with_output()).map_err(|e| {
            localized_format!(
                crate::i18n::current(),
                "Whisper communication error: {e}",
                "Błąd komunikacji z Whisper: {e}"
            )
        })?;
        // Some CLI input errors are reported only on stderr with a zero exit code.
        if !output.status.success()
            || String::from_utf8_lossy(&output.stderr)
                .lines()
                .any(|s| s.starts_with("error:"))
        {
            return Err(crate::i18n::tr(
                "Whisper could not transcribe the recording. Check the model and language.",
                "Whisper nie rozpoznał nagrania. Sprawdź model i język.",
            )
            .into());
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "))
    };
    timeout(Duration::from_secs(45), task)
        .await
        .map_err(|_| crate::i18n::tr("Whisper is not responding.", "Whisper nie odpowiada."))?
}

#[derive(Clone, Copy)]
pub struct Detection {
    pub threshold: i64,
    pub preroll: usize,
    pub silence: usize,
}

impl Detection {
    pub fn voiced(self, packet: &Packet) -> bool {
        let power = packet.pcm.iter().map(|&s| i64::from(s).pow(2)).sum::<i64>();
        power > self.threshold.pow(2) * packet.pcm.len() as i64
    }
}

const STANDARD: Detection = Detection {
    threshold: 115,
    preroll: 5,
    silence: 12,
};

pub async fn next_turn(
    rx: &mut mpsc::Receiver<Packet>,
    detection: Detection,
) -> Option<(u64, Vec<i16>)> {
    let mut turn = Turn::default();
    loop {
        match timeout(Duration::from_millis(750), rx.recv()).await {
            Ok(Some(packet)) => {
                if !turn.push(packet, detection) {
                    continue;
                }
            }
            Ok(None) => return turn.finish(),
            Err(_) => {} // Flush speech on pause without waiting for resume.
        }
        if let Some(phrase) = turn.finish() {
            return Some(phrase);
        }
    }
}

pub(crate) fn prepare_audio(pcm: &[i16]) -> Result<Vec<u8>> {
    wav(pcm).map_err(|e| {
        localized_format!(
            crate::i18n::current(),
            "Audio preparation error: {e}",
            "Błąd przygotowania audio: {e}"
        )
    })
}

const QUIET_SPEECH: Detection = Detection {
    threshold: 55,
    preroll: 8,
    silence: 15,
};
const MAX_SAMPLES: usize = 16 * 24_000;

#[derive(Clone, Default)]
pub struct Activity(Arc<[Mutex<VecDeque<u64>>; 2]>);
impl Activity {
    pub fn observe(&self, p: &Packet) {
        if QUIET_SPEECH.voiced(p) {
            let mut times = self.0[p.source].lock().unwrap();
            // The context window, gap and pending packet queue fit in a minute.
            if times.len() == 1200 {
                times.pop_front();
            }
            times.push_back(p.ms);
        }
    }

    // Capture can be ahead of decoding. A later reply cannot break the
    // context of a phrase already in the queue.
    fn between(&self, source: usize, from: u64, until: u64) -> bool {
        self.0[source]
            .lock()
            .unwrap()
            .iter()
            .rev()
            .any(|&t| (from..=until).contains(&t))
    }
}

#[derive(Default)]
struct Block {
    start: u64,
    end: u64,
    pcm: Vec<i16>,
    published: String,
}
impl Block {
    fn append(&mut self, ms: u64, pcm: &[i16], speaker_changed: bool) {
        // Keep the original samples and a bounded amount of silence around each
        // phrase. A speaker change, long gap or full window starts a new row.
        if self.pcm.is_empty()
            || speaker_changed
            || ms.saturating_sub(self.end) > 12_000
            || self.pcm.len() + pcm.len() > MAX_SAMPLES
        {
            self.pcm.clear();
            self.published.clear();
            self.start = ms;
        }
        self.end = ms + pcm.len() as u64 / 24;
        self.pcm.extend_from_slice(pcm);
    }
}

// A longer decode can drop a phrase, especially with repeated answers.
// Keep the previous row and retry only the new audio if the revision regresses.
fn extends(previous: &str, next: &str) -> bool {
    let words = |s: &str| {
        s.split_whitespace()
            .map(|w| {
                w.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase()
            })
            .collect::<Vec<_>>()
    };
    let old = words(previous);
    let new = words(next);
    new.len() > old.len()
        && (old.len() < 3
            || old
                .iter()
                .take(3)
                .any(|w| new.iter().take(4).any(|v| w == v)))
}

pub async fn stream(
    source: usize,
    rx: &mut mpsc::Receiver<Packet>,
    feed: &crate::live::Feed,
    dir: &Path,
    settings: tokio::sync::watch::Receiver<crate::live::Settings>,
    activity: Activity,
) -> Result<()> {
    let root = runtime()?;
    let mut block = Block::default();
    let mut previous = Vec::new();
    let adaptive = settings.borrow().adaptive && !cfg!(feature = "webview");
    let detection = if adaptive { QUIET_SPEECH } else { STANDARD };
    while let Some((ms, pcm)) = next_turn(rx, detection).await {
        let s = settings.borrow().clone();
        let changed = !adaptive
            || previous != s.languages
            || activity.between(1 - source, block.start, ms)
            || (source == 1 && s.voices);
        let prompt = format!("{} {}", s.keywords.join(", "), s.context);
        previous = s.languages;
        block.append(ms, &pcm, changed);
        loop {
            let audio = prepare_audio(&block.pcm)?;
            let result = recognize(
                &root,
                &audio,
                language(&previous),
                &prompt,
                !cfg!(feature = "webview"),
            )
            .await;
            if let Ok(next) = &result
                && !block.published.is_empty()
                && !extends(&block.published, next)
            {
                block.append(ms, &pcm, true);
                continue;
            }
            feed.lock()
                .unwrap()
                .spans
                .insert((block.start, source), (block.end, 0));
            match result {
                Ok(text) if !text.is_empty() => {
                    crate::live::complete(feed, dir, source, block.start, &text)?;
                    block.published = text;
                }
                Err(e) => feed.lock().unwrap().error = Some(e),
                _ => {}
            }
            break;
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ms: u64, sample: i16) -> Packet {
        Packet {
            source: 0,
            ms,
            pcm: vec![sample; 1200],
        }
    }

    #[test]
    fn segments_have_preroll_and_flush_on_silence_or_end() {
        let mut turn = Turn::default();
        for i in 0..30 {
            assert!(!turn.push(frame(i * 50, 0), STANDARD));
        }
        assert_eq!(turn.packets.len(), 5);
        assert!(!turn.push(frame(1500, 1000), STANDARD));
        for i in 1..=12 {
            assert_eq!(turn.push(frame(1500 + i * 50, 0), STANDARD), i == 12);
        }
        let (ms, pcm) = turn.finish().unwrap();
        assert_eq!(ms, 1250);
        assert_eq!(pcm.len(), 18 * 1200);
        turn.push(frame(2150, 0), STANDARD);
        assert!(turn.finish().is_none());
        turn.push(frame(2200, 500), STANDARD);
        assert_eq!(turn.finish().unwrap().0, 2200);
    }

    #[test]
    fn continuous_speech_is_capped_and_resampled() {
        let mut turn = Turn::default();
        for i in 0..160 {
            assert_eq!(turn.push(frame(i * 50, i16::MIN), STANDARD), i == 159);
        }
        let data = wav(&turn.finish().unwrap().1).unwrap();
        let reader = hound::WavReader::new(Cursor::new(data)).unwrap();
        assert_eq!(reader.spec().sample_rate, 16_000);
        assert_eq!(reader.duration(), 128_000);
        assert!(reader.into_samples::<i16>().all(|v| v.unwrap() == i16::MIN));
        assert_eq!(language(&["pl".into()]), "pl");
        assert_eq!(language(&["pl".into(), "en".into()]), "auto");
        assert_eq!(language(&[]), "auto");
    }

    #[tokio::test]
    #[ignore = "requires dist/whisper and a synthetic Polish 16 kHz WAV fixture"]
    async fn polish_fixture() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
        let data = std::fs::read(repo.join("_scratch/speech/audio.wav")).unwrap();
        let text = recognize(&repo.join("dist/whisper"), &data, "pl", "", false)
            .await
            .unwrap();
        println!("{text}");
        assert!(text.split_whitespace().count() >= 2);
    }
    #[test]
    fn future_replies_do_not_split_queued_phrases() {
        let activity = Activity::default();
        for ms in [9000, 13000, 16000] {
            activity.observe(&Packet {
                source: 1,
                ms,
                pcm: vec![100; 1200],
            });
        }
        assert!(!activity.between(1, 10000, 11500));
        assert!(activity.between(1, 10000, 14000));
        assert!(!activity.between(0, 10000, 14000));
    }

    #[test]
    fn revisions_must_add_speech_and_keep_context() {
        assert!(extends(
            "Dzień dobry, zaczynamy.",
            "Dzień dobry. Zaczynamy od budżetu."
        ));
        assert!(!extends("Dzień dobry, zaczynamy.", "Zaczynamy."));
        assert!(!extends("Dzień dobry, zaczynamy.", "Termin jest w środę."));
        assert!(!extends("Tak.", "Tak."));
    }

    #[test]
    fn short_phrases_keep_context_until_the_speaker_changes() {
        let mut b = Block::default();
        b.append(100, &[1; 2400], false);
        b.append(5200, &[2; 2400], false);
        assert_eq!((b.start, b.end, b.pcm.len()), (100, 5300, 4800));
        b.append(7200, &[3; 2400], true);
        assert_eq!((b.start, b.end, b.pcm.len()), (7200, 7300, 2400));
        b.append(25000, &[4; 2400], false);
        assert_eq!(b.start, 25000);
        b.append(26000, &vec![1; MAX_SAMPLES], false);
        assert_eq!(b.start, 26000);
    }

    #[tokio::test]
    async fn quiet_speech_survives_the_gate_and_silence_flushes_it() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        for n in 0..50 {
            tx.send(Packet {
                source: 0,
                ms: n * 50,
                pcm: vec![if (16..32).contains(&n) { 85 } else { 0 }; 1200],
            })
            .await
            .unwrap();
        }
        drop(tx);
        let (ms, pcm) = next_turn(&mut rx, QUIET_SPEECH).await.unwrap();
        assert_eq!(ms, 400);
        assert_eq!(pcm.len(), (8 + 16 + 15) * 1200);
        assert!(next_turn(&mut rx, QUIET_SPEECH).await.is_none());
    }
}
