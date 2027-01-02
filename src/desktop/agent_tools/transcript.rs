//! Reversible wording corrections proposed by the agent. The recognized text
//! stays in raw_text, so evidence quotes survive every correction.
use super::{Edit, Ledger, Mark, Meeting, Op, Reject, conversation, fingerprint};
use crate::store::{self, Attribution, Correction, Resegmentation, SpeakerPart, TranscriptTurn};
use serde::Deserialize;
use serde_json::{Value, json};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
use unicode_script::{Script, UnicodeScript};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum TranscriptOp {
    Correct {
        turn_id: u64,
        heard: String,
        likely: String,
        reason: String,
        confidence: f64,
        #[serde(default)]
        vocabulary: Option<bool>,
        #[serde(default)]
        spelling_only: bool,
    },
    Attribute {
        turn_id: u64,
        speaker: Option<String>,
        parts: Option<Vec<Part>>,
        reason: String,
    },
    Resegment {
        turn_ids: Vec<u64>,
        rows: Vec<OutputRow>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Part {
    speaker: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OutputRow {
    turn_id: u64,
    text: String,
}

pub(super) fn key(id: u64) -> String {
    format!("turn:{id}")
}

pub(super) fn hash(row: &TranscriptTurn, line: &str) -> u64 {
    // The label carries attribution and mute state. It shares the row's text.
    let label = line.split_once(" · ").map_or(line, |(label, _)| label);
    fingerprint(&(
        &row.raw_text,
        row.visible(),
        row.manual_edit.is_some(),
        &row.resegment,
        &row.dialogue,
        &row.audio_file,
        row.span,
        row.private_audio,
        row.mixed_voices,
        label,
    ))
}

/// The state an operation depends on. The speaker is separate, so that a first
/// attribution leaves operations on the unchanged caption valid. Attribution
/// and mute rules are checked against the current row in any case.
pub(super) fn mark(row: &TranscriptTurn, line: &str) -> Mark {
    let (stamp, speaker, _) = crate::desktop::actions::split_line(line);
    // A named turn keeps its name here even while several voices share it.
    let named = !speaker.is_empty() && !crate::live::unattributed(speaker);
    Mark {
        content: fingerprint(&(
            &row.raw_text,
            row.visible(),
            row.manual_edit.is_some(),
            &row.resegment,
            &row.dialogue,
            &row.audio_file,
            row.span,
            row.private_audio,
            row.speaker_locked,
            &row.attribution,
            stamp,
        )),
        speaker: named.then(|| fingerprint(&speaker)),
    }
}

/// Only the agent's own corrections can be revised by another one.
pub(in crate::desktop) fn revisable(row: &TranscriptTurn) -> bool {
    row.manual_edit.is_none()
        && row
            .correction
            .as_ref()
            .is_none_or(|c| c.source == "memory" && c.reason != "astra")
}

// Express every accepted edit as one replacement on the recognized text. Word
// boundaries keep the highlighted span readable.
fn compose(row: &TranscriptTurn, display: String, edit: &Correction) -> TranscriptTurn {
    let mut next = row.clone();
    next.remember_evidence();
    next.correction_terms = edit
        .vocabulary
        .then(|| edit.likely.clone())
        .into_iter()
        .collect();
    if display == row.raw_text {
        next.correction = None;
        next.memory_edits.clear();
        next.display_text = display;
        return next;
    }
    let old = row
        .raw_text
        .split_inclusive(char::is_whitespace)
        .collect::<Vec<_>>();
    let new = display
        .split_inclusive(char::is_whitespace)
        .collect::<Vec<_>>();
    let mut start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let limit = old.len().min(new.len()) - start;
    let mut tail = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(limit)
        .take_while(|(a, b)| a == b)
        .count();
    // An insertion or deletion borrows a neighbor, leaving both sides nonempty.
    while start + tail >= old.len().min(new.len()) && start + tail > 0 {
        if start > 0 {
            start -= 1;
        } else {
            tail -= 1;
        }
    }
    let span = |words: &[&str]| {
        words[start..words.len() - tail]
            .concat()
            .trim_end()
            .to_owned()
    };
    let earlier = row.correction.as_ref().map_or(1., |c| c.confidence);
    next.correction = Some(Correction {
        vocabulary: false,
        heard: span(&old),
        likely: span(&new),
        reason: edit.reason.clone(),
        confidence: edit.confidence.min(earlier),
        source: "memory".into(),
    });
    next.display_text = display;
    // Keep independently reversible spans for quotes covering only part of
    // this batch. A revision of a replacement may require the combined span.
    if next.memory_edits.is_empty() {
        next.memory_edits.extend(row.correction.iter().cloned());
    }
    next.memory_edits.push(edit.clone());
    next.memory_edits
        .sort_by_key(|part| row.raw_text.find(&part.heard));
    if crate::desktop::citations::corrected_quote(&next, &next.raw_text).is_none() {
        next.memory_edits.clear();
    }
    next
}

// Compare the full Unicode stream, including marks and symbols. Sentence
// punctuation can move to another word boundary, spacing can vary only at a
// cut. A separator next to a number belongs to that number even when the
// caption ends there. A dot that starts or joins a token, as in a file name
// or a domain, belongs to that token.
#[derive(Default)]
struct Wording {
    body: String,
    gaps: std::collections::BTreeMap<usize, String>,
    cuts: Vec<usize>,
}

/// The characters of a caption. Those marked true are its wording, the others
/// are spaces and sentence punctuation.
pub(super) fn scan(text: &str) -> Vec<(char, bool)> {
    let mut chars = text.nfd().peekable();
    let mut previous: Option<char> = None;
    let mut out = vec![];
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        let numeric = |c: Option<char>| c.is_some_and(char::is_numeric);
        let token = c == '.'
            && !previous.is_some_and(Wording::sentence_punctuation)
            && next.is_some_and(|c| !c.is_whitespace() && !Wording::sentence_punctuation(c));
        let gap = c.is_whitespace()
            || Wording::sentence_punctuation(c) && !token && !numeric(previous) && !numeric(next);
        out.push((c, !gap));
        previous = Some(c);
    }
    out
}

impl Wording {
    fn sentence_punctuation(c: char) -> bool {
        matches!(
            c,
            '.' | ',' | ':' | ';' | '?' | '!' | '…' | '。' | '，' | '！' | '？'
        )
    }

    fn from_rows<'a>(rows: impl Iterator<Item = &'a str>) -> Self {
        let mut out = Self::default();
        for text in rows.filter(|s| !s.is_empty()) {
            for (c, letter) in scan(text) {
                if letter {
                    out.body.extend(c.to_lowercase().nfd());
                } else {
                    out.gaps.entry(out.body.len()).or_default().push(c);
                }
            }
            out.cuts.push(out.body.len());
        }
        out
    }

    // At a moved cut the other version must still have a word boundary.
    // Numeric punctuation remains in body, so check both sides of it too.
    fn allows_cut(&self, at: usize) -> bool {
        if self.cuts.contains(&at)
            || self
                .gaps
                .get(&at)
                .is_some_and(|s| s.contains(char::is_whitespace))
        {
            return true;
        }
        let (left, right) = self.body.split_at(at);
        let mut before = left.chars().rev().filter(|&c| !is_combining_mark(c));
        let mut after = right.chars();
        let (Some(a), Some(b)) = (before.next(), after.next()) else {
            return true;
        };
        // A dot in the body belongs to the token around it.
        if is_combining_mark(b)
            || a == '.' && b.is_alphanumeric()
            || a.is_alphanumeric()
                && b == '.'
                && after.clone().next().is_some_and(char::is_alphanumeric)
            || a.is_numeric()
                && Self::sentence_punctuation(b)
                && after.next().is_some_and(char::is_numeric)
            || b.is_numeric()
                && Self::sentence_punctuation(a)
                && before.next().is_some_and(char::is_numeric)
        {
            return false;
        }
        if a.is_numeric() && b.is_numeric() {
            return false;
        }
        !a.is_alphanumeric() || !b.is_alphanumeric() || Self::spaceless(a) || Self::spaceless(b)
    }

    fn spaceless(c: char) -> bool {
        matches!(
            c.script(),
            Script::Han
                | Script::Hiragana
                | Script::Katakana
                | Script::Thai
                | Script::Lao
                | Script::Khmer
                | Script::Myanmar
        )
    }

    // Word boundaries away from the cuts. A space marks one whatever sentence
    // punctuation comes with it. Punctuation without a space joins its
    // neighbors, unless their script writes no spaces. Next to other scripts
    // that holds only for its own full-width punctuation.
    fn boundaries(&self) -> std::collections::BTreeMap<usize, &str> {
        self.gaps
            .iter()
            .filter_map(|(&at, gap)| {
                if gap.contains(char::is_whitespace) {
                    return Some((at, " "));
                }
                let (left, right) = self.body.split_at(at);
                let before = left.chars().rev().find(|&c| !is_combining_mark(c))?;
                let after = right.chars().next()?;
                let (before, after) = (Self::spaceless(before), Self::spaceless(after));
                let free = before && after || !gap.is_ascii() && (before || after);
                (!free).then_some((at, gap.as_str()))
            })
            .collect()
    }

    fn conserved(mut self, mut other: Self) -> bool {
        if self.body != other.body
            || !self.cuts.iter().all(|&at| other.allows_cut(at))
            || !other.cuts.iter().all(|&at| self.allows_cut(at))
        {
            return false;
        }
        for at in self.cuts.iter().chain(&other.cuts) {
            self.gaps.remove(at);
            other.gaps.remove(at);
        }
        self.boundaries() == other.boundaries()
    }
}

/// Locate the first word of a physical quote across a moved cut. Reuse
/// the same conservation check as resegment, including Unicode and numbers.
pub(in crate::desktop) fn moved_quote(
    group: &[&TranscriptTurn],
    source: &TranscriptTurn,
    quote: &str,
) -> Option<u64> {
    let text = &source.display_text;
    let start = text.find(quote)?;
    if start != text.rfind(quote)? {
        return None;
    }
    let before = Wording::from_rows(group.iter().map(|r| r.display_text.as_str()));
    let visible = group.iter().filter(|r| !r.visible().is_empty());
    let after = Wording::from_rows(visible.clone().map(|r| r.visible()));
    let prefix = group
        .iter()
        .take_while(|r| r.turn_id != source.turn_id)
        .map(|r| r.display_text.as_str())
        .chain([&text[..start]]);
    let offset = Wording::from_rows(prefix).body.len();
    let words = Wording::from_rows([quote].into_iter()).body;
    if words.is_empty() || !before.body.get(offset..)?.starts_with(&words) {
        return None;
    }
    let target = visible
        .zip(&after.cuts)
        .find(|(_, end)| offset < **end)?
        .0
        .turn_id;
    before.conserved(after).then_some(target)
}

/// A word, symbol or character of a script without spaces, with its place in
/// the text it was read from.
struct Token {
    row: usize,
    range: std::ops::Range<usize>,
    key: String,
}

fn tokens(row: usize, text: &str) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::new();
    let mut chars = text.char_indices().peekable();
    let mut previous = ' ';
    while let Some((at, c)) = chars.next() {
        let word = |c: char| c.is_alphanumeric() && !Wording::spaceless(c);
        let next = chars.peek().map(|(_, c)| *c);
        let decimal =
            decimal_mark(c) && previous.is_numeric() && next.is_some_and(char::is_numeric);
        let separator = c.is_whitespace() || Wording::sentence_punctuation(c);
        let end = at + c.len_utf8();
        let joins = decimal || is_combining_mark(c) || word(c);
        let open = out.last_mut().filter(|t| t.range.end == at && joins);
        if let Some(token) = open.filter(|_| !word(c) || word(previous) || decimal_mark(previous)) {
            token.range.end = end;
        } else if !separator {
            out.push(Token {
                row,
                range: at..end,
                key: String::new(),
            });
        }
        // A mark belongs to the letter under it.
        if !is_combining_mark(c) {
            previous = c;
        }
    }
    for token in &mut out {
        let text = text[token.range.clone()].nfd();
        token.key = text.flat_map(char::to_lowercase).nfd().collect();
    }
    out
}

