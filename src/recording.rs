use crate::{audio::SPEC, i18n::tr, store::Result};
use flac_codec::{
    decode::{FlacSampleReader, Metadata},
    encode::{FlacSampleWriter, Options},
};
use hound::WavReader;
use std::{
    fs,
    io::{BufReader, BufWriter, Write},
    path::Path,
};

pub fn stem(file: &str) -> Option<&str> {
    file.strip_suffix(".wav")
        .or_else(|| file.strip_suffix(".flac"))
}

pub enum Outcome {
    Empty,
    Compressed { wav_kept: bool },
}

pub fn compress(path: &Path) -> Result<Outcome> {
    convert(path).map_err(|e| e.to_string())
}

type Conversion<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn convert(path: &Path) -> Conversion<Outcome> {
    let mut wav = WavReader::open(path)?;
    if wav.spec() != SPEC {
        return Err("Invalid recording".into());
    }
    if wav.duration() == 0 {
        return Ok(Outcome::Empty);
    }
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    {
        let mut output = BufWriter::new(temp.as_file_mut());
        let mut writer = FlacSampleWriter::new(
            &mut output,
            Options::fast().no_padding().seektable_seconds(2),
            SPEC.sample_rate,
            16,
            2,
            Some(u64::from(wav.len())),
        )?;
        let mut block = Vec::with_capacity(8192);
        for sample in wav.samples::<i16>() {
            block.push(i32::from(sample?));
            if block.len() == 8192 {
                writer.write(&block)?;
                block.clear();
            }
        }
        if !block.is_empty() {
            writer.write(&block)?;
        }
        writer.finalize()?;
        output.flush()?;
    }
    temp.as_file().sync_all()?;
    wav.seek(0)?;
    verify(&mut wav, temp.path())?;
    temp.persist_noclobber(path.with_extension("flac"))?;
    drop(wav);
    // A player or scanner can temporarily deny deletion on Windows.
    for delay in [0, 50, 150, 300] {
        std::thread::sleep(std::time::Duration::from_millis(delay));
        match fs::remove_file(path) {
            Ok(()) => return Ok(Outcome::Compressed { wav_kept: false }),
            Err(e) if e.raw_os_error() == Some(32) => continue,
            Err(_) => break,
        }
    }
    Ok(Outcome::Compressed { wav_kept: true })
}

fn verify(wav: &mut WavReader<BufReader<fs::File>>, path: &Path) -> Conversion<()> {
    let reader = FlacSampleReader::open(path)?;
    if reader.channel_count() != 2
        || reader.sample_rate() != SPEC.sample_rate
        || reader.bits_per_sample() != 16
        || reader.total_samples() != Some(u64::from(wav.duration()))
    {
        return Err("FLAC format mismatch".into());
    }
    let mut decoded = reader.into_iter();
    for sample in wav.samples::<i16>() {
        if decoded.next().transpose()? != Some(i32::from(sample?)) {
            return Err("FLAC sample mismatch".into());
        }
    }
    if decoded.next().is_some() {
        return Err("Unexpected FLAC data".into());
    }
    Ok(())
}

pub fn duration_ms(path: &Path) -> Result<u64> {
    let frames = if path.extension().is_some_and(|ext| ext == "flac") {
        FlacSampleReader::open(path)
            .map_err(|e| e.to_string())?
            .total_samples()
            .unwrap_or_default()
    } else {
        u64::from(WavReader::open(path).map_err(|e| e.to_string())?.duration())
    };
    Ok(frames / 24)
}

