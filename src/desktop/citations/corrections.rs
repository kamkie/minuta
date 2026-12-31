//! Physical byte ranges for accepted caption corrections. Each component
//! maps one unique original span to its position in the saved display.
use super::{TranscriptTurn, unique};
use crate::store::Correction;
use std::ops::Range;

struct Span<'a> {
    raw: Range<usize>,
    shown: Range<usize>,
    edit: &'a Correction,
}

fn spans(row: &TranscriptTurn) -> Option<Vec<Span<'_>>> {
    let combined = row.correction.as_ref()?;
    let raw = &row.raw_text;
    let shown = &row.display_text;
    if !unique(raw, &combined.heard)
        || combined.likely.trim().is_empty()
        || raw.replacen(&combined.heard, &combined.likely, 1) != *shown
    {
        return None;
    }
    let edits = if row.memory_edits.is_empty() {
        std::slice::from_ref(combined)
    } else {
        &row.memory_edits
    };
    // Validate the unchanged gaps and every replacement, even outside the
    // requested excerpt. Stale or overlapping components give no projection.
    let (mut original, mut display) = (0, 0);
    let mut spans = Vec::with_capacity(edits.len());
    for edit in edits {
        let at = raw.find(&edit.heard)?;
        let gap = raw.get(original..at)?;
        let start = display + gap.len();
        if edit.heard.trim().is_empty()
            || edit.likely.trim().is_empty()
            || raw.rfind(&edit.heard)? != at
            || shown.get(display..start)? != gap
            || !shown.get(start..)?.starts_with(&edit.likely)
        {
            return None;
        }
        original = at + edit.heard.len();
        display = start + edit.likely.len();
        spans.push(Span {
            raw: at..original,
            shown: start..display,
            edit,
        });
    }
    (raw[original..] == shown[display..]).then_some(spans)
}

// Only boundaries in unchanged text or at the edges of an edit are reversible.
fn translate(at: usize, spans: &[Span<'_>], to_raw: bool) -> Option<usize> {
    let (mut from, mut to) = (0, 0);
    for span in spans {
        let (source, target) = if to_raw {
            (&span.shown, &span.raw)
        } else {
            (&span.raw, &span.shown)
        };
        if at <= source.start {
            break;
        }
        if at < source.end {
            return None;
        }
        (from, to) = (source.end, target.end);
    }
    Some(to + (at - from))
}

/// Compose a subsequent edit in display coordinates with earlier physical
/// spans. A revision touching an existing edit absorbs just that component.
pub(in crate::desktop) fn compose_edits(
    row: &TranscriptTurn,
    edit: &Correction,
    display: &str,
) -> Option<Vec<Correction>> {
    let spans = spans(row)?;
    let start = row.display_text.find(&edit.heard)?;
    let end = start + edit.heard.len();
    let first = spans.partition_point(|s| s.shown.end <= start);
    let after = spans.partition_point(|s| s.shown.start < end);
    let overlaps = &spans[first..after];
    let left = overlaps.first().map_or(start, |s| start.min(s.shown.start));
    let right = overlaps.last().map_or(end, |s| end.max(s.shown.end));
    let a = translate(left, &spans, true)?;
    let b = translate(right, &spans, true)?;
    let raw = row.raw_text.get(a..b)?;
    let likely = display.get(left..right - edit.heard.len() + edit.likely.len())?;
    let mut parts = spans[..first]
        .iter()
        .map(|s| s.edit.clone())
        .collect::<Vec<_>>();
    if raw != likely {
        if !unique(&row.raw_text, raw) {
            return None;
        }
        parts.push(Correction {
            heard: raw.into(),
            likely: likely.into(),
            ..edit.clone()
        });
    }
    parts.extend(spans[after..].iter().map(|s| s.edit.clone()));
    Some(parts)
}

/// The same original quote can occur again inside a replacement. Unchanged
/// context on either side keeps its ownership even when byte lengths shift.
pub(in crate::desktop) fn answer_moved(row: &TranscriptTurn, quote: &str) -> bool {
    if quote.is_empty()
        || row.manual_edit.is_some()
        || row.resegment.is_some()
        || row
            .correction
            .as_ref()
            .is_none_or(|edit| edit.source != "memory")
    {
        return false;
    }
    let Some(spans) = spans(row) else {
        return false;
    };
    spans.iter().any(|span| {
        let raw = &span.edit.heard;
        let shown = &span.edit.likely;
        let prefix = raw
            .bytes()
            .zip(shown.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = raw
            .bytes()
            .rev()
            .zip(shown.bytes().rev())
            .take(raw.len().min(shown.len()) - prefix)
            .take_while(|(a, b)| a == b)
            .count();
        let left = span.shown.start + prefix;
        let right = span.shown.end - suffix;
        // Include overlapping copies and quotes crossing a deletion point.
        row.display_text
            .char_indices()
            .take_while(|(i, _)| *i < right)
            .any(|(i, _)| i + quote.len() > left && row.display_text[i..].starts_with(quote))
    })
}

pub(in crate::desktop) fn original_answer<'a>(
    row: &'a TranscriptTurn,
    quote: &str,
) -> Option<&'a str> {
    let edit = row.correction.as_ref()?;
    if row.manual_edit.is_some()
        || row.resegment.is_some()
        || row.mixed_voices
        || !row.dialogue.is_empty()
        || edit.source != "memory"
        || !(0.95..=1.0).contains(&edit.confidence)
        || quote.is_empty()
        || quote.chars().count() > 600
        || !unique(&row.display_text, quote)
    {
        return None;
    }
    let spans = spans(row)?;
    let start = row.display_text.find(quote)?;
    let a = translate(start, &spans, true)?;
    let b = translate(start + quote.len(), &spans, true)?;
    let original = row.raw_text.get(a..b)?;
    (original.trim() == original && unique(&row.raw_text, original)).then_some(original)
}

pub(super) fn corrected_quote(row: &TranscriptTurn, quote: &str) -> Option<String> {
    if !unique(&row.raw_text, quote) {
        return None;
    }
    let spans = spans(row)?;
    let start = row.raw_text.find(quote)?;
    let a = translate(start, &spans, false)?;
    let b = translate(start + quote.len(), &spans, false)?;
    let shown = row.display_text.get(a..b)?;
    (shown != quote).then(|| shown.to_owned())
}