fn decimal_mark(c: char) -> bool {
    matches!(c, '.' | ',' | ':')
}

/// The first and last caption that each token of a corrected join can come from.
/// Several ways to keep the most words in place can explain the same edit. Each
/// is judged by itself, and a token can come from anywhere that one allows.
fn origins(spoken: &[Token], display: &[Token]) -> Option<Vec<(usize, usize)>> {
    // A caption edited into a long text is not worth comparing in full.
    const LIMIT: usize = 4_000_000;
    let (n, m) = (display.len(), spoken.len());
    let width = m + 1;
    let size = (n + 1).checked_mul(width).filter(|n| *n <= LIMIT)?;
    let last = m.checked_sub(1)?;
    let same = |i: usize, j: usize| display[i].key == spoken[j].key;
    let (mut before, mut after) = (vec![0; size], vec![0; size]);
    for i in 0..n {
        for j in 0..m {
            before[(i + 1) * width + j + 1] = if same(i, j) {
                before[i * width + j] + 1
            } else {
                before[i * width + j + 1].max(before[(i + 1) * width + j])
            };
        }
    }
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            after[i * width + j] = if same(i, j) {
                after[(i + 1) * width + j + 1] + 1
            } else {
                after[(i + 1) * width + j].max(after[i * width + j + 1])
            };
        }
    }
    let mut out = vec![(last, 0); n];
    let mut widen = |i: usize, first: usize, last: usize| {
        out[i] = (out[i].0.min(first), out[i].1.max(last));
    };
    // Kept words by how many are kept before them, counted from one between
    // the two ends of the text. Any two in order from neighboring groups
    // follow each other in some best alignment.
    let most = after[0];
    let mut kept = vec![Vec::new(); most + 2];
    kept[0].push((0, 0));
    kept[most + 1].push((n + 1, m + 1));
    for i in 0..n {
        for j in 0..m {
            let rank = before[i * width + j];
            if same(i, j) && rank + 1 + after[(i + 1) * width + j + 1] == most {
                kept[rank + 1].push((i + 1, j + 1));
                widen(i, j, j);
            }
        }
    }
    let mut work = 0;
    for pair in kept.windows(2) {
        for &(from, start) in &pair[0] {
            for &(to, end) in &pair[1] {
                work += 1;
                if to > from && end > start {
                    let (added, removed) = (to - 1 - from, end - 1 - start);
                    // Words that replace at least as many others take their
                    // place. Added ones can belong to either side.
                    let (first, until) = if removed >= added {
                        (start, end.saturating_sub(2))
                    } else {
                        (start.saturating_sub(1), last.min(end - 1))
                    };
                    (from..to - 1).for_each(|i| widen(i, first, until));
                    work += added;
                }
                if work > LIMIT {
                    return None;
                }
            }
        }
    }
    let row = |j: usize| spoken[j].row;
    Some(out.iter().map(|&(a, b)| (row(a), row(b))).collect())
}

