//! Project stored citations onto the current captions. The board keeps its
//! original IDs, indices, timestamps and quotes for reconciliation and Undo.
use super::{agent_tools, store::TranscriptTurn};
use serde_json::Value;
use std::collections::BTreeMap;

mod timing;
pub(super) use timing::Interval;

/// One reference per spoken line in the Stop prompt. Dialogue expands
/// to several lines while keeping one physical ID. Leave the words in speech.
pub(crate) fn final_sources(text: &str, rows: &[TranscriptTurn]) -> Vec<Value> {
    let sources = Citations::new(rows);
    let mut turns = Vec::new();
    for (line, row) in text.lines().zip(rows) {
        if row.hidden() || crate::live::muted_line(line) {
            continue;
        }
        let entry = if row.private_audio {
            Value::Null
        } else {
            serde_json::json!({"turn_id":row.turn_id,"meeting_spans":sources.meeting_spans(row)})
        };
        turns.extend(std::iter::repeat_n(entry, row.parts(line).len().max(1)));
    }
    turns
}

/// Astra Live can return a complete document instead of section patches.
pub(crate) fn render_details(note: &str, text: &str, rows: &[TranscriptTurn]) -> String {
    use crate::store::DETAIL_MARKER;
    let sources = Citations::new(rows);
    let (intro, details) = note.split_once(DETAIL_MARKER).unzip();
    let mut rendered =
        sources.render_generated(intro.unwrap_or(note), text, false, &mut Vec::new());
    if let Some(body) = details {
        rendered.push_str(DETAIL_MARKER);
        rendered.push_str(&sources.details(body, text));
    }
    rendered
}

pub(super) struct Citations<'a> {
    rows: &'a [TranscriptTurn],
    positions: BTreeMap<u64, usize>,
}

fn unique(text: &str, quote: &str) -> bool {
    text.find(quote)
        .is_some_and(|at| Some(at) == text.rfind(quote))
}

/// An original quote may also occur at a different location inside the
/// replacement. Check every possible start, including overlapping copies.
pub(super) fn answer_moved(row: &TranscriptTurn, quote: &str) -> bool {
    let Some(edit) = row.correction.as_ref() else {
        return false;
    };
    if quote.is_empty()
        || row.manual_edit.is_some()
        || row.resegment.is_some()
        || edit.source != "memory"
    {
        return false;
    }
    let Some(at) = row.raw_text.find(&edit.heard) else {
        return false;
    };
    let end = at + edit.likely.len();
    row.display_text
        .char_indices()
        .take_while(|(i, _)| *i < end)
        .any(|(i, _)| {
            i + quote.len() > at
                && row.display_text[i..].starts_with(quote)
                && row.raw_text.get(i..i + quote.len()) != Some(quote)
        })
}

/// Invert a saved wording correction for a question answer. Keep the physical
/// quote as the evidence used by reconciliation, topic history and Undo.
pub(super) fn original_answer<'a>(row: &'a TranscriptTurn, quote: &str) -> Option<&'a str> {
    let edit = row.correction.as_ref()?;
    let raw = &row.raw_text;
    let shown = &row.display_text;
    if row.manual_edit.is_some()
        || row.resegment.is_some()
        || row.mixed_voices
        || !row.dialogue.is_empty()
        || edit.source != "memory"
        || !(0.95..=1.0).contains(&edit.confidence)
        || edit.heard.trim().is_empty()
        || edit.likely.trim().is_empty()
        || quote.is_empty()
        || quote.chars().count() > 600
        || !unique(shown, quote)
    {
        return None;
    }
    // Both endpoints must lie outside the replacement. Its interior has no
    // reliable byte-to-byte correspondence with the original wording.
    let start = shown.find(quote)?;
    let end = start + quote.len();
    let at = raw.find(&edit.heard)?;
    if start > at || end < at + edit.likely.len() {
        return None;
    }
    let original = raw.get(start..end - edit.likely.len() + edit.heard.len())?;
    // The existing forward projection verifies uniqueness, the full display
    // and each recorded component of a multi-part correction.
    (original.trim() == original && corrected_quote(row, original).as_deref() == Some(quote))
        .then_some(original)
}

// The reversible correction can span several edits, only some of which
// fall inside the quote. All offsets refer to the original physical turn.
fn corrected_quote(source: &TranscriptTurn, quote: &str) -> Option<String> {
    let edit = source.correction.as_ref()?;
    let raw = &source.raw_text;
    if edit.likely.trim().is_empty()
        || !unique(raw, quote)
        || !unique(raw, &edit.heard)
        || raw.replacen(&edit.heard, &edit.likely, 1) != source.display_text
    {
        return None;
    }
    if source.memory_edits.is_empty() {
        return quote
            .contains(&edit.heard)
            .then(|| quote.replacen(&edit.heard, &edit.likely, 1));
    }

    let start = raw.find(quote)?;
    let end = start + quote.len();
    let mut projected = quote.to_owned();
    let mut replay = raw.clone();
    let mut right = raw.len();
    // Replay the entire batch right to left, including the edits outside
    // the excerpt. A partial overlap can't identify the new quote boundary.
    for part in source.memory_edits.iter().rev() {
        let at = raw.find(&part.heard)?;
        let until = at + part.heard.len();
        if until > right || raw.rfind(&part.heard)? != at || part.likely.trim().is_empty() {
            return None;
        }
        replay.replace_range(at..until, &part.likely);
        right = at;
        if at >= end || until <= start {
            continue;
        }
        if at < start || until > end {
            return None;
        }
        projected.replace_range(at - start..until - start, &part.likely);
    }
    (replay == source.display_text && projected != quote).then_some(projected)
}

