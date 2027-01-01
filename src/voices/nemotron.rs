use super::evidence::{Sample, exchange};
use crate::{i18n::tr, recording, store::Result};
use std::collections::BTreeMap;
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

fn activity_installed(root: &std::path::Path) -> bool {
    // The fallback aligner checks its own language pack when it loads. Timed
    // captions and speaker activity work without either wav2vec2 model.
    [
        "env/Scripts/python.exe",
        "sortformer.onnx",
        "sortformer_stream.py",
    ]
    .iter()
    .all(|f| root.join(f).is_file())
}

pub(super) fn timed_runtime() -> Option<PathBuf> {
    crate::runtime_dir("speakers").filter(|root| activity_installed(root))
}

pub fn timed_available() -> bool {
    timed_runtime().is_some()
}

fn aligner_installed(root: &std::path::Path) -> bool {
    [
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
}

pub(super) fn runtime() -> Option<PathBuf> {
    timed_runtime().filter(|root| aligner_installed(root))
}

pub fn enhanced() -> bool {
    runtime().is_some()
}

/// One label for an unambiguous turn, otherwise one timestamp and label per word.
pub type WordLabels = Vec<(u64, u8)>;

#[derive(serde::Deserialize)]
struct Reply {
    turns: Vec<WordLabels>,
    fallback: std::collections::BTreeSet<usize>,
    frames: Vec<i8>,
    vectors: Vec<Option<Vec<f32>>>,
    live: std::collections::BTreeSet<usize>,
}

// Numbers are local to a model run. Match the second pass to the live run by
// exclusive speech overlap within each recorded segment, never by ID equality.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct VoiceTrack {
    spans: Vec<(u64, u64, usize)>,
    labels: Vec<String>,
}

impl VoiceTrack {
    pub fn capture(t: &super::Timeline, names: &BTreeMap<u64, String>) -> Option<Self> {
        if !t.separate {
            return None;
        }
        let mut spans: Vec<(u64, u64, usize)> = Vec::new();
        for &(a, b, id) in &t.spans {
            if id == 0 {
                continue;
            }
            if let Some(last) = spans.last_mut().filter(|s| s.1 == a && s.2 == id) {
                last.1 = b;
            } else {
                spans.push((a, b, id));
            }
        }
        let labels = t
            .numbers()
            .enumerate()
            .map(|(i, id)| names.get(&id).cloned().unwrap_or_else(|| t.name(i + 1)))
            .collect();
        (!spans.is_empty()).then_some(Self { spans, labels })
    }

    fn valid(&self) -> bool {
        let mut last = 0;
        self.spans.iter().all(|&(a, b, id)| {
            let ok = a >= last && b > a && (1..=8).contains(&id) && id <= self.labels.len();
            last = b;
            ok
        })
    }