/// The physical captions, first to last, that the words quoted from one caption
/// of a join can come from. Joined captions show the same words in the same
/// order, apart from later corrections.
pub(in crate::desktop) fn quoted_from(
    physical: &[&str],
    shown: &[&str],
    at: usize,
    quote: &str,
) -> (usize, usize) {
    let (spoken, display) = (read(physical), read(shown));
    let keys = |tokens: &[Token]| tokens.iter().map(|t| t.key.clone()).collect::<Vec<_>>();
    let places = if keys(&spoken) == keys(&display) {
        Some(spoken.iter().map(|t| (t.row, t.row)).collect())
    } else {
        origins(&spoken, &display)
    };
    let text = shown.get(at).copied().unwrap_or_default();
    locate(&display, places, text, at, quote).unwrap_or((0, physical.len().saturating_sub(1)))
}

/// The same for words quoted from an earlier reading of one caption. It showed
/// a part of the join without a gap, which tells repeated words apart.
pub(in crate::desktop) fn read_from(
    physical: &[&str],
    reading: &str,
    quote: &str,
) -> (usize, usize) {
    let (spoken, display) = (read(physical), read(&[reading]));
    let same = |run: &&[Token]| run.iter().zip(&display).all(|(a, b)| a.key == b.key);
    let places = spoken
        .windows(display.len().max(1))
        .filter(same)
        .map(|run| run.iter().map(|t| (t.row, t.row)).collect::<Vec<_>>())
        .reduce(|a, b| {
            let both = a.iter().zip(&b);
            both.map(|(a, b)| (a.0.min(b.0), a.1.max(b.1))).collect()
        })
        .or_else(|| origins(&spoken, &display));
    locate(&display, places, reading, 0, quote).unwrap_or((0, physical.len().saturating_sub(1)))
}