fn moved_correction(
    group: &[&TranscriptTurn],
    source: &TranscriptTurn,
    quote: &str,
) -> Option<u64> {
    let corrected = corrected_quote(source, quote)?;
    let wording = group
        .iter()
        .map(|r| r.display_text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let needle = corrected.to_lowercase();
    if !unique(&wording, &needle) {
        return None;
    }
    agent_tools::moved_quote(group, source, &corrected)
}

impl<'a> Citations<'a> {
    pub fn new(rows: &'a [TranscriptTurn]) -> Self {
        Self {
            rows,
            positions: rows
                .iter()
                .enumerate()
                .map(|(i, r)| (r.turn_id, i))
                .collect(),
        }
    }

    pub fn proof(&self, value: &Value) -> Option<usize> {
        let quote = value["quote"].as_str().or_else(|| value["text"].as_str());
        self.resolve(value["turn_id"].as_u64()?, quote.unwrap_or_default())
    }

    // Keep the hint's excerpt and jump tied to the same visible caption.
    // A valid jump alone doesn't prove which words replaced the quote.
    pub fn resolution(&self, value: &Value) -> Option<(String, Option<usize>)> {
        let quote = value["quote"].as_str()?;
        let target = self.proof(value);
        let excerpt = target.and_then(|i| {
            let id = value["turn_id"].as_u64()?;
            let source = &self.rows[*self.positions.get(&id)?];
            let caption = &self.rows[i];
            if source.manual_edit.is_some() || caption.manual_edit.is_some() {
                return None;
            }
            let corrected = corrected_quote(source, quote)?;
            let text = caption.visible();
            if text.contains(quote) && (!corrected.contains(quote) || !unique(text, quote)) {
                return None;
            }
            unique(text, &corrected).then_some(corrected)
        });
        Some((excerpt.unwrap_or_else(|| quote.to_owned()), target))
    }

    pub fn resolve(&self, id: u64, quote: &str) -> Option<usize> {
        let &i = self.positions.get(&id)?;
        let source = &self.rows[i];
        if quote.trim().is_empty() {
            return TranscriptTurn::presentation_index(self.rows, id);
        }
        let current = source.resegment.as_ref().map(|s| &s.group);
        let prior = source
            .prior_groups
            .iter()
            .filter_map(|(&k, ids)| source.prior_evidence.get(k)?.contains(quote).then_some(ids));
        if current.is_none() && prior.clone().next().is_none() {
            // Ordinary wording corrections still link to the physical turn.
            return Some(i);
        }
        if !source.supports(quote) && !source.display_text.contains(quote) {
            return None;
        }
        let mut target = None;
        if let Some(ids) = current {
            if !ids.contains(&id) {
                return None;
            }
            let group = ids
                .iter()
                .map(|id| {
                    let row = &self.rows[*self.positions.get(id)?];
                    (row.resegment.as_ref()?.group == *ids).then_some(row)
                })
                .collect::<Option<Vec<_>>>()?;
            // A correction can remove every literal match. A complete join
            // still identifies the caption unless Undo restored other sources.
            let mut visible = group.iter().filter(|row| !row.hidden());
            if let Some(only) = visible.next()
                && visible.next().is_none()
                && prior.clone().flatten().all(|member| ids.contains(member))
            {
                return self.positions.get(&only.turn_id).copied();
            }
            if source.raw_text != source.display_text
                && source.raw_text.find(quote) != source.raw_text.rfind(quote)
            {
                return None;
            }
            if source.raw_text.contains(quote) && !source.display_text.contains(quote) {
                // Another caption may still contain the old wording. Require
                // its destination below to agree with the corrected offset.
                if prior.clone().next().is_some() {
                    return None;
                }
                let moved = moved_correction(&group, source, quote)?;
                target = Some(*self.positions.get(&moved)?);
            } else if let Some(target) = agent_tools::moved_quote(&group, source, quote) {
                // Identical words can move out while another occurrence
                // moves in. We don't know which version the citation used.
                if target != id && source.visible().contains(quote) {
                    return None;
                }
                return self.positions.get(&target).copied();
            }
            // If this turn first gained the words in its current caption,
            // a citation of this turn can only refer to that occurrence.
            if source.visible().contains(quote)
                && !source.raw_text.contains(quote)
                && !source.display_text.contains(quote)
                && !source
                    .prior_evidence
                    .iter()
                    .any(|text| text.contains(quote))
            {
                return Some(i);
            }
            if group
                .iter()
                .filter(|r| r.display_text.contains(quote))
                .count()
                > 1
            {
                return None;
            }
        }
        // After a correction or Undo, a quote from an earlier reading
        // needs a unique visible match among its contributors.
        let quote = quote.to_lowercase();
        for ids in current.into_iter().chain(prior) {
            let mut text = String::new();
            let mut ends = Vec::new();
            for id in ids {
                let &j = self.positions.get(id)?;
                let row = &self.rows[j];
                if row.hidden() {
                    continue;
                }
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(&row.visible().to_lowercase());
                ends.push((text.len(), j));
            }
            // A quote captured on a joined row can span several rows on Undo.
            for offset in [text.find(&quote), text.rfind(&quote)]
                .into_iter()
                .flatten()
            {
                let &(_, j) = ends.iter().find(|(end, _)| *end > offset)?;
                if target.replace(j).is_some_and(|previous| previous != j) {
                    return None;
                }
            }
        }
        target
    }
}