pub fn clip(path: &Path, source: usize, start_ms: u64, length_ms: u64) -> Result<Vec<i16>> {
    let start = start_ms.saturating_mul(24);
    let count = length_ms.min(30000) as usize * 24;
    let validate = |channels: usize, rate: u32, bits: u32, frames: u64| -> Result<()> {
        if !(1..=2).contains(&channels) || rate != SPEC.sample_rate || bits != 16 {
            return Err(tr(
                "Unsupported recording format.",
                "Nieobsługiwany format nagrania.",
            )
            .into());
        }
        if start >= frames {
            return Err(tr("Outside the recording.", "Fragment poza nagraniem.").into());
        }
        Ok(())
    };
    if path.extension().is_some_and(|ext| ext == "flac") {
        let mut reader = FlacSampleReader::open(path).map_err(|e| e.to_string())?;
        let channels = usize::from(reader.channel_count());
        validate(
            channels,
            reader.sample_rate(),
            reader.bits_per_sample(),
            reader.total_samples().unwrap_or_default(),
        )?;
        reader.seek(start).map_err(|e| e.to_string())?;
        reader
            .into_iter()
            .skip(source % channels)
            .step_by(channels)
            .take(count)
            .map(|s| s.map(|v| v as i16).map_err(|e| e.to_string()))
            .collect()
    } else {
        let mut wav = WavReader::open(path).map_err(|e| e.to_string())?;
        let spec = wav.spec();
        let channels = usize::from(spec.channels);
        validate(
            channels,
            spec.sample_rate,
            spec.bits_per_sample.into(),
            wav.duration().into(),
        )?;
        wav.seek(start as u32).map_err(|e| e.to_string())?;
        wav.samples::<i16>()
            .skip(source % channels)
            .step_by(channels)
            .take(count)
            .collect::<hound::Result<_>>()
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_wav(path: &Path, last: i16) {
        let mut wav = hound::WavWriter::create(path, SPEC).unwrap();
        for i in 0..120_001 {
            wav.write_sample((i % 500) as i16).unwrap();
            wav.write_sample(if i == 120_000 { last } else { -(i as i16 / 2) })
                .unwrap();
        }
        wav.finalize().unwrap();
    }

    #[test]
    fn locked_wav_does_not_invalidate_published_flac() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("audio.wav");
        write_wav(&wav, 4);
        let _lock = fs::File::options()
            .read(true)
            .share_mode(1)
            .open(&wav)
            .unwrap();
        assert!(matches!(
            compress(&wav),
            Ok(Outcome::Compressed { wav_kept: true })
        ));
        assert!(wav.exists());
        assert_eq!(duration_ms(&wav.with_extension("flac")).unwrap(), 5000);
    }

    #[test]
    fn empty_segment_stays_wav() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("audio.wav");
        hound::WavWriter::create(&wav, SPEC)
            .unwrap()
            .finalize()
            .unwrap();
        assert!(matches!(compress(&wav), Ok(Outcome::Empty)));
        assert_eq!(duration_ms(&wav).unwrap(), 0);
        assert!(!wav.with_extension("flac").exists());
    }

    #[test]
    fn lossless_seek_and_tail() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("audio.wav");
        let flac = wav.with_extension("flac");
        write_wav(&wav, i16::MIN);
        let expected = clip(&wav, 1, 4011, 2000).unwrap();
        let bytes = fs::metadata(&wav).unwrap().len();
        compress(&wav).unwrap();
        assert!(!wav.exists());
        assert!(fs::metadata(&flac).unwrap().len() < bytes);
        assert_eq!(duration_ms(&flac).unwrap(), 5000);
        assert_eq!(clip(&flac, 1, 4011, 2000).unwrap(), expected);
        assert_eq!(clip(&flac, 0, 0, 1).unwrap(), (0..24).collect::<Vec<i16>>());
        assert!(clip(&flac, 1, 5001, 10).is_err());
    }

    #[test]
    fn rejects_changed_last_sample_and_preserves_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("audio.wav");
        let flac = wav.with_extension("flac");
        write_wav(&wav, 0);
        compress(&wav).unwrap();
        let original = fs::read(&flac).unwrap();
        write_wav(&wav, 1);
        let replacement = fs::read(&wav).unwrap();
        assert!(verify(&mut WavReader::open(&wav).unwrap(), &flac).is_err());
        assert!(compress(&wav).is_err());
        assert_eq!(fs::read(&flac).unwrap(), original);
        assert_eq!(fs::read(&wav).unwrap(), replacement);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
