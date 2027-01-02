//! Project stored citations onto the current captions. The board keeps its
//! original IDs, indices, timestamps and quotes for reconciliation and Undo.
use super::{
    agent_tools,
    store::{TranscriptTurn, TurnSpan},
};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) struct Citations<'a> {
    rows: &'a [TranscriptTurn],
    positions: BTreeMap<u64, usize>,
}

fn unique(text: &str, quote: &str) -> bool {
    text.find(quote)
        .is_some_and(|at| Some(at) == text.rfind(quote))
}

// Map a displayed excerpt back through the same edits used to render history.
// Only the unchanged gaps (including their endpoints) identify quote boundaries.
fn original_quote<'a>(row: &'a TranscriptTurn, quote: &'a str) -> Option<&'a str> {
    let raw = &row.raw_text;
    let shown = &row.display_text;
    let edits = if row.memory_edits.is_empty() {
        std::slice::from_ref(row.correction.as_ref()?)
    } else {
        &row.memory_edits
    };
    let original_offset = |offset: usize| {
        let (mut old, mut new) = (0, 0);
        for edit in edits {
            let at = raw.find(&edit.heard)?;
            let gap = at.checked_sub(old)?;
            if offset <= new + gap {
                break;
            }
            old = at + edit.heard.len();
            new += gap + edit.likely.len();
        }
        Some(old + offset.checked_sub(new)?)
    };
    let original_at =
        |start| raw.get(original_offset(start)?..original_offset(start + quote.len())?);
    // The model can still quote the original, even when it is a prefix of
    // the replacement. Reject it if a complete edit created a competing hit.
    if raw.contains(quote) {
        let conflict = shown
            .match_indices(quote)
            .any(|(at, _)| original_at(at).is_some_and(|s| s != quote));
        return (!conflict).then_some(quote);
    }
    if !unique(shown, quote) {
        return None;
    }
    let original = original_at(shown.find(quote)?)?;
    (corrected_quote(row, original).as_deref() == Some(quote)).then_some(original)
}

pub(super) fn anchor_answer(row: &TranscriptTurn, value: &mut Value) {
    let Some(quote) = value.as_str().map(str::trim) else {
        return;
    };
    if !quote.is_empty()
        && quote.chars().count() <= 600
        && row.manual_edit.is_none()
        && row.resegment.is_none()
        && row
            .correction
            .as_ref()
            .is_some_and(|c| c.source == "memory")
        && row.display_text.contains(quote)
    {
        // The normal evidence checks still validate the original against the
        // submitted turn. An ambiguous excerpt must not fall back to another hit.
        let original = original_quote(row, quote).filter(|s| s.chars().count() <= 600);
        *value = Value::String(original.unwrap_or_default().into());
    }
}

// The reversible correction can span several edits, only some of which
// fall inside the quote. All offsets refer to the original physical turn.
pub(super) fn corrected_quote(source: &TranscriptTurn, quote: &str) -> Option<String> {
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

    pub fn proof_span(&self, i: usize, value: &Value) -> Option<TurnSpan> {
        let quote = value["quote"].as_str().or_else(|| value["text"].as_str());
        self.span(i, value["turn_id"].as_u64()?, quote.unwrap_or_default())
    }

    // The destination is a visible row. Its cited words may belong to a
    // different physical caption, or extend across several of them.
    pub fn span(&self, i: usize, id: u64, quote: &str) -> Option<TurnSpan> {
        let source = &self.rows[*self.positions.get(&id)?];
        let target = &self.rows[i];
        let parts = target.timed_parts(self.rows);
        if !quote.is_empty()
            && let Some(start) = target.visible().find(quote)
        {
            // Repeated words on one joined row do not identify a single cut.
            let last = target.visible().rfind(quote)?;
            if start == last
                && unique(&source.display_text, quote)
                && let Some(span) = source.span.filter(|s| s.start < s.end)
            {
                return Some(span);
            }
            let mut offset = 0;
            return parts
                .iter()
                .filter_map(|(text, span)| {
                    let at = offset;
                    offset += text.len();
                    (at < last + quote.len() && offset > start).then_some(*span)
                })
                .reduce(TurnSpan::cover);
        }
        // A quote captured before a cut moved still belongs to its source.
        if !quote.is_empty()
            && (source.display_text.contains(quote) || source.raw_text.contains(quote))
        {
            return source.span.filter(|s| s.start < s.end);
        }
        // A joined reading outlives its join. Undo can spread its words over
        // several rows and a later cut can move them to another join, so time
        // them by the captions that the reading was made from.
        // Without the timing of one of them the range is unknown.
        let earlier = source.prior_groups.iter().filter_map(|(&k, ids)| {
            let reading = source.prior_evidence.get(k)?;
            (!quote.is_empty() && reading.contains(quote)).then_some((reading, ids))
        });
        if let Some(span) = earlier
            .map(|(reading, ids)| self.spoken(reading, ids, quote))
            .reduce(|a, b| Some(a?.cover(b?)))
        {
            return span;
        }
        parts.iter().map(|(_, s)| *s).reduce(TurnSpan::cover)
    }

    /// The recording range of words quoted from a reading of joined captions.
    fn spoken(&self, reading: &str, ids: &[u64], quote: &str) -> Option<TurnSpan> {
        let rows = ids
            .iter()
            .map(|id| Some(&self.rows[*self.positions.get(id)?]))
            .collect::<Option<Vec<_>>>()?;
        let physical = rows.iter().map(|r| r.display_text.as_str());
        let physical = physical.collect::<Vec<_>>();
        let (first, last) = agent_tools::read_from(&physical, reading, quote);
        rows[first..=last]
            .iter()
            .map(|r| r.span.filter(|s| s.start < s.end && !r.private_audio))
            .reduce(|a, b| Some(a?.cover(b?)))?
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