fn read(texts: &[&str]) -> Vec<Token> {
    let rows = texts.iter().enumerate();
    rows.flat_map(|(row, text)| tokens(row, text)).collect()
}

/// Where the quoted words of this caption come from, given that of each token.
fn locate(
    display: &[Token],
    places: Option<Vec<(usize, usize)>>,
    text: &str,
    at: usize,
    quote: &str,
) -> Option<(usize, usize)> {
    let places = places.filter(|_| !quote.is_empty())?;
    // Each place that shows the quote, and whether it ends at word edges. A
    // short answer can also be the beginning of a longer word.
    let found = text
        .char_indices()
        .filter(|(start, _)| text[*start..].starts_with(quote))
        .map(|(start, _)| {
            let end = start + quote.len();
            let hit = (0..display.len())
                .filter(|&i| {
                    let t = &display[i];
                    t.row == at && t.range.start < end && t.range.end > start
                })
                .collect::<Vec<_>>();
            let whole = hit.iter().all(|&i| {
                let range = &display[i].range;
                range.start >= start && range.end <= end
            });
            (hit, whole)
        })
        .filter(|(hit, _)| !hit.is_empty())
        .collect::<Vec<_>>();
    let partial = !found.iter().any(|(_, whole)| *whole);
    let hits = found
        .iter()
        .filter(|(_, whole)| partial || *whole)
        .flat_map(|(hit, _)| hit.iter().copied());
    hits.map(|i| places[i])
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

fn staged_speaker<'a>(row: &'a TranscriptTurn, old: &TranscriptTurn, line: &'a str) -> &'a str {
    if row.attributes(old)
        && let Some(edit) = &row.attribution
    {
        return &edit.speaker;
    }
    crate::desktop::actions::split_line(line).1
}

fn remote_label(m: &Meeting, name: &str) -> Result<String, Reject> {
    if name.chars().any(char::is_control) {
        return Err(Reject::invalid("invalid_speaker", ""));
    }
    let name = name.trim();
    // Voice numbers are meeting IDs. Accept the short menu spelling and
    // reuse the label already in the transcript, including its locale.
    let number = crate::speakers::number;
    if let Some(id) = number(name).or_else(|| number(&format!("{name} (?)"))) {
        let mut labels = m
            .transcript
            .lines()
            .map(|line| crate::desktop::actions::split_line(line).1)
            .chain(
                m.rows
                    .iter()
                    .flat_map(|r| r.dialogue.iter().map(|p| p.speaker.as_str())),
            );
        if let Some(label) = labels.find(|label| number(label) == Some(id)) {
            return Ok(label.to_owned());
        }
        if m.voice_choices
            .as_array()
            .is_some_and(|choices| choices.iter().any(|v| v[0].as_u64() == Some(id)))
        {
            return Ok(format!("{} {id} (?)", crate::i18n::tr("Speaker", "Mówca")));
        }
        return Err(Reject::invalid(
            "unknown_voice",
            "Use a voice from this meeting.",
        ));
    }
    if crate::live::unattributed(name) || store::validate_speaker(name).is_err() {
        return Err(Reject::invalid(
            "invalid_speaker",
            "Use a numbered voice or a remote name.",
        ));
    }
    Ok(name.to_owned())
}

fn split_parts(
    m: &Meeting,
    row: &TranscriptTurn,
    span: store::TurnSpan,
    parts: Vec<Part>,
) -> Result<Vec<SpeakerPart>, Reject> {
    if !(2..=4).contains(&parts.len())
        || parts
            .iter()
            .any(|p| p.text.trim().is_empty() || p.text.chars().any(char::is_control))
    {
        return Err(Reject::invalid(
            "invalid_parts",
            "Supply 2-4 nonempty parts.",
        ));
    }
    let text = row.visible();
    let changed = || {
        Reject::invalid(
            "wording_changed",
            "Copy the exact words in order. Use correct first for wording changes.",
        )
    };
    if !Wording::from_rows(std::iter::once(text))
        .conserved(Wording::from_rows(parts.iter().map(|p| p.text.trim())))
    {
        return Err(changed());
    }
    // Preserve the literal caption, including separators at cuts and scripts
    // without spaces. The reader expands parts only if they concatenate exactly.
    let mut rest = text;
    let mut dialogue = Vec::new();
    for part in parts {
        let next = rest
            .trim_start()
            .strip_prefix(part.text.trim())
            .ok_or_else(changed)?
            .trim_start();
        let elapsed = (span.end - span.start) as u128 * (text.len() - rest.len()) as u128
            / text.len() as u128;
        dialogue.push(SpeakerPart {
            start: span.start + elapsed as u64,
            speaker: remote_label(m, &part.speaker)?,
            text: rest[..rest.len() - next.len()].to_owned(),
        });
        rest = next;
    }
    if !rest.is_empty() {
        return Err(changed());
    }
    if dialogue.iter().all(|p| p.speaker == dialogue[0].speaker) {
        return Err(Reject::invalid(
            "same_speaker",
            "Use at least two speakers.",
        ));
    }
    Ok(dialogue)
}

fn attribute(
    m: &Meeting,
    rows: &mut [TranscriptTurn],
    id: u64,
    speaker: Option<String>,
    parts: Option<Vec<Part>>,
    reason: String,
) -> Op {
    let i = rows
        .iter()
        .position(|r| r.turn_id == id)
        .ok_or_else(|| Reject::invalid("unknown_turn", ""))?;
    let row = &mut rows[i];
    let line = m
        .transcript
        .lines()
        .nth(i)
        .ok_or_else(|| Reject::invalid("unknown_turn", ""))?;
    let current = staged_speaker(row, &m.rows[i], line);
    let span = row
        .span
        .filter(|s| s.source == 1 && s.start < s.end)
        .ok_or_else(|| Reject::locked("remote_only", ""))?;
    if !m.writable
        || row.private_audio
        || crate::live::local(current)
        || row.manual_edit.is_some()
        || row.speaker_locked
        || row.named_split() && row.attribution.is_none()
        || row.resegment.is_some()
        || !(crate::speakers::automatic_label(current)
            || crate::live::unattributed(current)
            || row
                .attribution
                .as_ref()
                .is_some_and(|a| a.speaker == current))
    {
        return Err(Reject::locked(
            "protected_speaker",
            "Only provisional or agent-assigned remote speakers can change.",
        ));
    }
    if reason.trim().is_empty() {
        return Err(Reject::invalid("missing_reason", ""));
    }
    let (label, dialogue) = match (speaker, parts) {
        (Some(name), None) => (remote_label(m, &name)?, vec![]),
        (None, Some(parts)) => ("Rozmówcy".to_owned(), split_parts(m, row, span, parts)?),
        _ => {
            return Err(Reject::invalid(
                "invalid_params",
                "Choose speaker or parts.",
            ));
        }
    };
    let previous = current.to_owned();
    let edit = row.attribution.get_or_insert_with(|| Attribution {
        speaker: String::new(),
        previous,
        dialogue: row.dialogue.clone(),
    });
    edit.speaker = label;
    row.dialogue = dialogue;
    Ok(json!({"turn_id":id, "speaker":edit.speaker, "parts":row.dialogue}))
}

fn resegment(
    m: &Meeting,
    rows: &mut [TranscriptTurn],
    ids: &[u64],
    output: Vec<OutputRow>,
    ledger: &Ledger,
    base: u64,
) -> Op {
    if !(2..=4).contains(&ids.len()) || output.is_empty() || output.len() > ids.len() {
        return Err(Reject::invalid(
            "row_count",
            "Supply 2-4 turn_ids and their new rows.",
        ));
    }
    for &id in ids {
        ledger.fresh(&key(id), base)?;
    }
    let start = rows
        .iter()
        .position(|r| r.turn_id == ids[0])
        .ok_or_else(|| Reject::invalid("unknown_turn", ""))?;
    let targets: Vec<_> = rows
        .iter()
        .enumerate()
        .skip(start)
        .filter(|(_, r)| !r.hidden())
        .take(ids.len())
        .map(|(i, _)| i)
        .collect();
    if !targets
        .iter()
        .map(|&i| rows[i].turn_id)
        .eq(ids.iter().copied())
    {
        return Err(Reject::invalid(
            "not_adjacent",
            "Use adjacent visible turns in transcript order.",
        ));
    }
    // Include the provenance of any earlier joins. Otherwise editing one
    // surviving caption would orphan its hidden source or split an Undo.
    let mut group = std::collections::BTreeSet::new();
    for &i in &targets {
        group.insert(rows[i].turn_id);
        if let Some(s) = &rows[i].resegment {
            group.extend(&s.group);
        }
    }
    let members: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| group.contains(&r.turn_id))
        .map(|(i, _)| i)
        .collect();
    if members.len() != group.len() {
        return Err(Reject::invalid("missing_source", ""));
    }
    let lines: Vec<_> = m.transcript.lines().collect();
    let mut origin = None;
    for &i in &members {
        let row = &rows[i];
        ledger.fresh(&key(row.turn_id), base)?;
        let line = lines
            .get(i)
            .ok_or_else(|| Reject::invalid("unknown_turn", ""))?;
        if row.private_audio || crate::live::muted_line(line) {
            return Err(Reject::locked("muted_turn", ""));
        }
        if row.manual_edit.is_some() {
            return Err(Reject::locked("manual_edit", ""));
        }
        if !row.dialogue.is_empty() {
            return Err(Reject::locked("dialogue", ""));
        }
        let speaker = staged_speaker(row, &m.rows[i], line);
        if row.mixed_voices || crate::live::unattributed(speaker) {
            return Err(Reject::locked(
                "unattributed",
                "Wait for a single speaker label.",
            ));
        }
        let span = row
            .span
            .filter(|s| s.start < s.end && s.source <= 1)
            .ok_or_else(|| Reject::invalid("missing_span", ""))?;
        let here = (row.audio_file.as_str(), span.source, speaker);
        if speaker.is_empty()
            || row.audio_file.is_empty()
            || origin.replace(here).is_some_and(|prior| prior != here)
        {
            return Err(Reject::invalid(
                "different_source",
                "Use one speaker, channel and recording.",
            ));
        }
    }
    let mut text = vec![String::new(); ids.len()];
    let mut remaining = ids.iter().copied().enumerate();
    for part in output {
        let Some((at, _)) = remaining.find(|&(_, id)| id == part.turn_id) else {
            return Err(Reject::invalid(
                "output_order",
                "Use each input ID at most once in transcript order.",
            ));
        };
        if part.text.chars().any(char::is_control) {
            return Err(Reject::invalid("single_line", ""));
        }
        text[at] = part.text.trim().to_owned();
    }
    if text.iter().all(String::is_empty)
        || !Wording::from_rows(targets.iter().map(|&i| rows[i].visible()))
            .conserved(Wording::from_rows(text.iter().map(String::as_str)))
    {
        return Err(Reject::invalid(
            "wording_changed",
            "Keep all words in order. Use correct for wording changes.",
        ));
    }
    if !m.writable {
        return Err(Reject::locked("saving", "Captions are being saved."));
    }
    let group: Vec<_> = members.iter().map(|&i| rows[i].turn_id).collect();
    let mut result = Vec::new();
    for i in members {
        let row = &mut rows[i];
        let next = if let Some(at) = targets.iter().position(|&j| j == i) {
            result.push(json!({"turn_id":row.turn_id,"text":text[at]}));
            std::mem::take(&mut text[at])
        } else {
            row.visible().to_owned()
        };
        // The first join can replace a cited audio review. Later joins
        // can replace a cited presentation of the same physical row.
        row.remember_evidence();
        row.resegment = Some(Resegmentation {
            group: group.clone(),
            text: next,
        });
    }
    Ok(json!({"rows":result}))
}

