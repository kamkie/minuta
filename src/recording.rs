use crate::{audio::SPEC, i18n::tr, store::Result};
use flac_codec::{
    decode::{FlacSampleReader, Metadata},
    encode::{FlacSampleWriter, Options},
};
use hound::WavReader;
use std::{
    fs,
    io::{BufReader, BufWriter, Seek, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};

use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ,
        FileDispositionInfo, SetFileInformationByHandle,
    },
};

// Bind cleanup to the open file, even if Minuta exits during conversion.
fn delete_on_close(file: &fs::File, delete: bool) -> windows::core::Result<()> {
    let info = FILE_DISPOSITION_INFO {
        DeleteFile: u8::from(delete),
    };
    // SAFETY: the borrowed handle and disposition buffer remain valid for this call.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            std::ptr::from_ref(&info).cast(),
            std::mem::size_of_val(&info) as u32,
        )
    }
}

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
    // Reserve deletion rights before reading so cleanup cannot remove a replacement file.
    let mut source = None;
    for delay in [0, 50, 150, 300] {
        std::thread::sleep(std::time::Duration::from_millis(delay));
        match fs::File::options()
            .access_mode((FILE_GENERIC_READ | DELETE).0)
            .share_mode(FILE_SHARE_READ.0)
            .open(path)
        {
            Ok(file) => {
                source = Some(file);
                break;
            }
            Err(e) if e.raw_os_error() == Some(32) => continue,
            Err(_) => break,
        }
    }
    let source = match source {
        Some(file) => file,
        None => fs::File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(path)?,
    };
    let mut wav = WavReader::new(BufReader::new(&source))?;
    if wav.spec() != SPEC {
        return Err("Invalid recording".into());
    }
    if wav.duration() == 0 {
        return Ok(Outcome::Empty);
    }
    let mut temp = tempfile::Builder::new().make_in(path.parent().unwrap(), |name| {
        fs::File::options()
            .write(true)
            .create_new(true)
            .access_mode((FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE).0)
            .open(name)
    })?;
    delete_on_close(temp.as_file(), true)?;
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
    temp.as_file_mut().rewind()?;
    verify(&mut wav, temp.as_file())?;
    delete_on_close(temp.as_file(), false)?;
    temp.persist_noclobber(path.with_extension("flac"))?;
    Ok(Outcome::Compressed {
        wav_kept: delete_on_close(&source, true).is_err(),
    })
}

fn verify(wav: &mut WavReader<impl std::io::Read>, file: &fs::File) -> Conversion<()> {
    let reader = FlacSampleReader::new(BufReader::new(file))?;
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
    let (channels, samples) = read_frames(path, start_ms, length_ms.min(30000))?;
    Ok(samples
        .into_iter()
        .skip(source % channels)
        .step_by(channels)
        .collect())
}

pub struct RepairClip {
    pub pcm: Vec<i16>,
    pub echo_reduced: bool,
}

pub fn computer_clip(path: &Path, start: u64, ms: u64) -> Result<Vec<i16>> {
    let (channels, pcm) = read_frames(path, start, ms.min(30000))?;
    if channels != 2 || pcm.len() != ms as usize * 48 {
        return Err(tr(
            "Expected a complete stereo recording.",
            "Wymagane jest pełne nagranie stereo.",
        )
        .into());
    }
    Ok(pcm.into_iter().skip(1).step_by(2).collect())
}

pub fn repair_mic(path: &Path, start_ms: u64, length_ms: u64) -> Result<RepairClip> {
    // Start on the recording's 50 ms grid. One second covers the delay
    // search, correlation windows and remembered reflection before the clip.
    let start = start_ms.saturating_sub(1000) / 50 * 50;
    let lead = start_ms - start;
    let length = length_ms.min(30000);
    let (channels, samples) = read_frames(path, start, (lead + length).div_ceil(50) * 50)?;
    let skip = lead as usize * 24;
    let count = length as usize * 24;
    if channels == 1 {
        return Ok(RepairClip {
            pcm: samples.into_iter().skip(skip).take(count).collect(),
            echo_reduced: false,
        });
    }
    let pcm: Vec<_> = crate::audio::filtered_mic(&samples)
        .into_iter()
        .skip(skip)
        .take(count)
        .collect();
    let echo_reduced = pcm
        .iter()
        .zip(samples.as_chunks::<2>().0.iter().skip(skip))
        .any(|(&mic, frame)| mic != frame[0]);
    Ok(RepairClip { pcm, echo_reduced })
}

fn read_frames(path: &Path, start_ms: u64, length_ms: u64) -> Result<(usize, Vec<i16>)> {
    let start = start_ms.saturating_mul(24);
    let count = length_ms as usize * 24;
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
        let samples = reader
            .into_iter()
            .take(count * channels)
            .map(|s| s.map(|v| v as i16).map_err(|e| e.to_string()))
            .collect::<Result<_>>()?;
        Ok((channels, samples))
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
        let samples = wav
            .samples::<i16>()
            .take(count * channels)
            .collect::<hound::Result<_>>()
            .map_err(|e| e.to_string())?;
        Ok((channels, samples))
    }
}

#[cfg(test)]
pub fn replay(path: &Path) -> Box<dyn Iterator<Item = i16>> {
    if path.extension().is_some_and(|ext| ext == "flac") {
        let reader = FlacSampleReader::open(path).unwrap();
        assert_eq!(
            (
                reader.channel_count(),
                reader.bits_per_sample(),
                reader.sample_rate()
            ),
            (2, 16, SPEC.sample_rate)
        );
        Box::new(reader.into_iter().map(|s| s.unwrap() as i16))
    } else {
        let reader = WavReader::open(path).unwrap();
        assert_eq!(reader.spec(), SPEC);
        Box::new(reader.into_samples::<i16>().map(|s| s.unwrap()))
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
        let original: Vec<_> = replay(&wav).collect();
        let bytes = fs::metadata(&wav).unwrap().len();
        compress(&wav).unwrap();
        assert!(!wav.exists());
        assert!(replay(&flac).eq(original));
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
        assert!(
            verify(
                &mut WavReader::open(&wav).unwrap(),
                &fs::File::open(&flac).unwrap()
            )
            .is_err()
        );
        assert!(compress(&wav).is_err());
        assert_eq!(fs::read(&flac).unwrap(), original);
        assert_eq!(fs::read(&wav).unwrap(), replacement);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
