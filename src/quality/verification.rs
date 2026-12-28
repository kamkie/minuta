//! Background audio readings stay provisional until the saved turn matches.
use super::*;
use crate::notes;
use serde_json::json;
use std::collections::BTreeMap;
use store::{TranscriptTurn, TurnSpan};
use tokio::task::JoinHandle;

struct Job {
    raw: String,
    span: TurnSpan,
    handle: JoinHandle<Result<Option<String>>>,
}

#[derive(Default)]
pub struct Background {
    jobs: BTreeMap<u64, Job>,
}

impl Background {
    // WAV headers are checkpointed every five seconds. Leave a second of
    // margin and verify that the complete interval is readable in the worker.
    pub fn candidate<'a>(
        &self,
        checks: &AudioChecks,
        rows: &'a [TranscriptTurn],
        lines: &[String],
        now: u64,
        offset: u64,
    ) -> Option<&'a TranscriptTurn> {
        if self
            .jobs
            .values()
            .filter(|j| !j.handle.is_finished())
            .count()
            >= 2
        {
            return None;
        }
        rows.iter().zip(lines).find_map(|(row, line)| {
            let span = row.span?;
            let check = checks.get(&row.turn_id)?;
            let length = span.end.checked_sub(span.start)?;
            (span.start >= offset
                && (150..=30_000).contains(&length)
                && span.end.saturating_add(6000) <= now
                && !(check.reference && length <= 2500)
                && !self.jobs.contains_key(&row.turn_id)
                && row.raw_text == check.raw
                && row.manual_edit.is_none()
                && row.correction.as_ref().is_none_or(|e| e.source == "memory")
                && !live::muted_line(line)
                && TranscriptTurn::words(line) == row.visible())
            .then_some(row)
        })
    }

    pub fn start(
        &mut self,
        runtime: &tokio::runtime::Handle,
        row: &TranscriptTurn,
        path: std::path::PathBuf,
        offset: u64,
        mut settings: Settings,
        bill: impl FnOnce(u64) -> Result<()> + Send + 'static,
    ) {
        let Some(span) = row.span else { return };
        let std::collections::btree_map::Entry::Vacant(slot) = self.jobs.entry(row.turn_id) else {
            return;
        };
        settings.model = "gpt-transcribe".into();
        settings.polish_context = true;
        settings.context.push_str("\nTranscribe the audible speech verbatim with standard spelling and sentence punctuation.");
        let handle = runtime.spawn(async move {
            let Some(file) = path.file_name().and_then(|n| n.to_str()) else {
                return Ok(None);
            };
            let clip = Turn {
                start: span.start,
                end: span.end,
                source: span.source,
                offset,
                file: file.into(),
                ..Default::default()
            };
            let Some(dir) = path.parent() else {
                return Ok(None);
            };
            let Ok(audio) = clip.read_clip(dir, true) else {
                return Ok(None);
            };
            if audio.pcm.len() as u64 != (span.end - span.start) * 24 {
                return Ok(None);
            }
            let mut sent = 0;
            let result = live::replay(&settings, &audio.pcm, &mut sent).await;
            if sent > 0 {
                bill(sent)?
            }
            result.map(Some)
        });
        slot.insert(Job {
            raw: row.raw_text.clone(),
            span,
            handle,
        });
    }

    pub async fn finish(self, checks: &mut AudioChecks) -> Result<()> {
        let mut failure = None;
        for (id, job) in self.jobs {
            match job.handle.await.map_err(|e| e.to_string()).and_then(|r| r) {
                Ok(Some(text)) => {
                    if let Some(check) = checks.get_mut(&id).filter(|c| c.raw == job.raw) {
                        check.cached = Some((job.span, text));
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    checks.remove(&id);
                    failure.get_or_insert(error);
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

impl AudioCheck {
    // Audio can return a slightly different spelling of the same term. Require
    // both adjacent anchors and a unique, single-letter variation of the ASR.
    pub(super) fn aligned_spelling(
        &self,
        replacement: &str,
        edit: &store::Correction,
        start: usize,
    ) -> Option<std::ops::Range<usize>> {
        if !edit.vocabulary
            || edit.confidence < 0.95
            || !edit.heard.chars().all(char::is_alphabetic)
            || edit.heard.chars().count() < 5
            || replacement.contains(&edit.likely)
        {
            return None;
        }
        let left = self.raw[..start].split_whitespace().next_back()?;
        let right = self.raw[start + edit.heard.len()..]
            .split_whitespace()
            .next()?;
        let key = Turn::edge_word;
        let old = key(&edit.heard);
        let words = replacement.split_whitespace().collect::<Vec<_>>();
        let mut matches = words.windows(3).filter_map(|w| {
            if key(w[0]) != key(left) || key(w[2]) != key(right) {
                return None;
            }
            let current = Turn::edge_spelling(w[1]);
            let new = current.to_lowercase();
            if !new.chars().all(char::is_alphabetic) || !one_edit(&old, &new) {
                return None;
            }
            let pos = current.as_ptr() as usize - replacement.as_ptr() as usize;
            Some(pos..pos + current.len())
        });
        let span = matches.next()?;
        matches.next().is_none().then_some(span)
    }
}

fn one_edit(a: &str, b: &str) -> bool {
    let (a, b) = if a.chars().count() < b.chars().count() {
        (b, a)
    } else {
        (a, b)
    };
    let n = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    a.chars().skip(n + 1).eq(b
        .chars()
        .skip(n + usize::from(a.chars().count() == b.chars().count())))
}

pub enum ProofUsage {
    Audio(u64),
    Model(crate::pricing::Charge, bool),
}

#[derive(Deserialize)]
struct Review {
    edits: Vec<Edit>,
}
#[derive(Deserialize)]
struct Edit {
    turn_id: u64,
    heard: String,
    likely: String,
    confidence: f64,
    check: String,
}

impl Edit {
    fn span(&self, text: &str) -> Option<std::ops::Range<usize>> {
        if !(0.0..=1.).contains(&self.confidence)
            || self.check == "text" && self.confidence < 0.95
            || self.heard.trim().is_empty()
            || self.likely.trim().is_empty()
            || self.likely.contains(['\n', '\r'])
            || (self.heard == self.likely && self.check != "audio")
            || self.likely.split_whitespace().count() > 12
            || !matches!(self.check.as_str(), "text" | "audio" | "boundary")
            || text.matches(&self.heard).count() != 1
        {
            return None;
        }
        let (left, right) = text.split_once(&self.heard)?;
        if left.ends_with(char::is_alphanumeric) && self.heard.starts_with(char::is_alphanumeric)
            || right.starts_with(char::is_alphanumeric)
                && self.heard.ends_with(char::is_alphanumeric)
        {
            return None;
        }
        Some(left.len()..left.len() + self.heard.len())
    }
}

fn eligible(t: &Turn) -> bool {
    !live::muted_line(&t.line)
        && !t.text().is_empty()
        && !t.estimated
        && t.layer.as_ref().is_some_and(|r| {
            r.manual_edit.is_none()
                && r.visible() == t.text()
                && r.correction
                    .as_ref()
                    .is_none_or(|e| matches!(e.source.as_str(), "memory" | "repair"))
        })
}

fn normalized(s: &str) -> Vec<String> {
    s.split_whitespace()
        .map(Turn::edge_word)
        .filter(|s| !s.is_empty())
        .collect()
}

fn digits(s: &str) -> String {
    s.chars().filter(|c| c.is_numeric()).collect()
}

impl Edit {
    fn needs_audio(&self) -> bool {
        self.check != "text"
            || digits(&self.heard) != digits(&self.likely)
            || normalized(&self.heard).len() != normalized(&self.likely).len()
    }

    // The language model can locate a problem while guessing the wrong
    // replacement. Use the actual audio between unchanged surrounding words.
    fn verified(&self, text: &str, audio: &str, following: Option<&Turn>) -> Option<String> {
        let (left, right) = text.split_once(&self.heard)?;
        let mut spoken = audio.split_whitespace().collect::<Vec<_>>();
        let mut words = normalized(audio);
        if spoken.len() != words.len() {
            return None;
        }
        if let Some(next) = following {
            let tail = normalized(next.text());
            if tail.is_empty() || !words.ends_with(&tail) {
                return None;
            }
            words.truncate(words.len() - tail.len());
            spoken.truncate(words.len());
        }
        let prefix = normalized(left);
        let suffix = normalized(right);
        if self.check == "boundary" {
            let proposed = normalized(&self.likely);
            if following.is_none() || proposed.is_empty() || !suffix.is_empty() {
                return None;
            }
            let mut end = prefix[prefix.len().saturating_sub(2)..].to_vec();
            end.extend(proposed);
            return words.ends_with(&end).then(|| self.likely.clone());
        }
        if !words.starts_with(&prefix)
            || !words.ends_with(&suffix)
            || words.len() <= prefix.len() + suffix.len()
        {
            return None;
        }
        let middle = prefix.len()..words.len() - suffix.len();
        let actual = &words[middle.clone()];
        if actual == normalized(&self.likely) {
            return Some(self.likely.clone());
        }
        let old = normalized(&self.heard);
        if self.check != "audio"
            || actual == old
            || actual.len().abs_diff(old.len()) > 2
            || words.len() < 3
            || digits(text) != digits(audio)
            || !old.iter().any(|w| actual.contains(w))
        {
            return None;
        }
        Some(spoken[middle].join(" "))
    }
}

async fn read_proof(dir: &Path, turn: Turn, settings: Settings) -> (Result<String>, u64) {
    let mut sent = 0;
    let result = match turn.read_clip(dir, true) {
        Ok(clip) => live::replay(&settings, &clip.pcm, &mut sent).await,
        Err(e) => Err(e),
    };
    (result, sent)
}

impl Archive {
    fn proof_rows(&self, before: &Self) -> Vec<(usize, serde_json::Value)> {
        self.sheet
            .turns
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                if t.file != self.latest || !eligible(t) {
                    return None;
                }
                let row = t.layer.as_ref()?;
                let mut item = json!({"turn_id":row.turn_id,"speaker":t.speaker(),"text":t.text()});
                if row.raw_text != t.text() {
                    item["raw"] = json!(row.raw_text)
                }
                if let Some(old) = before
                    .sheet
                    .turns
                    .get(i)
                    .filter(|old| eligible(old) && old.text() != t.text())
                {
                    item["prior"] = json!(old.text());
                }
                Some((i, item))
            })
            .collect()
    }

    fn neighbor(&self, i: usize) -> Option<&Turn> {
        let a = self.sheet.turns.get(i)?;
        let b = self.sheet.turns.get(i + 1)?;
        (eligible(a)
            && eligible(b)
            && a.end == b.start
            && a.file == b.file
            && a.offset == b.offset
            && a.source == b.source
            && a.speaker() == b.speaker()
            && b.end.saturating_sub(a.start) <= 30_000)
            .then_some(b)
    }

    pub async fn proofread(
        &mut self,
        before: &Self,
        dir: &Path,
        root: &Path,
        settings: &Settings,
        model: &str,
        mut bill: impl FnMut(ProofUsage) -> Result<()>,
    ) -> Result<()> {
        if !self.model.starts_with("gpt-") || !live::speech_model(&self.model) {
            return Ok(());
        }
        let rows = self.proof_rows(before);
        let account = notes::Account {
            root,
            profile: &settings.account,
        };
        let mut start = 0;
        while start < rows.len() {
            let mut end = start;
            let mut size = 0;
            while end < rows.len() && size < 24_000 && end - start < 128 {
                size += rows[end].1.to_string().len();
                end += 1;
            }
            let extra = notes::Extra {
                turns: rows[start.saturating_sub(2)..(end + 2).min(rows.len())]
                    .iter()
                    .map(|(_, v)| v.clone())
                    .collect(),
                meeting_context: settings.context.clone(),
                effort: notes::effort::automatic(model, "memory")
                    .unwrap_or_default()
                    .into(),
                ..Default::default()
            };
            let reply = notes::ask(&account, model, "proofread", "", "", "", "", &extra, |_| {})
                .await
                .map_err(notes::Failure::message)?;
            bill(ProofUsage::Model(reply.charge, reply.plan))?;
            let text = reply.text?;
            #[cfg(test)]
            println!("proofread {text}");
            let review: Review = serde_json::from_str(&text).map_err(|_| {
                crate::i18n::tr(
                    "Invalid transcript review.",
                    "Nieprawidłowa korekta transkrypcji.",
                )
            })?;
            use futures_util::{StreamExt, stream};
            let mut s = settings.clone();
            s.model = "gpt-transcribe".into();
            s.languages = self.languages.clone();
            s.context.push_str(
                "\nTranscribe this continuous speech verbatim, keeping the sentence boundaries.",
            );
            let mut clips = Vec::new();
            for (i, item) in &rows[start..end] {
                let t = &self.sheet.turns[*i];
                let mut range = t.clone();
                let mut verify = false;
                let mut boundary = false;
                for edit in review
                    .edits
                    .iter()
                    .filter(|e| item["turn_id"] == e.turn_id && e.needs_audio())
                {
                    let Some(span) = edit.span(t.text()) else {
                        continue;
                    };
                    if edit.check == "boundary" {
                        let Some(next) = self.neighbor(*i).filter(|_| span.end == t.text().len())
                        else {
                            continue;
                        };
                        range.end = next.end;
                        boundary = true;
                    }
                    verify = true;
                }
                // A fresh reading of this same clip is already the current
                // text. Only a wider boundary check brings new audio evidence.
                if verify
                    && (boundary || !t.repaired)
                    && range.end.saturating_sub(range.start) <= 30_000
                {
                    clips.push((*i, range, boundary));
                }
            }
            let mut readings = BTreeMap::new();
            let mut requests = stream::iter(clips.into_iter().map(|(i, range, boundary)| {
                let settings = s.clone();
                async move { (i, boundary, read_proof(dir, range, settings).await) }
            }))
            .buffer_unordered(2);
            let mut error = None;
            while let Some((i, boundary, (result, sent))) = requests.next().await {
                if sent > 0 {
                    bill(ProofUsage::Audio(sent))?;
                }
                match result {
                    Ok(audio) => {
                        readings.insert(i, (audio, boundary));
                    }
                    Err(e) => {
                        error.get_or_insert(e);
                    }
                }
            }
            for (i, item) in &rows[start..end] {
                let i = *i;
                let t = &self.sheet.turns[i];
                let mut patches = Vec::new();
                for edit in review.edits.iter().filter(|e| item["turn_id"] == e.turn_id) {
                    let Some(span) = edit.span(t.text()) else {
                        continue;
                    };
                    let replacement = if edit.needs_audio() {
                        let Some((reading, boundary)) = readings.get(&i) else {
                            continue;
                        };
                        if edit.check == "boundary" && (!boundary || span.end != t.text().len()) {
                            continue;
                        }
                        #[cfg(test)]
                        println!("check {} {reading}", edit.turn_id);
                        let Some(verified) = edit.verified(
                            t.text(),
                            reading,
                            self.neighbor(i).filter(|_| *boundary),
                        ) else {
                            continue;
                        };
                        verified
                    } else {
                        edit.likely.clone()
                    };
                    patches.push((span, edit, replacement));
                }
                if patches.is_empty() {
                    continue;
                }
                patches.sort_by_key(|(span, _, _)| span.start);
                let mut updated = t.text().to_owned();
                let mut limit = updated.len();
                let mut confidence = 1.0_f64;
                for (span, edit, replacement) in patches.into_iter().rev() {
                    if span.end > limit {
                        continue;
                    }
                    limit = span.start;
                    updated.replace_range(span, &replacement);
                    confidence = confidence.min(edit.confidence);
                }
                let updated = clean(&updated)?;
                if acceptable(t, &updated, &self.languages, &settings.keywords) {
                    let heard = t.text().to_owned();
                    let turn = &mut self.sheet.turns[i];
                    turn.apply_repair(updated);
                    if let Some(edit) = turn.layer.as_mut().and_then(|r| r.correction.as_mut()) {
                        edit.source = "proofread".into();
                        edit.reason = "proofread".into();
                        edit.confidence = confidence;
                        edit.heard = heard;
                    }
                }
            }
            if let Some(error) = error {
                return Err(error);
            }
            start = end;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(id: u64, text: &str) -> Turn {
        let start = 1000 * id;
        let mut r = TranscriptTurn::new(id, text);
        r.span = Some(TurnSpan {
            start,
            end: start + 1000,
            source: 1,
        });
        Turn {
            start,
            end: start + 1000,
            source: 1,
            file: "audio.wav".into(),
            line: format!("[00:01] Ada · {text}"),
            layer: Some(r),
            ..Default::default()
        }
    }

    #[test]
    fn verification_reads_only_the_requested_channel_of_an_open_wav() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer =
            hound::WavWriter::create(dir.path().join("audio.wav"), crate::audio::SPEC).unwrap();
        for i in 0..72_000 {
            writer.write_sample(777_i16).unwrap();
            writer
                .write_sample(if (24_000..48_000).contains(&i) {
                    321_i16
                } else {
                    123_i16
                })
                .unwrap();
        }
        writer.flush().unwrap();
        let clip = row(1, "Check").read_clip(dir.path(), true).unwrap();
        assert_eq!(clip.pcm, vec![321; 24_000]);
        writer.finalize().unwrap();
    }

    #[test]
    fn merges_spelling_at_matching_anchors_without_overwriting_checked_value() {
        let mut check = AudioCheck {
            raw: "We use projectx here at 15 volts".into(),
            quotes: ["15 volts".into()].into(),
            reference: false,
            cached: None,
        };
        let edit = store::Correction {
            heard: "projectx".into(),
            likely: "Project X".into(),
            source: "memory".into(),
            vocabulary: true,
            confidence: 0.99,
            reason: "spelling".into(),
        };
        for (reading, expected) in [
            (
                "We use project here at 50 volts",
                "We use Project X here at 50 volts",
            ),
            (
                "We use produce here at 50 volts",
                "We use produce here at 50 volts",
            ),
            (
                "We use project elsewhere at 50 volts",
                "We use project elsewhere at 50 volts",
            ),
        ] {
            let mut v = reading.to_string();
            check.preserve_wording(&mut v, std::slice::from_ref(&edit));
            assert_eq!(v, expected);
        }
        check.quotes.insert("projectx".into());
        let mut v = "We use project here at 50 volts".to_string();
        check.preserve_wording(&mut v, &[edit]);
        assert_eq!(v, "We use project here at 50 volts");
    }

    #[test]
    fn proof_edits_use_exact_quotes_and_audio_for_omissions_and_cuts() {
        let mut e = Edit {
            turn_id: 1,
            heard: "very like fast".into(),
            likely: "really fast".into(),
            check: "audio".into(),
            confidence: 0.75,
        };
        assert!(e.span("very like faster").is_none());
        assert!(e.span("very like fast, very like fast").is_none());
        assert_eq!(
            e.verified("very like fast car today", "Very fast car today.", None)
                .as_deref(),
            Some("Very fast")
        );
        assert!(
            e.verified("very like fast car today", "Very fast plane today.", None)
                .is_none()
        );
        e.check = "text".into();
        assert!(e.span("very like fast").is_none());
        e.heard = "15".into();
        e.likely = "50".into();
        e.confidence = 1.;
        assert!(e.needs_audio());
        e.check = "boundary".into();
        e.heard = "was v.".into();
        e.likely = "was".into();
        let next = row(2, "Very big.");
        assert_eq!(
            e.verified("It was v.", "It was very big.", Some(&next))
                .as_deref(),
            Some("was")
        );
        assert!(
            e.verified("It was v.", "It was very tall.", Some(&next))
                .is_none()
        );
        assert!(
            e.verified("It was v.", "It was v. Very big.", Some(&next))
                .is_none()
        );
    }

    #[test]
    fn proof_context_respects_segments_speakers_and_manual_and_muted_rows() {
        let mut archive = Archive {
            latest: "audio.wav".into(),
            ..Default::default()
        };
        archive.sheet.turns = vec![
            row(1, "It was v."),
            row(2, "Very big."),
            row(3, "After."),
            row(4, "Before."),
        ];
        assert!(archive.neighbor(0).is_some());
        archive.sheet.turns[1].line = "[00:02] Bob · Very big.".into();
        assert!(archive.neighbor(0).is_none());
        archive.sheet.turns[1].layer.as_mut().unwrap().manual_edit = Some("Very big.".into());
        archive.sheet.turns[2].line = "[00:03] Ja (muted) · After.".into();
        archive.sheet.turns[3].file = "audio-0002.wav".into();
        assert_eq!(archive.proof_rows(&archive).len(), 1);
        assert!(archive.neighbor(0).is_none());
    }

    #[tokio::test]
    async fn provisional_audio_only_matches_its_original_recording_turn() {
        let turn = row(1, "We agreed");
        let mut r = turn.layer.unwrap();
        let lines = [turn.line];
        let mut checks = super::super::audio_checks(
            &json!({"audio_checks":[{"turn_id":1,"quote":"agreed","issue":"unclear_wording"}]}),
            &[json!({"turn_id":1,"text":"We agreed"})],
        );
        let mut bg = Background::default();
        let ready = |r: &TranscriptTurn, now, offset| {
            bg.candidate(&checks, std::slice::from_ref(r), &lines, now, offset)
                .is_some()
        };
        assert!(!ready(&r, 7999, 0));
        assert!(!ready(&r, 8000, 2000));
        assert!(ready(&r, 8000, 0));
        r.manual_edit = Some("Confirmed".into());
        assert!(!ready(&r, 8000, 0));
        bg.jobs.insert(
            1,
            Job {
                raw: "Other speech".into(),
                span: r.span.unwrap(),
                handle: tokio::spawn(async { Ok(Some("Not ours".into())) }),
            },
        );
        bg.finish(&mut checks).await.unwrap();
        assert!(checks[&1].cached.is_none());
    }

    #[tokio::test]
    #[ignore = "Uses a local Polish monologue and the personal profile for proofreading and paid clip checks"]
    async fn polish_repair_replay() {
        let dir = std::path::PathBuf::from(std::env::var_os("MINUTA_REVIEW_DIR").unwrap());
        let root = std::path::PathBuf::from(std::env::var_os("MINUTA_PROFILE_ROOT").unwrap());
        let mut archive: Archive =
            serde_json::from_slice(&fs::read(dir.join("quality.json")).unwrap()).unwrap();
        let after = archive.sheet.clone();
        archive.sheet = archive.undo.take().unwrap();
        let before = archive.clone();
        let (text, rows) = archive.replay_document();
        let lines = text.lines().map(str::to_owned).collect::<Vec<_>>();
        let mut checks = AudioChecks::new();
        // The old log did not retain the trigger quotes. Replay the same
        // accepted targets from the pre-repair snapshot, without the answers.
        for (t, old) in after.turns.iter().zip(&archive.sheet.turns) {
            if t.line != old.line {
                let row = old.layer.as_ref().unwrap();
                checks.insert(
                    row.turn_id,
                    AudioCheck {
                        raw: row.raw_text.clone(),
                        quotes: Default::default(),
                        reference: false,
                        cached: None,
                    },
                );
            }
        }
        assert_eq!(checks.len(), 9);
        let settings:Settings=serde_json::from_value(json!({"model":"gpt-live-transcribe","account":"personal","languages":["pl","en"],"context":"","keywords":[],"delay":"low"})).unwrap();
        let mut jobs = Background::default();
        let sent = std::sync::Arc::new(std::sync::atomic::AtomicU64::default());
        let duration = store::read(&dir).unwrap().duration;
        for row in &rows {
            let now = row.span.unwrap().end + 6000;
            if now > duration {
                break;
            }
            while let Some(candidate) = jobs.candidate(&checks, &rows, &lines, now, 0) {
                let billed = sent.clone();
                jobs.start(
                    &tokio::runtime::Handle::current(),
                    candidate,
                    dir.join(&archive.latest),
                    0,
                    settings.clone(),
                    move |ms| {
                        billed.fetch_add(ms, std::sync::atomic::Ordering::Relaxed);
                        Ok(())
                    },
                );
            }
            while jobs
                .jobs
                .values()
                .filter(|j| !j.handle.is_finished())
                .count()
                >= 2
            {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
        jobs.finish(&mut checks).await.unwrap();
        let mut billed = sent.load(std::sync::atomic::Ordering::Relaxed);
        println!("background_ms {billed}");
        let stop = std::time::Instant::now();
        archive
            .repair(
                &dir,
                settings.clone(),
                Some(&checks),
                None,
                |_, _| {},
                |ms| {
                    billed += ms;
                    Ok(())
                },
            )
            .await
            .unwrap();
        archive
            .proofread(&before, &dir, &root, &settings, "gpt-6.1-terra", |u| {
                if let ProofUsage::Audio(ms) = u {
                    billed += ms
                }
                Ok(())
            })
            .await
            .unwrap();
        println!(
            "repair_elapsed {:?} total_audio_ms {billed}",
            stop.elapsed()
        );
        let (_, fixed) = archive.replay_document();
        for (r, old) in fixed.iter().zip(&rows) {
            if old.visible() != r.visible() || [2, 14, 29, 38, 50, 51, 57].contains(&r.turn_id) {
                println!("{} {}", r.turn_id, r.visible())
            }
            assert_eq!(old.raw_text, r.raw_text);
        }
        let line = |id: u64| {
            fixed
                .iter()
                .find(|r| r.turn_id == id)
                .unwrap()
                .visible()
                .to_lowercase()
        };
        assert!(line(2).contains("bardzo luksusowy"));
        assert!(line(14).contains("1911") && line(14).contains("na każdym modelu"));
        assert!(line(29).contains("brytyjskie przedsiębiorstwo"));
        assert!(!line(38).ends_with('?'));
        assert!(
            line(50).trim_end_matches(['.', ',']).ends_with("jest") && line(51).contains("wielka")
        );
        assert!(line(57).contains("cullinan") && line(57).contains("na zwykłym"));
        assert!(line(53).contains("621"));
    }
}
