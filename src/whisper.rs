use crate::{
    audio::Packet,
    live::{Feed, Settings, complete},
    store::Result,
};
use std::{
    collections::VecDeque,
    io::Cursor,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    process::Command,
    sync::{mpsc, watch},
    time::timeout,
};

fn runtime() -> Result<PathBuf> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let root = exe
        .parent()
        .ok_or(crate::i18n::tr(
            "App folder not found.",
            "Brak folderu aplikacji.",
        ))?
        .join("whisper");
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

// One queue per source. Keep 250 ms before speech, end on 600 ms of silence
// or after eight seconds even in a continuously noisy room.
#[derive(Default)]
struct Turn {
    packets: VecDeque<Packet>,
    active: bool,
    quiet: usize,
}

impl Turn {
    fn push(&mut self, packet: Packet) -> bool {
        let power = packet.pcm.iter().map(|&s| i64::from(s).pow(2)).sum::<i64>();
        let voiced = power > 115 * 115 * packet.pcm.len() as i64;
        self.packets.push_back(packet);
        if voiced {
            self.active = true;
            self.quiet = 0;
        } else if self.active {
            self.quiet += 1;
        } else if self.packets.len() > 5 {
            self.packets.pop_front();
        }
        self.quiet >= 12 || self.packets.len() >= 160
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

async fn recognize(root: &Path, audio: &[u8], lang: &str, prompt: &str) -> Result<String> {
    let mut cmd = Command::new(root.join("whisper-cli.exe"));
    cmd.current_dir(root)
        .args([
            "--no-prints",
            "-nt",
            "-ng",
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

pub async fn stream(
    source: usize,
    rx: &mut mpsc::Receiver<Packet>,
    feed: &Feed,
    dir: &Path,
    settings: watch::Receiver<Settings>,
) -> Result<()> {
    let root = runtime()?;
    let mut turn = Turn::default();
    loop {
        let closed = match timeout(Duration::from_millis(750), rx.recv()).await {
            Ok(Some(packet)) => {
                if !turn.push(packet) {
                    continue;
                }
                false
            }
            Ok(None) => true,
            Err(_) => false, // Pause: transcribe the pending phrase without waiting for resume.
        };
        if let Some((ms, pcm)) = turn.finish() {
            feed.lock()
                .unwrap()
                .spans
                .insert((ms, source), (ms + pcm.len() as u64 / 24, 0));
            let audio = wav(&pcm).map_err(|e| {
                localized_format!(
                    crate::i18n::current(),
                    "Audio preparation error: {e}",
                    "Błąd przygotowania audio: {e}"
                )
            })?;
            let s = settings.borrow().clone();
            let prompt = format!("{} {}", s.keywords.join(", "), s.context);
            match recognize(&root, &audio, language(&s.languages), &prompt).await {
                Ok(text) if !text.is_empty() => complete(feed, dir, source, ms, &text)?,
                Ok(_) => {}
                Err(e) => feed.lock().unwrap().error = Some(e),
            }
        }
        if closed {
            return Ok(());
        }
    }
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
            assert!(!turn.push(frame(i * 50, 0)));
        }
        assert_eq!(turn.packets.len(), 5);
        assert!(!turn.push(frame(1500, 1000)));
        for i in 1..=12 {
            assert_eq!(turn.push(frame(1500 + i * 50, 0)), i == 12);
        }
        let (ms, pcm) = turn.finish().unwrap();
        assert_eq!(ms, 1250);
        assert_eq!(pcm.len(), 18 * 1200);
        turn.push(frame(2150, 0));
        assert!(turn.finish().is_none());
        turn.push(frame(2200, 500));
        assert_eq!(turn.finish().unwrap().0, 2200);
    }

    #[test]
    fn continuous_speech_is_capped_and_resampled() {
        let mut turn = Turn::default();
        for i in 0..160 {
            assert_eq!(turn.push(frame(i * 50, i16::MIN)), i == 159);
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
        let text = recognize(&repo.join("dist/whisper"), &data, "pl", "")
            .await
            .unwrap();
        println!("{text}");
        assert!(text.split_whitespace().count() >= 2);
    }
}