/// Apply one operation and note how it changed or moved the words.
pub(super) fn apply(
    m: &Meeting,
    rows: &mut [TranscriptTurn],
    op: TranscriptOp,
    ledger: &Ledger,
    base: u64,
    edits: &mut Vec<Edit>,
) -> Op {
    let texts = |rows: &[TranscriptTurn], ids: &[u64]| {
        let found = ids.iter().filter_map(|id| {
            let row = rows.iter().find(|r| r.turn_id == *id)?;
            Some((*id, row.visible().to_owned()))
        });
        found.collect::<Vec<_>>()
    };
    match &op {
        TranscriptOp::Attribute { .. } => patch(m, rows, op, ledger, base),
        TranscriptOp::Resegment { turn_ids, .. } => {
            let ids = turn_ids.clone();
            let before = texts(rows, &ids);
            let result = patch(m, rows, op, ledger, base)?;
            edits.push(Edit::moved(before, &texts(rows, &ids)));
            Ok(result)
        }
        TranscriptOp::Correct {
            turn_id,
            heard,
            spelling_only,
            ..
        } => {
            let (id, material) = (*turn_id, !spelling_only);
            let heard = heard.trim().to_owned();
            let before = texts(rows, &[id]);
            let result = patch(m, rows, op, ledger, base)?;
            for ((_, before), (_, after)) in before.into_iter().zip(texts(rows, &[id])) {
                edits.extend(Edit::corrected(id, before, &after, &heard, material));
            }
            Ok(result)
        }
    }
}

