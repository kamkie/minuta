use crate::{i18n::tr, recording, store::Result};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

pub(super) fn runtime() -> Option<PathBuf> {
    let root = crate::runtime_dir("speakers")?;
    [
        "env/Scripts/python.exe",
        "sortformer.onnx",
        "sortformer_stream.py",
        "wav2vec2_fairseq_base_ls960_asr_ls960.pth",
        "pl/pytorch_model.bin",
        "pl/config.json",
        "pl/preprocessor_config.json",
        "pl/vocab.json",
        "pl/special_tokens_map.json",
        "nltk/tokenizers/punkt_tab/english/abbrev_types.txt",
        "nltk/tokenizers/punkt_tab/polish/abbrev_types.txt",
    ]
    .iter()
    .all(|f| root.join(f).is_file())
    .then_some(root)
}

pub fn enhanced() -> bool {
    runtime().is_some()
}

/// One label for an unambiguous turn, otherwise one timestamp and label per word.
pub type WordLabels = Vec<(u64, u8)>;

#[derive(serde::Deserialize)]
struct Reply {
    turns: Vec<WordLabels>,
}

pub async fn align(
    files: &[(u64, PathBuf)],
    rows: &[(u64, u64, u64, &str)],
    languages: &[String],
    mut progress: impl FnMut(usize, usize),
) -> Result<Vec<WordLabels>> {
    let failed = tr(
        "Speaker analysis failed. Kept the previous labels.",
        "Nie udało się rozpoznać mówców. Zachowano poprzednie oznaczenia.",
    );
    let root = runtime().ok_or(failed)?;
    // Files are consecutive in the worker, even after a pause or a resumed session.
    let mut total = 0u64;
    let mut segments = std::collections::BTreeMap::new();
    for (offset, path) in files {
        let length = recording::duration_ms(path)?;
        segments.insert(*offset, (total, length));
        total = total.checked_add(length).ok_or(failed)?;
    }
    let mut input_rows = Vec::new();
    for &(offset, start, end, text) in rows {
        let &(base, length) = segments.get(&offset).ok_or(failed)?;
        let a = start.checked_sub(offset).ok_or(failed)?;
        let b = end.saturating_sub(offset).min(length);
        if a >= b {
            return Err(failed.into());
        }
        input_rows.push((base + a, base + b, text));
    }
    let mut request =
        serde_json::to_vec(&serde_json::json!({"rows":input_rows,"languages":languages}))
            .map_err(|_| failed)?;
    request.push(b'\n');
    let mut cmd = Command::new(root.join("env/Scripts/python.exe"));
    cmd.current_dir(&root)
        .args([
            "-I",
            "-B",
            "-u",
            "-c",
            include_str!("../nemotron.py"),
            "--full",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let work = async {
        let mut child = cmd.spawn().map_err(|_| failed)?;
        let mut stdin = child.stdin.take().ok_or(failed)?;
        stdin.write_all(&request).await.map_err(|_| failed)?;
        for (i, (offset, path)) in files.iter().enumerate() {
            let length = segments[offset].1;
            let mut start = 0;
            while start < length {
                let ms = (length - start).min(30000);
                let samples = recording::computer_clip(path, start, ms)?;
                let pcm: Vec<_> = samples.into_iter().flat_map(i16::to_le_bytes).collect();
                stdin.write_all(&pcm).await.map_err(|_| failed)?;
                start += ms;
                progress(
                    i * 100 + (start * 100 / length) as usize,
                    files.len() * 100 + 1,
                );
            }
        }
        drop(stdin);
        let output = child.wait_with_output().await.map_err(|_| failed)?;
        if !output.status.success() {
            return Err(failed.into());
        }
        let mut reply: Reply = serde_json::from_slice(&output.stdout).map_err(|_| failed)?;
        if reply.turns.len() != rows.len() {
            return Err(failed.into());
        }
        for ((words, &(a, b, text)), &(_, start, _, _)) in
            reply.turns.iter_mut().zip(&input_rows).zip(rows)
        {
            if words.is_empty()
                || (words.len() != 1 && words.len() != text.split_whitespace().count())
            {
                return Err(failed.into());
            }
            let mut last = a;
            for (ms, id) in words {
                if *id > 8 || *ms < last || *ms >= b {
                    return Err(failed.into());
                }
                last = *ms;
                *ms = start.checked_add(*ms - a).ok_or(failed)?;
            }
        }
        progress(files.len() * 100 + 1, files.len() * 100 + 1);
        Ok(reply.turns)
    };
    timeout(Duration::from_secs(180 + total / 500), work)
        .await
        .map_err(|_| failed)?
}
