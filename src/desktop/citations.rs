//! Project stored citations onto the current captions. The board keeps its
//! original IDs, indices, timestamps and quotes for reconciliation and Undo.
use super::{agent_tools, store::TranscriptTurn};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) struct Citations<'a> {
    rows: &'a [TranscriptTurn],
    positions: BTreeMap<u64, usize>,
}

// Replay only a recorded physical edit wholly inside the original quote.
// Archived captions and manual edits don't describe a splice on raw_text.
fn moved_correction(
    group: &[&TranscriptTurn],
    source: &TranscriptTurn,
    quote: &str,
) -> Option<u64> {
    let edit = source.correction.as_ref()?;
    let raw = &source.raw_text;
    if edit.likely.trim().is_empty()
        || !quote.contains(&edit.heard)
        || raw.find(&edit.heard) != raw.rfind(&edit.heard)
        || raw.replacen(&edit.heard, &edit.likely, 1) != source.display_text
    {
        return None;
    }
    let corrected = quote.replacen(&edit.heard, &edit.likely, 1);
    let wording = group
        .iter()
        .map(|r| r.display_text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let needle = corrected.to_lowercase();
    if wording.find(&needle) != wording.rfind(&needle) {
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
