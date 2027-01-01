//! Reversible wording corrections proposed by the agent. The recognized text
//! stays in raw_text, so evidence quotes survive every correction.
use super::{Ledger, Mark, Meeting, Op, Reject, conversation, fingerprint};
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
    next.memory_edits.clear();
    next.correction_terms = edit
        .vocabulary
        .then(|| edit.likely.clone())
        .into_iter()
        .collect();
    if display == row.raw_text {
        next.correction = None;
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
    let mut combined = Correction {
        vocabulary: false,
        heard: span(&old),
        likely: span(&new),
        reason: edit.reason.clone(),
        confidence: edit.confidence.min(earlier),
        source: "memory".into(),
    };
    if let Some(parts) =
        crate::desktop::citations::compose_edits(row, edit, &display, &mut combined)
    {
        // A single revision may have supplied extra surrounding words that
        // the compact correction already trimmed. Prefer the tighter span.
        if parts.len() > 1
            || parts
                .first()
                .is_some_and(|p| p.heard.len() < combined.heard.len())
        {
            next.memory_edits = parts;
        }
    }
    next.correction = Some(combined);
    next.display_text = display;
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
            let mut chars = text.nfd().flat_map(char::to_lowercase).nfd().peekable();
            let mut previous: Option<char> = None;
            while let Some(c) = chars.next() {
                let next = chars.peek().copied();
                let numeric = |c: Option<char>| c.is_some_and(char::is_numeric);
                let token = c == '.'
                    && !previous.is_some_and(Self::sentence_punctuation)
                    && next.is_some_and(|c| !c.is_whitespace() && !Self::sentence_punctuation(c));
                if c.is_whitespace()
                    || Self::sentence_punctuation(c)
                        && !token
                        && !numeric(previous)
                        && !numeric(next)
                {
                    out.gaps.entry(out.body.len()).or_default().push(c);
                } else {
                    out.body.push(c);
                }
                previous = Some(c);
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

impl Wording {
    // Whitespace and row breaks delimit the same tokens before and after a join.
    fn token_edges(&self) -> Vec<usize> {
        let mut edges = vec![0];
        edges.extend(
            self.gaps
                .iter()
                .filter_map(|(&at, gap)| gap.contains(char::is_whitespace).then_some(at)),
        );
        edges.extend_from_slice(&self.cuts);
        edges.sort_unstable();
        edges.dedup();
        edges
    }

    fn tokens(&self, edges: &[usize]) -> Vec<&str> {
        edges.windows(2).map(|p| &self.body[p[0]..p[1]]).collect()
    }

    fn corrected_cuts(&self, shown: &Self, group: &[&TranscriptTurn]) -> Vec<Option<usize>> {
        let before = self.token_edges();
        let after = shown.token_edges();
        let old = self.tokens(&before);
        let new = shown.tokens(&after);
        // A later join can hide the row that recorded an edit. Check every
        // member's history, keeping each reading in the same token coordinates
        // as the current group. Rows outside an earlier join still contributed
        // their physical wording, and visible siblings supply the other cuts.
        let mut history = Vec::new();
        for row in group {
            for (&index, ids) in &row.prior_groups {
                if !group
                    .windows(2)
                    .any(|pair| ids.contains(&pair[0].turn_id) && ids.contains(&pair[1].turn_id))
                {
                    continue;
                }
                let Some(text) = row.prior_evidence.get(index) else {
                    return vec![None; self.cuts.len()];
                };
                history.push(Self::from_rows(group.iter().map(|member| {
                    if member.turn_id == row.turn_id {
                        text.as_str()
                    } else if ids.contains(&member.turn_id) {
                        member.visible()
                    } else {
                        member.display_text.as_str()
                    }
                })));
            }
        }
        let mut readings = vec![old];
        readings.extend(history.iter().map(|step| step.tokens(&step.token_edges())));
        readings.push(new);
        let old = &readings[0];
        let new = readings.last().unwrap();
        // An insertion and a deletion can cancel out. Verify the count and
        // substitution at every step before projecting a position directly.
        let substitutions = readings.windows(2).all(|pair| {
            let (left, right) = (&pair[0], &pair[1]);
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .filter(|(l, r)| l != r)
                    .take(2)
                    .count()
                    <= 1
        });
        // The same anchor must be unambiguous in every reading. A word can
        // be inserted on one side and its original removed on the other.
        let prefix = readings
            .iter()
            .map(|step| old.iter().zip(step).take_while(|(l, r)| l == r).count())
            .min()
            .unwrap();
        let suffix = readings
            .iter()
            .map(|step| {
                old.iter()
                    .rev()
                    .zip(step.iter().rev())
                    .take_while(|(l, r)| l == r)
                    .count()
            })
            .min()
            .unwrap();
        let unique = |j: usize| {
            readings
                .iter()
                .all(|step| step.iter().filter(|&&w| w == old[j]).take(2).count() == 1)
        };
        self.cuts
            .iter()
            .map(|&cut| {
                let i = before.binary_search(&cut).ok()?;
                let tail = before.len() - 1 - i;
                if tail == 0 {
                    return Some(shown.body.len());
                }
                match (i < prefix, tail < suffix) {
                    (true, false) if unique(i) => return Some(after[i]),
                    (false, true) if unique(i - 1) => return Some(after[after.len() - 1 - tail]),
                    _ => {}
                }
                // Separate spelling fixes can straddle a cut, and a digit can
                // be inserted at the cut itself. Use an unchanged neighboring
                // token only if its position is unique throughout.
                if i == 0 || !substitutions {
                    return None;
                }
                for j in [i - 1, i] {
                    if old[j] == new[j] && unique(j) {
                        return Some(after[i]);
                    }
                }
                None
            })
            .collect()
    }
}

// Check the edge of a literal excerpt without normalizing away its punctuation.
// The iterator starts just outside the quote and runs away from it on either side.
pub(in crate::desktop) fn joins_excerpt(
    edge: char,
    mut outside: impl Iterator<Item = char>,
) -> bool {
    let Some(next) = outside.next() else {
        return false;
    };
    if next.is_alphanumeric() {
        return !(Wording::spaceless(next) && Wording::spaceless(edge));
    }
    if matches!(next, '-' | '‐' | '‑' | '–' | '—' | '−') {
        return outside.next().is_some_and(char::is_alphanumeric);
    }
    if edge.is_numeric()
        && (Wording::sentence_punctuation(next)
            || matches!(next, '/' | '’' | '\'' | '٫' | '٬' | '\u{a0}' | '\u{202f}'))
    {
        return outside.next().is_some_and(char::is_numeric);
    }
    is_combining_mark(next)
}

// Inline citations should not split inflections, units or attached symbols.
// In spaceless scripts the next letter may instead start a new word.
pub(in crate::desktop) fn continues_excerpt(last: char, after: &str) -> bool {
    use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};
    let mut chars = after.chars();
    let Some(next) = chars.next() else {
        return false;
    };
    if next.is_alphabetic() {
        return !Wording::spaceless(next);
    }
    if matches!(next, '\'' | '’') && chars.next().is_some_and(char::is_alphabetic) {
        return true;
    }
    if !matches!(next, '`' | '~' | '>' | '|')
        && next.general_category_group() == GeneralCategoryGroup::Symbol
    {
        return true;
    }
    joins_excerpt(last, after.chars())
        || last.is_numeric()
            && after
                .trim_start_matches(['\u{a0}', '\u{202f}'])
                .starts_with(|c: char| {
                    matches!(c, '%' | '‰' | '％')
                        || c.general_category() == GeneralCategory::CurrencySymbol
                })
}

/// Invert the presentation cuts. Work in the same Unicode stream that
/// resegment checked, so moved punctuation has no effect on word ownership.
pub(in crate::desktop) fn quote_sources(
    group: &[&TranscriptTurn],
    target: &TranscriptTurn,
    quote: &str,
) -> Option<std::ops::Range<usize>> {
    let physical = Wording::from_rows(group.iter().map(|r| r.display_text.as_str()));
    let shown = Wording::from_rows(group.iter().map(|r| r.visible()));
    if physical.cuts.len() != group.len() {
        return None;
    }
    let text = target.visible();
    let words = Wording::from_rows(std::iter::once(quote)).body;
    if words.is_empty() {
        return None;
    }
    let start = if let Some(at) = text.find(quote) {
        if text.rfind(quote)? != at {
            return None;
        }
        let prefix = group
            .iter()
            .take_while(|r| r.turn_id != target.turn_id)
            .map(|r| r.visible())
            .chain([&text[..at]]);
        Wording::from_rows(prefix).body.len()
    } else {
        // A quotation can cross several visible captions after Undo.
        let at = shown.body.find(&words)?;
        if at != shown.body.rfind(&words)? {
            return None;
        }
        at
    };
    if !shown.body.get(start..)?.starts_with(&words) {
        return None;
    }
    let cuts = if physical.body == shown.body {
        physical.cuts.into_iter().map(Some).collect()
    } else {
        physical.corrected_cuts(&shown, group)
    };
    // An uncertain boundary elsewhere need not obscure the two edges
    // of this excerpt. Each endpoint must be inside a known pair of cuts.
    let owner = |at| {
        let i = cuts
            .iter()
            .position(|end| end.is_some_and(|end| end > at))?;
        (i == 0 || cuts[i - 1].is_some_and(|left| left <= at)).then_some(i)
    };
    let first = owner(start)?;
    let last = owner(start + words.len() - 1)?;
    Some(first..last + 1)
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

pub(super) fn apply(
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
            ..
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
    if heard.is_empty() || !crate::desktop::citations::unique(row.visible(), heard) {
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
