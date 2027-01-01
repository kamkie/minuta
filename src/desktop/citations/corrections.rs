//! Physical byte ranges for accepted caption corrections. The ordered
//! components must identify a single mapping from original to display.
use super::{TranscriptTurn, agent_tools, unique};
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
        let at = original + raw[original..].find(&edit.heard)?;
        let gap = &raw[original..at];
        let start = display + gap.len();
        if edit.heard.trim().is_empty()
            || edit.likely.trim().is_empty()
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
    // The forward scan found the earliest non-overlapping placements.
    // Check the latest ones too. A repeated word is safe only when the
    // other components force its position in both scans.
    let mut limit = raw.len();
    for span in spans.iter().rev() {
        if raw[..limit].rfind(&span.edit.heard)? != span.raw.start {
            return None;
        }
        limit = span.raw.start;
    }
    (raw[original..] == shown[display..]).then_some(spans)
}

// The words distinguishing a repeated source locate the edit, but stay
// unchanged. Keep their byte boundaries reversible in both directions.
// Never split a changed token or treat an insertion as a substitution.
fn context(a: &str, b: &str) -> (usize, usize) {
    fn shared(a: impl Iterator<Item = char>, b: impl Iterator<Item = char>) -> usize {
        let mut edge = 0;
        let mut bytes = 0;
        for (c, d) in a.zip(b) {
            if c != d {
                break;
            }
            bytes += c.len_utf8();
            if c.is_whitespace() {
                edge = bytes;
            }
        }
        edge
    }
    let prefix = shared(a.chars(), b.chars());
    let suffix = shared(a.chars().rev(), b.chars().rev());
    if prefix + suffix >= a.len().min(b.len()) {
        return (0, 0);
    }
    (prefix, suffix)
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
            let (prefix, suffix) = context(&span.edit.heard, &span.edit.likely);
            if at - source.start <= prefix {
                break;
            }
            let tail = source.end - at;
            return (tail <= suffix).then(|| target.end - tail);
        }
        (from, to) = (source.end, target.end);
    }
    Some(to + (at - from))
}

// A span unique on screen can repeat in the original after a different
// occurrence was edited. Extend only through unchanged words in this gap.
fn distinguish(raw: &str, part: Range<usize>, gap: Range<usize>) -> Option<Range<usize>> {
    if unique(raw, &raw[part.clone()]) {
        return Some(part);
    }
    let mut ends = raw[part.end..gap.end].char_indices().filter_map(|(i, c)| {
        let end = part.end + i + c.len_utf8();
        (c.is_alphanumeric() && !agent_tools::joins_excerpt(c, raw[end..].chars())).then_some(end)
    });
    let mut starts = raw[gap.start..part.start]
        .char_indices()
        .rev()
        .filter_map(|(i, c)| {
            let start = gap.start + i;
            (c.is_alphanumeric() && !agent_tools::joins_excerpt(c, raw[..start].chars().rev()))
                .then_some(start)
        });
    let mut range = part.clone();
    loop {
        let (start, end) = (starts.next(), ends.next());
        if start.is_none() && end.is_none() {
            return None;
        }
        // Prefer one-sided context, then try the full neighborhood.
        range.start = start.unwrap_or(range.start);
        range.end = end.unwrap_or(range.end);
        for candidate in [part.start..range.end, range.start..part.end, range.clone()] {
            if unique(raw, &raw[candidate.clone()]) {
                return Some(candidate);
            }
        }
    }
}

/// Compose a subsequent edit in display coordinates with earlier physical
/// spans. A revision touching an existing edit absorbs just that component.
pub(in crate::desktop) fn compose_edits(
    row: &TranscriptTurn,
    edit: &Correction,
    display: &str,
    combined: &mut Correction,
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
    let new_end = right - edit.heard.len() + edit.likely.len();
    let likely = display.get(left..new_end)?;
    let mut parts = spans[..first]
        .iter()
        .map(|s| s.edit.clone())
        .collect::<Vec<_>>();
    if raw != likely {
        let lo = spans[..first].last().map_or(0, |s| s.raw.end);
        let hi = spans[after..]
            .first()
            .map_or(row.raw_text.len(), |s| s.raw.start);
        // A tight gap may need the neighboring edits to locate it. Keep
        // those edits separate so their words cannot move between sources.
        let range = distinguish(&row.raw_text, a..b, lo..hi).unwrap_or(a..b);
        let from = translate(range.start, &spans, false)?;
        let to = translate(range.end, &spans, false)? - edit.heard.len() + edit.likely.len();
        parts.push(Correction {
            heard: row.raw_text.get(range)?.into(),
            likely: display.get(from..to)?.into(),
            ..edit.clone()
        });
    }
    parts.extend(spans[after..].iter().map(|s| s.edit.clone()));
    // Trimming shared context can leave just a repeated numeral. The
    // verified components still identify the original physical range.
    if !unique(&row.raw_text, &combined.heard) {
        let first = &parts.first()?.heard;
        let last = &parts.last()?.heard;
        let start = row.raw_text.find(first)?;
        let end = row.raw_text.rfind(last)? + last.len();
        let tail = row.raw_text.len() - end;
        let likely = display.get(start..display.len().checked_sub(tail)?)?;
        combined.heard = row.raw_text.get(start..end)?.into();
        combined.likely = likely.into();
    }
    Some(parts)
}