    fn activity(&self, start: u64, end: u64) -> impl Iterator<Item = (u64, u64, usize)> + '_ {
        let i = self.spans.partition_point(|&(_, b, _)| b <= start);
        self.spans[i..]
            .iter()
            .take_while(move |&&(a, _, _)| a < end)
            .map(move |&(a, b, id)| (a.max(start), b.min(end), id))
    }

    fn prior(&self, start: u64, end: u64) -> Option<usize> {
        let mut totals = [0u64; 9];
        for (a, b, id) in self.activity(start, end) {
            totals[id] += b - a;
        }
        let (id, &ms) = totals.iter().enumerate().max_by_key(|(_, n)| *n)?;
        (ms >= 550
            && ms * 10 >= totals.iter().sum::<u64>() * 7
            && totals.iter().filter(|&&ms| ms >= 320).count() == 1
            && crate::speakers::number(&self.labels[id - 1]).is_some())
        .then_some(id)
    }

    fn short_frames(&self, start: u64, end: u64) -> Option<Vec<usize>> {
        if end - start > 2500 {
            return None;
        }
        let mut totals = [0u64; 9];
        let mut frames = vec![0; (end - start).div_ceil(80) as usize];
        for (a, b, id) in self.activity(start, end) {
            crate::speakers::number(&self.labels[id - 1])?;
            totals[id] += b - a;
            for (i, v) in frames.iter_mut().enumerate() {
                let center = (start + i as u64 * 80 + 40).min(end - 1);
                if (a..b).contains(&center) {
                    *v = id;
                }
            }
        }
        (totals.iter().filter(|&&ms| ms >= 320).count() == 2).then_some(frames)
    }

    pub fn last_number(&self) -> u64 {
        self.labels
            .iter()
            .filter_map(|s| crate::speakers::number(s))
            .filter(|&n| n <= u32::MAX as u64)
            .max()
            .unwrap_or_default()
    }

    #[cfg(test)]
    fn match_frames(&self, frames: &[i8], base: u64, length: u64) -> Names {
        self.correspondences(frames, base, length).0
    }

    fn correspondences(&self, frames: &[i8], base: u64, length: u64) -> (Names, [u8; 9]) {
        // A name needs coverage of the entire offline voice, including speech
        // missing from the live timeline. Clip boundary frames to this segment.
        let mut exclusive = [0u64; 9];
        let end = base + length;
        for i in base / 80..end.div_ceil(80) {
            if let Some(&v @ 1..=8) = frames.get(i as usize) {
                exclusive[v as usize] += end.min(i * 80 + 80) - base.max(i * 80);
            }
        }
        let mut weights = [[0u64; 9]; 9];
        let mut last = 0;
        for &(a, b, id) in &self.spans {
            if a < last || b <= a || id == 0 || id > 8 {
                return Default::default();
            }
            last = b;
            // Multiple live clusters may have been named as the same person.
            let Some(label) = self.labels.get(id - 1) else {
                return Default::default();
            };
            let group = 1 + self.labels[..id].iter().position(|v| v == label).unwrap();
            let a = base + a.min(length);
            let b = base + b.min(length);
            for i in a / 80..b.div_ceil(80) {
                if let Some(&v @ 1..=8) = frames.get(i as usize) {
                    let ms = b.min(i * 80 + 80) - a.max(i * 80);
                    weights[group][v as usize] += ms;
                    weights[group][0] += ms;
                    weights[0][v as usize] += ms;
                }
            }
        }
        let mut map = BTreeMap::new();
        let mut primary = [0; 9];
        for (i, name) in self.labels.iter().take(8).enumerate() {
            let numbered = crate::speakers::automatic_label(name);
            if !numbered && crate::store::validate_speaker(name).is_err() {
                continue;
            }
            for (j, &speech) in exclusive.iter().enumerate().skip(1) {
                let ms = weights[i + 1][j];
                // Multiple live voices can have the same main offline cluster.
                // This direction alone is evidence for comparisons, not a name.
                if numbered && ms >= 550 && ms * 10 >= weights[i + 1][0] * 7 {
                    primary[i + 1] = j as u8;
                }
                // Several distinct offline clusters can belong to the same person.
                // Only numbered labels require a one-to-one match.
                if ms >= 550
                    && ms * 10 >= weights[0][j] * 7
                    && ms * 10 >= (if numbered { weights[i + 1][0] } else { speech }) * 7
                {
                    map.insert(j as u8, name.clone());
                }
            }
        }
        (map, primary)
    }
}

pub struct Alignment {
    pub turns: Vec<WordLabels>,
    pub fallback: std::collections::BTreeSet<usize>,
    pub names: BTreeMap<u64, BTreeMap<u8, String>>,
    pub overrides: BTreeMap<usize, BTreeMap<u8, String>>,
}

type Names = BTreeMap<u8, String>;