fn patch(
    m: &Meeting,
    rows: &mut [TranscriptTurn],
    op: TranscriptOp,
    ledger: &Ledger,
    base: u64,
) -> Op {
    let (turn_id, heard, likely, reason, confidence, vocabulary) = match op {
        TranscriptOp::Attribute {
            turn_id,
            speaker,
            parts,
            reason,
        } => {
            ledger.fresh(&key(turn_id), base)?;
            return attribute(m, rows, turn_id, speaker, parts, reason);
        }
        TranscriptOp::Resegment {
            turn_ids,
            rows: output,
        } => return resegment(m, rows, &turn_ids, output, ledger, base),
        TranscriptOp::Correct {
            turn_id,
            heard,
            likely,
            reason,
            confidence,
            vocabulary,
            spelling_only: _,
        } => (turn_id, heard, likely, reason, confidence, vocabulary),
    };
    ledger.fresh(&key(turn_id), base)?;
    let at = rows
        .iter()
        .position(|r| r.turn_id == turn_id)
        .ok_or_else(|| Reject::invalid("unknown_turn", ""))?;
    if m.transcript
        .lines()
        .nth(at)
        .is_none_or(crate::live::muted_line)
    {
        return Err(Reject::locked("muted_turn", ""));
    }
    let row = &rows[at];
    if row.manual_edit.is_some() {
        return Err(Reject::locked("manual_edit", "The user edited this turn."));
    }
    if !revisable(row) {
        return Err(Reject::locked(
            "reviewed_audio",
            "This wording comes from a separate audio review.",
        ));
    }
    if !(0.95..=1.).contains(&confidence) {
        return Err(Reject::invalid(
            "low_confidence",
            "Correct only with confidence 0.95 or higher.",
        ));
    }
    let heard = heard.trim();
    if heard.is_empty() || row.visible().matches(heard).count() != 1 {
        return Err(Reject::invalid(
            "heard_not_unique",
            "Copy a span that occurs exactly once in the current text.",
        ));
    }
    // The first correction shares every rule with batch analysis. A second one
    // is checked against the wording currently on screen.
    let current = TranscriptTurn::new(turn_id, row.visible());
    let first = row.correction.is_none() && row.resegment.is_none();
    let source = if first { row } else { &current };
    let data = json!({"corrections":[{"turn_id":turn_id,"heard":heard,"likely":likely,
        "reason":reason,"confidence":confidence,"vocabulary":vocabulary.unwrap_or(false)}]});
    let update = conversation::corrections(&data, std::slice::from_ref(source))
        .pop()
        .ok_or_else(|| {
            Reject::invalid(
                "correction_rules",
                "Replace whole words with 1-6 different words on one line and give a reason.",
            )
        })?;
    let mut next = if let Some(segment) = &row.resegment {
        let mut next = row.clone();
        next.remember_evidence();
        next.resegment = Some(Resegmentation {
            group: segment.group.clone(),
            text: update.display_text,
        });
        next.correction_terms = update.correction_terms;
        next
    } else if first {
        update
    } else {
        let edit = update
            .correction
            .as_ref()
            .ok_or_else(|| Reject::invalid("correction_rules", ""))?;
        compose(row, update.display_text.clone(), edit)
    };
    if !m.writable {
        return Err(Reject::locked("saving", "Captions are being saved."));
    }
    let text = next.visible().to_owned();
    if row.attribution.is_some() && !row.dialogue.is_empty() {
        next.reconcile_dialogue(&format!("[00:00] Rozmówcy · {text}"));
        if next.dialogue.is_empty() {
            return Err(Reject::locked(
                "speaker_boundary",
                "Correct one speaker at a time.",
            ));
        }
    }
    rows[at] = next;
    Ok(json!({"turn_id":turn_id,"text":text}) as Value)
}