// Each alignment crosses this cut somewhere. Summing the cost on either
// side gives the best alignment through each possible position. All optimal
// alignments must agree on the requested position.
fn unique_cut(before: &str, after: &str, left: &str, right: &str) -> bool {
    use crate::desktop::conversation::prefix_distances;
    let mut other = left.chars().chain(right.chars()).collect::<Vec<_>>();
    let head = prefix_distances(&before.chars().collect::<Vec<_>>(), &other);
    other.reverse();
    let tail = prefix_distances(&after.chars().rev().collect::<Vec<_>>(), &other);
    let cut = left.chars().count();
    let cost = head[cut] + tail[other.len() - cut];
    head.iter()
        .zip(tail.iter().rev())
        .enumerate()
        .all(|(i, (a, b))| i == cut || a + b > cost)
}

// Compare the exact words touched by a quote, including context between
// two substitutions. A byte offset can shift even when the words did not.
fn shared_words(span: &Span<'_>, quote: Range<usize>) -> bool {
    let edit = span.edit;
    let start = quote.start.saturating_sub(span.shown.start);
    let end = quote.end.min(span.shown.end) - span.shown.start;
    let text = &edit.likely[start..end];
    let (Some(first), Some(last)) = (text.chars().next(), text.chars().next_back()) else {
        return false;
    };
    let whole = |left: &str, right: &str| {
        !agent_tools::joins_excerpt(first, left.chars().rev())
            && !agent_tools::joins_excerpt(last, right.chars())
    };
    let left = &edit.likely[..start];
    let right = &edit.likely[end..];
    if !whole(left, right) {
        return false;
    }
    edit.heard.match_indices(text).any(|(at, _)| {
        let before = &edit.heard[..at];
        let after = &edit.heard[at + text.len()..];
        // A quote crossing an edge must reach that edge in the original
        // too. Deleted words would otherwise break the contiguous excerpt.
        if (quote.start < span.shown.start && !before.is_empty())
            || (quote.end > span.shown.end && !after.is_empty())
        {
            return false;
        }
        // Word counts alone cannot locate a quote within a run without
        // spaces. Compare the attached text on both sides as well.
        let aligned = before.split_whitespace().count() == left.split_whitespace().count()
            && after.split_whitespace().count() == right.split_whitespace().count()
            && before.rsplit(char::is_whitespace).next() == left.rsplit(char::is_whitespace).next()
            && after.split(char::is_whitespace).next() == right.split(char::is_whitespace).next();
        if !whole(before, after) {
            return false;
        }
        if aligned {
            return true;
        }
        if !unique(&edit.heard, text) || !unique(&edit.likely, text) {
            return false;
        }
        // Even a shared prefix or suffix can stop inside a longer number
        // in a spaceless script. Check the attached letters at both ends.
        let preceding = |s: &str| s.chars().next_back().filter(|c| c.is_alphanumeric());
        let following = |s: &str| s.chars().next().filter(|c| c.is_alphanumeric());
        let (prev, next) = (preceding(left), following(right));
        if preceding(before) != prev || following(after) != next {
            return false;
        }
        before == left
            || after == right
            || (prev.is_some()
                && next.is_some()
                && edit.heard.chars().count() <= 600
                && edit.likely.chars().count() <= 600
                // Removing the excerpt prevents a long moved phrase from
                // dominating the alignment. Then require both ends to agree
                // in the complete readings too, even with repeated neighbors.
                && unique_cut(before, after, left, right)
                && unique_cut(left, right, before, after)
                && unique_cut(before, &edit.heard[at..], left, &edit.likely[start..])
                && unique_cut(&edit.heard[..at + text.len()], after, &edit.likely[..end], right))
    })
}

// A legacy correction may have matched overlapping copies. An insertion
// or deletion can replay identically at more than one of those positions.
// Only evidence outside every such placement is independent of the edit.
fn outside_legacy_edit(row: &TranscriptTurn, edit: &Correction, quote: &str) -> bool {
    let raw = &row.raw_text;
    let shown = &row.display_text;
    if !unique(raw, quote) || !unique(shown, quote) || edit.heard.trim().is_empty() {
        return false;
    }
    let mut placements = raw.char_indices().filter_map(|(at, _)| {
        let tail = raw[at..].strip_prefix(&edit.heard)?;
        let replacement = shown.strip_prefix(&raw[..at])?.strip_suffix(tail)?;
        (replacement == edit.likely).then_some(at..at + edit.heard.len())
    });
    let Some(first) = placements.next() else {
        return false;
    };
    let end = placements.next_back().map_or(first.end, |last| last.end);
    raw[..first.start].contains(quote) || raw[end..].contains(quote)
}

/// Check every occurrence, including overlapping copies within a numeral.
pub(in crate::desktop) fn answer_moved(row: &TranscriptTurn, quote: &str) -> bool {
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
    let Some(spans) = spans(row) else {
        return !outside_legacy_edit(row, edit, quote);
    };
    spans.iter().any(|span| {
        row.display_text
            .char_indices()
            .take_while(|(i, _)| *i < span.shown.end)
            .any(|(i, _)| {
                let end = i + quote.len();
                if end <= span.shown.start || !row.display_text[i..].starts_with(quote) {
                    return false;
                }
                !shared_words(span, i..end)
            })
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