// Keep live IDs local to a segment and to the one turn for which we have
// evidence. Rewriting the whole offline cluster would also relabel its peers.
fn reconcile(
    reply: &mut Reply,
    rows: &[(u64, u64, u64, &str)],
    tracks: &BTreeMap<u64, &VoiceTrack>,
    names: &BTreeMap<u64, Names>,
    primary: &BTreeMap<u64, [u8; 9]>,
) -> BTreeMap<usize, Names> {
    let mut overrides = BTreeMap::new();
    let mut groups = BTreeMap::<u64, Vec<(usize, Sample)>>::new();
    for (i, &(offset, start, end, _)) in rows.iter().enumerate() {
        let Some(track) = tracks.get(&offset) else {
            continue;
        };
        let words = &reply.turns[i];
        if reply.live.contains(&i) {
            overrides.insert(
                i,
                track
                    .labels
                    .iter()
                    .take(8)
                    .enumerate()
                    .map(|(i, name)| ((i + 1) as u8, name.clone()))
                    .collect(),
            );
            continue;
        }
        let Some(vector) = reply.vectors[i].take().filter(|v| v.len() == 256) else {
            continue;
        };
        let Some(voice) = track.prior(start - offset, end - offset) else {
            continue;
        };
        let mut ids = words.iter().map(|&(_, v)| v).filter(|&v| v != 0);
        let first = ids.next().unwrap_or(0);
        let name = names.get(&offset).and_then(|m| m.get(&first));
        if ids.any(|v| v != first) || name.is_some_and(|s| crate::speakers::number(s).is_none()) {
            continue;
        }
        // A minority live voice inside an offline merge can still be a
        // reliable reference. An independent secondary cluster cannot.
        let consistent = first != 0 && primary[&offset][voice] == first;
        // Zero carries no competing label. Accept corroboration but never
        // count this turn as a reference or as part of a clustered exchange.
        let cluster = (first == 0 || consistent || name.is_some()).then_some(first);
        groups.entry(offset).or_default().push((
            i,
            Sample {
                start,
                end,
                voice,
                cluster,
                reference: consistent && words.iter().all(|&(_, v)| v == first),
                vector,
            },
        ));
    }
    for (offset, mut group) in groups {
        group.sort_by_key(|(_, s)| s.start);
        let (positions, samples): (Vec<_>, Vec<_>) = group.into_iter().unzip();
        let distinct = super::evidence::distinct_voices(&samples, primary[&offset]);
        let mut winners = BTreeMap::new();
        for (i, s) in samples.iter().enumerate() {
            if s.cluster.is_none() {
                continue;
            }
            let a = samples.partition_point(|p| p.start < s.start.saturating_sub(90_000));
            let b = samples.partition_point(|p| p.start <= s.start.saturating_add(90_000));
            let peers = &samples[a..b];
            if let Some(id) = s.consensus(peers) {
                winners.insert(i, id);
            } else if let Some((id, seed)) = exchange(peers, i - a)
                && (primary[&offset][id] == 0 || s.cluster == Some(primary[&offset][id]))
            {
                winners.entry(i).or_insert(id);
                winners.entry(a + seed).or_insert(id);
                for (j, other) in peers.iter().enumerate() {
                    if other.voice == s.voice
                        && super::evidence::supports_pair(peers, j, i - a, seed)
                    {
                        winners.entry(a + j).or_insert(id);
                    }
                }
            }
        }
        for (i, id) in winners {
            let mut cluster = primary[&offset][id];
            if cluster == 0 {
                cluster = samples[i].cluster.unwrap_or(0);
            }
            let owner = names[&offset]
                .get(&cluster)
                .and_then(|label| tracks[&offset].labels.iter().position(|v| v == label))
                .map(|n| n + 1);
            let evidence = distinct(id, cluster, samples[i].voice, owner);
            if evidence != super::evidence::VoiceMatch::Distinct {
                // Agreement on a different offline cluster can resolve an
                // abstention or a wrong cluster without reviving a drifted ID.
                if evidence == super::evidence::VoiceMatch::Owner
                    && samples[i].cluster != Some(cluster)
                    && names[&offset]
                        .get(&cluster)
                        .is_some_and(|label| crate::speakers::number(label).is_some())
                {
                    for (_, voice) in &mut reply.turns[positions[i]] {
                        *voice = cluster;
                    }
                }
                continue;
            }
            let position = positions[i];
            for (_, voice) in &mut reply.turns[position] {
                *voice = id as u8;
            }
            overrides.insert(
                position,
                Names::from([(id as u8, tracks[&offset].labels[id - 1].clone())]),
            );
        }
    }
    overrides
}

