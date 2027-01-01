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
    /// Starts of the clips being checked now.
    pub fn running(&self) -> impl Iterator<Item = u64> + '_ {
        self.jobs
            .values()
            .filter(|j| !j.handle.is_finished())
            .map(|j| j.span.start)
    }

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
        if self.running().count() >= 2 {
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
                && row.resegment.is_none()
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
            let result = live::try_replay(&settings, &audio.pcm, &mut sent).await;
            if sent > 0 {
                bill(sent)?
            }
            match result {
                Ok(text) => Ok(Some(text)),
                Err(e) if e.retryable() => Ok(None),
                Err(e) => Err(e.message),
            }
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
                    if checks.get(&id).is_some_and(|c| c.raw == job.raw) {
                        checks.remove(&id);
                    }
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

// This result is an explicit preview. The user decides whether it becomes
// a correction. Background repairs still use their audio verification path.
pub async fn review_reading(
    root: &Path,
    model: &str,
    settings: &Settings,
    row: &TranscriptTurn,
    reading: &str,
    bill: impl FnOnce(crate::pricing::Charge, bool) -> Result<()>,
) -> Result<String> {
    let extra = notes::Extra {
        turns: vec![json!({"turn_id":row.turn_id,"text":reading,"raw":row.raw_text})],
        meeting_context: settings.context.clone(),
        effort: notes::effort::automatic(model, "memory")
            .unwrap_or_default()
            .into(),
        ..Default::default()
    };
    let account = notes::Account {
        root,
        profile: &settings.account,
    };
    let Ok(reply) = notes::ask(
        &account,
        model,
        "proofread",
        "selected",
        "",
        "",
        "",
        &extra,
        |_| {},
    )
    .await
    else {
        return Ok(reading.to_owned());
    };
    bill(reply.charge, reply.plan)?;
    Ok(reply
        .text
        .ok()
        .and_then(|text| preview(row.turn_id, reading, &text))
        .unwrap_or_else(|| reading.to_owned()))
}

fn preview(id: u64, reading: &str, response: &str) -> Option<String> {
    let review: Review = serde_json::from_str(response).ok()?;
    let mut edits = review
        .edits
        .into_iter()
        .filter(|e| e.turn_id == id && e.check == "text" && digits(&e.heard) == digits(&e.likely))
        .filter_map(|e| Some((e.preview_span(reading)?, e.likely)))
        .collect::<Vec<_>>();
    edits.sort_by_key(|(span, _)| span.start);
    let mut end = reading.len();
    let mut value = reading.to_owned();
    for (span, words) in edits.into_iter().rev() {
        if span.end > end {
            return None;
        }
        end = span.start;
        value.replace_range(span, &words);
    }
    Some(value)
}
#[test]
fn selected_preview_keeps_numbers_boundaries_and_automatic_threshold() {
    let response = json!({"edits":[
        {"turn_id":7,"heard":"we no","likely":"we know","check":"text","confidence":0.86},
        {"turn_id":8,"heard":"us","likely":"them","check":"text","confidence":0.98},
        {"turn_id":7,"heard":"3","likely":"4","check":"text","confidence":0.99},
        {"turn_id":7,"heard":"pea","likely":"tea","check":"text","confidence":0.99},
        {"turn_id":7,"heard":"us","likely":"me","check":"text","confidence":0.79}
    ]});
    let input = "we no 3 people speak to us";
    assert_eq!(
        preview(7, input, &response.to_string()).unwrap(),
        "we know 3 people speak to us"
    );
    let edit: Edit = serde_json::from_value(response["edits"][0].clone()).unwrap();
    assert!(edit.span(input).is_none());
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
    fn preview_span(&self, text: &str) -> Option<std::ops::Range<usize>> {
        self.checked_span(text, 0.8)
    }

    fn span(&self, text: &str) -> Option<std::ops::Range<usize>> {
        self.checked_span(text, 0.95)
    }

    fn checked_span(&self, text: &str, threshold: f64) -> Option<std::ops::Range<usize>> {
        if !(0.0..=1.).contains(&self.confidence)
            || self.check == "text" && self.confidence < threshold
            || self.heard.trim().is_empty()
            || self.likely.trim().is_empty() && self.check != "boundary"
            || self.likely.contains(['\n', '\r'])
            || (self.heard == self.likely && self.check == "text")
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
    !t.astra_done
        && !t.private_audio
        && !t.masked_speech()
        && !live::muted_line(&t.line)
        && !t.text().is_empty()
        && !t.estimated
        && t.layer.as_ref().is_some_and(|r| {
            r.manual_edit.is_none()
                && r.resegment.is_none()
                && r.visible() == t.text()
                && r.correction
                    .as_ref()
                    .is_none_or(|e| matches!(e.source.as_str(), "memory" | "repair"))
        })
}

fn normalized(s: &str) -> Vec<String> {
    spoken_tokens(s)
        .into_iter()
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

    // A prior reading can restore a local omission even when the new audio
    // fixed a different value. Require independent, high-confidence support.
    fn restores_prior(&self, turn: &Turn, item: &serde_json::Value, checks: &AudioChecks) -> bool {
        // The live model's prior wording alone cannot overrule audio.
        let Some(raw) = item["raw"].as_str() else {
            return false;
        };
        let Some(start) = raw.find(&self.likely) else {
            return false;
        };
        turn.repaired
            && self.confidence >= 0.95
            && self.check != "boundary"
            && digits(&self.heard) == digits(&self.likely)
            && raw.matches(&self.likely).count() == 1
            && !checks.get(&self.turn_id).is_some_and(|check| {
                check.raw == raw && check.overlaps_quote(start, self.likely.len())
            })
            && self.verified(turn.text(), raw, None).as_deref() == Some(self.likely.as_str())
    }

    fn remaining_span(&self, original: &str, current: &str) -> Option<std::ops::Range<usize>> {
        let old = self.span(original)?;
        if original == current {
            return Some(old);
        }
        // Joins only remove a trailing fragment or rewrite the leading word.
        // Resolve unique quotes again, keeping independent changes on both sides.
        let span = self.span(current)?;
        if original.split_whitespace().next() != current.split_whitespace().next()
            && span.start < current.split_whitespace().next()?.len()
        {
            return None;
        }
        Some(span)
    }

    fn verified(&self, text: &str, audio: &str, following: Option<&Turn>) -> Option<String> {
        let (left, right) = text.split_once(&self.heard)?;
        let spoken = spoken_tokens(audio);
        let prefix = normalized(left);
        let mut suffix = normalized(right);
        if let Some(next) = following {
            suffix.extend(normalized(next.text()));
        }
        let proposed = normalized(&self.likely);
        if self.check == "boundary"
            && (following.is_none() || proposed.is_empty() || !right.is_empty())
        {
            return None;
        }
        let old = normalized(&self.heard);
        let middle = anchored(&spoken, &prefix, &suffix, old.len().max(proposed.len()) + 2)?;
        let actual = spoken[middle.clone()]
            .iter()
            .map(|w| Turn::edge_word(w))
            .collect::<Vec<_>>();
        if actual == proposed {
            return Some(self.likely.clone());
        }
        // If the proposed wording was wrong, a shorter reading can still
        // confirm a deletion. Matching context alone cannot justify new words.
        let replacement = spoken[middle].join(" ");
        let mut original = old.iter();
        if self.check != "audio"
            || actual.len() >= old.len()
            || old.len() - actual.len() > 2
            || spoken.len() < 3
            || digits(&self.heard) != digits(&replacement)
            || !actual
                .iter()
                .all(|w| original.any(|candidate| candidate == w))
        {
            return None;
        }
        Some(replacement)
    }
}

fn spoken_tokens(text: &str) -> Vec<&str> {
    text.split_whitespace()
        .filter(|s| s.chars().any(char::is_alphanumeric))
        .collect()
}

// The two nearest words on each side locate the patch. At a clip edge
// the edge itself is the anchor. Repeated matches are ambiguous.
fn anchored(
    spoken: &[&str],
    prefix: &[String],
    suffix: &[String],
    max: usize,
) -> Option<std::ops::Range<usize>> {
    let words = spoken
        .iter()
        .map(|w| Turn::edge_word(w))
        .collect::<Vec<_>>();
    let left = &prefix[prefix.len().saturating_sub(2)..];
    let right = &suffix[..suffix.len().min(2)];
    let mut found = None;
    for start in 0..words.len() {
        if (left.is_empty() && start != 0) || !words[..start].ends_with(left) {
            continue;
        }
        for end in start + 1..=(start + max).min(words.len()) {
            if (right.is_empty() && end != words.len()) || !words[end..].starts_with(right) {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some(start..end);
        }
    }
    found
}

// A clipped syllable may belong to the first word of the next turn. Keep
// that word on the right, and only accept the join heard on continuous audio.
fn joined_fragments(left: &str, right: &str, audio: &str) -> Option<(String, String)> {
    let (before, last) = left.rsplit_once(char::is_whitespace)?;
    let first = right.split_whitespace().next()?;
    let rest = right.strip_prefix(first)?;
    let spoken = spoken_tokens(audio);
    let at = anchored(&spoken, &normalized(before), &normalized(rest), 1)?.start;
    let (a, b, whole) = (
        Turn::edge_word(last),
        Turn::edge_word(first),
        Turn::edge_word(spoken[at]),
    );
    if !a.chars().all(char::is_alphabetic)
        || a.is_empty()
        || b.is_empty()
        || !(whole == format!("{a}{b}") || (whole == b && b.starts_with(&a)))
    {
        return None;
    }
    let token = if whole == b && first.chars().skip(1).any(char::is_uppercase) {
        first
    } else {
        spoken[at]
    };
    Some((before.trim_end().to_owned(), format!("{token}{rest}")))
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
            && b.muted_ranges.is_empty()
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
        (before, checks): (&Self, &AudioChecks),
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
                    if edit.restores_prior(t, item, checks) {
                        continue;
                    }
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
                if verify && range.end.saturating_sub(range.start) <= 30_000 {
                    let mut settings = s.clone();
                    context::for_clip(&mut settings.context, &range, &self.sheet.turns);
                    clips.push((*i, range, boundary, settings));
                }
            }
            let mut readings = BTreeMap::new();
            let mut requests = stream::iter(clips.into_iter().map(
                |(i, range, boundary, settings)| async move {
                    (i, boundary, read_proof(dir, range, settings).await)
                },
            ))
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
                if let Some((audio, true)) = readings.get(&i)
                    && let Some(next) = self.neighbor(i)
                    && let Some((left, right)) =
                        joined_fragments(self.sheet.turns[i].text(), next.text(), audio)
                    && acceptable(
                        &self.sheet.turns[i],
                        &left,
                        &self.languages,
                        &settings.keywords,
                    )
                    && (right == next.text()
                        || acceptable(next, &right, &self.languages, &settings.keywords))
                {
                    self.sheet.turns[i].apply_repair(left);
                    if right != self.sheet.turns[i + 1].text() {
                        self.sheet.turns[i + 1].apply_repair(right)
                    }
                }
                let t = &self.sheet.turns[i];
                let mut patches = Vec::new();
                for edit in review.edits.iter().filter(|e| item["turn_id"] == e.turn_id) {
                    let Some(span) =
                        edit.remaining_span(item["text"].as_str().unwrap_or_default(), t.text())
                    else {
                        continue;
                    };
                    let replacement = if edit.needs_audio() && !edit.restores_prior(t, item, checks)
                    {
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

    #[tokio::test]
    async fn running_checks_report_where_their_clips_start() {
        let mut lane = Background::default();
        for (id, done) in [(4, false), (2, true), (7, false)] {
            let handle = if done {
                tokio::spawn(async { Ok(None) })
            } else {
                tokio::spawn(std::future::pending())
            };
            while done && !handle.is_finished() {
                tokio::task::yield_now().await;
            }
            let span = TurnSpan {
                start: id * 1000,
                end: id * 1000 + 500,
                source: 1,
            };
            let raw = String::new();
            lane.jobs.insert(id, Job { raw, span, handle });
        }
        assert_eq!(lane.running().collect::<Vec<_>>(), [4000, 7000]);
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
            check.preserve_wording(
                &mut v,
                std::slice::from_ref(&edit),
                "We use Project X here at 15 volts",
            );
            assert_eq!(v, expected);
        }
        check.quotes.insert("projectx".into());
        let mut v = "We use project here at 50 volts".to_string();
        check.preserve_wording(&mut v, &[edit], "We use Project X here at 15 volts");
        assert_eq!(v, "We use project here at 50 volts");
    }

    #[test]
    fn proof_edits_localize_the_reading_and_restore_prior_omissions() {
        let mut e = Edit {
            turn_id: 1,
            heard: "very like fast".into(),
            likely: "very fast".into(),
            check: "audio".into(),
            confidence: 0.98,
        };
        assert_eq!(
            e.verified(
                "Our two words very like fast car today elsewhere",
                "Other two words very – fast car today beyond",
                None
            )
            .as_deref(),
            Some("very fast")
        );
        assert!(
            e.verified(
                "two words very like fast car today",
                "two words very fast car today two words very fast car today",
                None
            )
            .is_none()
        );
        e.heard = "It very".into();
        e.likely = "It was very".into();
        let mut t = row(1, "It very big in 1911");
        t.repaired = true;
        let item = json!({"raw":"It was very big in 1991"});
        let mut checks = AudioChecks::new();
        assert!(e.restores_prior(&t, &item, &checks));
        assert!(!e.restores_prior(
            &t,
            &json!({"prior":"It was very big in 1991","raw":"It was very small in 1991"}),
            &checks
        ));
        checks.insert(
            1,
            AudioCheck {
                raw: "It was very big in 1991".into(),
                quotes: ["1991".into()].into(),
                reference: false,
                cached: None,
            },
        );
        assert!(e.restores_prior(&t, &item, &checks));
        checks.get_mut(&1).unwrap().quotes.insert("was".into());
        assert!(!e.restores_prior(&t, &item, &checks));
        checks.clear();
        e.confidence = 0.7;
        assert!(!e.restores_prior(&t, &item, &checks));
    }

    #[test]
    fn proof_edits_preserve_unrelated_changes_on_both_sides_of_a_join() {
        let a = "They was talking about v.";
        let b = "ery big diamonds?";
        let (mut left, mut right) =
            joined_fragments(a, b, "They were talking about very big diamonds.").unwrap();
        let mut edit = Edit {
            turn_id: 1,
            heard: "was".into(),
            likely: "were".into(),
            confidence: 0.99,
            check: "text".into(),
        };
        let span = edit.remaining_span(a, &left).unwrap();
        left.replace_range(span, &edit.likely);
        edit.heard = "v.".into();
        assert!(edit.remaining_span(a, &left).is_none());
        edit.heard = "diamonds?".into();
        let span = edit.remaining_span(b, &right).unwrap();
        right.replace_range(span, "diamonds.");
        assert_eq!(
            format!("{left} {right}"),
            "They were talking about very big diamonds."
        );
    }

    #[test]
    fn proof_edits_join_both_halves_only_on_continuous_evidence() {
        for right in ["ery big indeed.", "Very big indeed."] {
            assert_eq!(
                joined_fragments("It was v.", right, "It was very big indeed."),
                Some(("It was".into(), "very big indeed.".into()))
            );
            assert!(joined_fragments("It was v.", right, "It was really big indeed.").is_none());
            assert!(joined_fragments("It was v.", right, "It was v. Very big indeed.").is_none());
        }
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
        for reading in [
            "Other very fast car today.",
            "Fast very car today.",
            "Very added like fast car today.",
        ] {
            assert!(
                e.verified("very like fast car today", reading, None)
                    .is_none()
            );
        }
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
    async fn provisional_audio_confirmation_skips_padded_replay() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("meeting.json"),
            json!({"id":"1","title":"","language":"en","duration":5000,"manual":""}).to_string(),
        )
        .unwrap();
        let mut writer =
            hound::WavWriter::create(dir.path().join("audio.wav"), crate::audio::SPEC).unwrap();
        for _ in 0..240_000 {
            writer.write_sample(777_i16).unwrap();
        }
        writer.finalize().unwrap();
        let mut archive = Archive {
            latest: "audio.wav".into(),
            model: "gpt-live-transcribe".into(),
            languages: vec!["en".into()],
            ..Default::default()
        };
        let t = row(1, "We agreed");
        let check = AudioCheck {
            raw: t.text().into(),
            quotes: ["agreed".into()].into(),
            reference: false,
            cached: Some((t.layer.as_ref().unwrap().span.unwrap(), "We agreed ".into())),
        };
        let mut checks: AudioChecks = [(1, check)].into();
        archive.sheet.turns.push(t);
        let settings:Settings=serde_json::from_value(json!({"model":"gpt-live-transcribe","account":"personal","languages":["en"],"context":"","keywords":[],"delay":"low"})).unwrap();
        let mut count = 0;
        archive
            .repair(
                dir.path(),
                settings,
                Some(&checks),
                None,
                |_, _| count += 1,
                |_| panic!("re-billed confirmed audio"),
            )
            .await
            .unwrap();
        assert_eq!(count, 1);
        assert!(!archive.sheet.turns[0].repaired);
        let turn = &archive.sheet.turns[0];
        assert!(checks[&1].cached_for(turn).is_some());
        merge_audio_checks(
            &mut checks,
            [(
                1,
                AudioCheck {
                    raw: turn.text().into(),
                    quotes: ["We agreed".into()].into(),
                    reference: true,
                    cached: None,
                },
            )],
        );
        assert!(turn.reference_context(&row(0, "Here is our guest.")));
        assert!(checks[&1].cached.is_some());
        assert!(checks[&1].cached_for(turn).is_none());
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
        for (raw, result) in [("We agreed", Ok(None)), ("Stale", Err("failed".into()))] {
            let mut bg = Background::default();
            let failed = result.is_err();
            bg.jobs.insert(
                1,
                Job {
                    raw: raw.into(),
                    span: r.span.unwrap(),
                    handle: tokio::spawn(async move { result }),
                },
            );
            assert_eq!(bg.finish(&mut checks).await.is_err(), failed);
            assert!(checks[&1].cached.is_none());
        }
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
            .proofread(
                (&before, &checks),
                &dir,
                &root,
                &settings,
                "gpt-6.1-terra",
                |u| {
                    if let ProofUsage::Audio(ms) = u {
                        billed += ms
                    }
                    Ok(())
                },
            )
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