pub async fn align(
    files: &[(u64, PathBuf)],
    rows: &[(u64, u64, u64, &str)],
    languages: &[String],
    tracks: &BTreeMap<u64, VoiceTrack>,
    mut progress: impl FnMut(usize, usize),
) -> Result<Alignment> {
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
    let tracks: BTreeMap<_, _> = tracks
        .iter()
        .filter(|(_, track)| track.valid())
        .map(|(&k, v)| (k, v))
        .collect();
    let mut input_rows = Vec::new();
    let mut short = BTreeMap::new();
    for &(offset, start, end, text) in rows {
        let &(base, length) = segments.get(&offset).ok_or(failed)?;
        let a = start.checked_sub(offset).ok_or(failed)?;
        let b = end.saturating_sub(offset).min(length);
        if a >= b {
            return Err(failed.into());
        }
        if let Some(frames) = tracks.get(&offset).and_then(|t| t.short_frames(a, b)) {
            short.insert(input_rows.len(), frames);
        }
        input_rows.push((base + a, base + b, text));
    }
    let mut request = serde_json::to_vec(
        &serde_json::json!({"rows":input_rows,"languages":languages,"frames":!tracks.is_empty(),"short":short}),
    )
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
        if reply.turns.len() != rows.len() || reply.vectors.len() != rows.len() {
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
        let mut names = BTreeMap::new();
        let mut primary = BTreeMap::new();
        for (&offset, &(base, length)) in &segments {
            if let Some(track) = tracks.get(&offset) {
                let (labels, clusters) = track.correspondences(&reply.frames, base, length);
                names.insert(offset, labels);
                primary.insert(offset, clusters);
            }
        }
        let overrides = reconcile(&mut reply, rows, &tracks, &names, &primary);
        Ok(Alignment {
            overrides,
            turns: reply.turns,
            fallback: reply.fallback,
            names,
        })
    };
    timeout(Duration::from_secs(180 + total / 500), work)
        .await
        .map_err(|_| failed)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_speaker_install_supports_cohere_but_not_whisperx() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("env/Scripts")).unwrap();
        for file in [
            "env/Scripts/python.exe",
            "sortformer.onnx",
            "sortformer_stream.py",
        ] {
            std::fs::write(root.join(file), []).unwrap();
        }
        assert!(activity_installed(root));
        assert!(!aligner_installed(root));
        std::fs::write(root.join("wav2vec2_fairseq_base_ls960_asr_ls960.pth"), []).unwrap();
        assert!(!aligner_installed(root));
    }

    #[test]
    fn reconcile_preserves_offline_split_of_a_merged_live_voice() {
        let track = VoiceTrack {
            spans: vec![(0, 16000, 1)],
            labels: vec!["Speaker 1 (?)".into()],
        };
        let rows: Vec<_> = (0..8)
            .map(|i| (0, 2000 * i, 2000 * i + 1500, "test"))
            .collect();
        let mut reply = Reply {
            turns: (0..8)
                .map(|i| vec![(2000 * i, if i < 5 { 1 } else { 2 })])
                .collect(),
            vectors: (0..8)
                .map(|i| {
                    let mut v = vec![0.; 256];
                    v[usize::from(i >= 5)] = 1.;
                    Some(v)
                })
                .collect(),
            fallback: Default::default(),
            frames: vec![],
            live: Default::default(),
        };
        let names = BTreeMap::from([(0, Names::from([(1, "Speaker 1 (?)".into())]))]);
        let primary = BTreeMap::from([(0, [0, 1, 0, 0, 0, 0, 0, 0, 0])]);
        let overrides = reconcile(
            &mut reply,
            &rows,
            &BTreeMap::from([(0, &track)]),
            &names,
            &primary,
        );
        for (i, words) in reply.turns.iter().enumerate().skip(5) {
            assert!(!overrides.contains_key(&i));
            assert_eq!(words[0].1, 2);
        }
    }
    #[test]
    fn reconcile_drift_needs_affirmative_owner_evidence() {
        // A owns most of the offline cluster. B has two live IDs far apart.
        // Neither the missing voice of A nor B matching itself confirms A.
        for owner_present in [true, false] {
            let track = VoiceTrack {
                spans: vec![(0, 40000, 1), (40000, 46000, 2), (180000, 186000, 3)],
                labels: (1..=3).map(|id| format!("Speaker {id} (?)")).collect(),
            };
            let rows: Vec<_> = [0, 40000, 42000, 44000, 180000, 182000, 184000]
                .into_iter()
                .map(|t| (0, t, t + 1500, "test"))
                .collect();
            let mut reply = Reply {
                turns: rows.iter().map(|r| vec![(r.1, 1)]).collect(),
                vectors: rows
                    .iter()
                    .map(|r| {
                        let mut v = vec![0.; 256];
                        v[usize::from(r.1 != 0)] = 1.;
                        (owner_present || r.1 != 0).then_some(v)
                    })
                    .collect(),
                fallback: Default::default(),
                frames: vec![1; 2325],
                live: Default::default(),
            };
            reply.turns[2][0].1 = 0;
            let (names, primary) = track.correspondences(&reply.frames, 0, 186000);
            assert_eq!(names[&1], "Speaker 1 (?)");
            assert_eq!(primary[1], 1);
            let overrides = reconcile(
                &mut reply,
                &rows,
                &BTreeMap::from([(0, &track)]),
                &BTreeMap::from([(0, names)]),
                &BTreeMap::from([(0, primary)]),
            );
            assert!(!overrides.contains_key(&2));
            assert_eq!(reply.turns[2], [(42000, 0)]);
        }
    }

    #[test]
    fn reconcile_does_not_restore_distant_live_drift() {
        let track = VoiceTrack {
            spans: vec![(0, 18000, 1), (180000, 186000, 2)],
            labels: vec!["Speaker 1 (?)".into(), "Speaker 2 (?)".into()],
        };
        let rows: Vec<_> = (0..12)
            .map(|i| {
                let start = if i < 9 {
                    2000 * i
                } else {
                    180000 + (i - 9) * 2000
                };
                (0, start, start + 1500, "test")
            })
            .collect();
        let mut v = vec![0.; 256];
        v[0] = 1.;
        let mut reply = Reply {
            turns: rows.iter().map(|r| vec![(r.1, 1)]).collect(),
            vectors: vec![Some(v); 12],
            fallback: Default::default(),
            frames: vec![1; 2325],
            live: Default::default(),
        };
        reply.turns[2] = vec![(4100, 0), (4450, 0)];
        reply.turns[3][0].1 = 2;
        reply.turns[10][0].1 = 0;
        let (mut names, primary) = track.correspondences(&reply.frames, 0, 186000);
        names.insert(2, "Speaker 3 (?)".into());
        assert_eq!(names[&1], "Speaker 1 (?)");
        let overrides = reconcile(
            &mut reply,
            &rows,
            &BTreeMap::from([(0, &track)]),
            &BTreeMap::from([(0, names)]),
            &BTreeMap::from([(0, primary)]),
        );
        assert!(overrides.is_empty());
        assert!(reply.turns.iter().all(|words| words[0].1 == 1));
        assert_eq!(reply.turns[2], [(4100, 1), (4450, 1)]);
    }
    #[test]
    fn reconcile_uses_unlabeled_turns_only_as_targets() {
        let track = VoiceTrack {
            spans: vec![(0, 6000, 1)],
            labels: vec!["Speaker 2 (?)".into()],
        };
        let rows: Vec<_> = (0..3)
            .map(|i| (0, 2000 * i, 2000 * i + 1500, "test"))
            .collect();
        let mut v = vec![0.; 256];
        v[0] = 1.;
        let mut reply = Reply {
            turns: vec![vec![(0, 1)], vec![(2000, 0)], vec![(4000, 1)]],
            vectors: vec![Some(v); 3],
            fallback: Default::default(),
            frames: vec![1; 75],
            live: Default::default(),
        };
        let (names, primary) = track.correspondences(&reply.frames, 0, 6000);
        let overrides = reconcile(
            &mut reply,
            &rows,
            &BTreeMap::from([(0, &track)]),
            &BTreeMap::from([(0, names)]),
            &BTreeMap::from([(0, primary)]),
        );
        assert_eq!(overrides.len(), 1);
        assert_eq!(overrides[&1][&1], "Speaker 2 (?)");
    }

    #[test]
    fn reconcile_recovers_live_voices_in_one_offline_cluster() {
        for split in [6, 9] {
            let track = VoiceTrack {
                spans: vec![
                    (0, split * 2000, 1),
                    (split * 2000, 24000, 2),
                    (24000, 24600, 3),
                ],
                labels: vec![
                    "Speaker 1 (?)".into(),
                    "Speaker 2 (?)".into(),
                    "Speaker 3 (?)".into(),
                ],
            };
            let rows: Vec<_> = (0..12)
                .map(|i| (0, 2000 * i, 2000 * i + 1500, "test"))
                .collect();
            let mut reply = Reply {
                turns: (0..12).map(|i| vec![(2000 * i, 1)]).collect(),
                vectors: (0..12)
                    .map(|i| {
                        let mut v = vec![0.; 256];
                        v[usize::from(i >= split)] = 1.;
                        Some(v)
                    })
                    .collect(),
                fallback: Default::default(),
                frames: vec![1; 308],
                live: Default::default(),
            };
            let (names, primary) = track.correspondences(&reply.frames, 0, 24600);
            assert_eq!(primary[3], 1);
            let overrides = reconcile(
                &mut reply,
                &rows,
                &BTreeMap::from([(0, &track)]),
                &BTreeMap::from([(0, names)]),
                &BTreeMap::from([(0, primary)]),
            );
            for (i, words) in reply.turns.iter().enumerate() {
                assert_eq!(
                    overrides[&i][&words[0].1],
                    track.labels[usize::from(i as u64 >= split)]
                );
            }
        }
    }
    #[test]
    fn voice_evidence_clips_short_replies_and_protects_assigned_names() {
        let mut track = VoiceTrack {
            spans: vec![(0, 800, 1), (800, 1440, 2)],
            labels: vec!["Speaker 3 (?)".into(), "Speaker 4 (?)".into()],
        };
        assert_eq!(track.prior(0, 800), Some(1));
        assert_eq!(track.prior(0, 1440), None);
        assert_eq!(
            track.short_frames(480, 1120).unwrap(),
            [1, 1, 1, 1, 2, 2, 2, 2]
        );
        assert!(track.short_frames(490, 1120).is_none());
        track.labels[1] = "Ada".into();
        assert!(track.short_frames(480, 1120).is_none());
        assert!(track.prior(800, 1440).is_none());
        track.spans.push((1200, 1500, 9));
        assert!(!track.valid());
    }
    #[test]
    fn pending_turn_matches_swapped_speaker_ids_by_segment_overlap() {
        let track = VoiceTrack {
            spans: vec![(0, 800, 1), (800, 1600, 2)],
            labels: vec!["Ada".into(), "Speaker 5 (?)".into()],
        };
        let frames = [vec![1; 10], vec![2; 10], vec![1; 10]].concat();
        let (names, primary) = track.correspondences(&frames, 800, 1600);
        assert_eq!(primary[1], 0); // confirmed name, outside automatic comparisons
        assert_eq!(primary[2], 1); // the numbered owner maps back to this cluster
        assert_eq!(names[&2], "Ada");
        assert_eq!(names[&1], "Speaker 5 (?)");
        assert!(track.match_frames(&[1; 20], 0, 1600).is_empty());
        assert!(track.match_frames(&[0; 20], 0, 1600).is_empty());
        assert_eq!(track.last_number(), 5);
        let same = VoiceTrack {
            labels: vec!["Ada".into(), "Ada".into()],
            ..track
        };
        assert_eq!(same.match_frames(&[1; 20], 0, 1600)[&1], "Ada");
        let split = same.match_frames(&frames, 800, 1600);
        assert_eq!(split[&1], "Ada");
        assert_eq!(split[&2], "Ada");
        let numbered = VoiceTrack {
            labels: vec!["Speaker 1 (?)".into()],
            spans: vec![(0, 1600, 1)],
        };
        assert!(numbered.match_frames(&frames, 800, 1600).is_empty());
        let partial = VoiceTrack {
            labels: vec!["Ada".into()],
            spans: vec![(0, 600, 1)],
        };
        assert!(partial.match_frames(&[2; 250], 35, 19000).is_empty());
        assert_eq!(partial.match_frames(&[2; 250], 35, 850)[&2], "Ada");
    }
}
