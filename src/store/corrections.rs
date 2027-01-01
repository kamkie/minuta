//! Physical byte ranges shared by citation projection and audio repair.
use super::Correction;
use std::ops::Range;

pub(crate) struct Span<'a> {
    pub raw: Range<usize>,
    pub shown: Range<usize>,
    pub edit: &'a Correction,
}

/// Replay every component and every unchanged gap. A repeated phrase can
/// have several local matches but only one that reproduces the whole line.
pub(crate) fn replay<'a>(raw: &str, shown: &str, edits: &'a [Correction]) -> Option<Vec<Span<'a>>> {
    let (mut original, mut display) = (0, 0);
    for edit in edits {
        if edit.heard.trim().is_empty() || edit.likely.trim().is_empty() {
            return None;
        }
        original += edit.heard.len();
        display += edit.likely.len();
    }
    let unchanged = raw.len().checked_sub(original)?;
    if shown.len().checked_sub(display)? != unchanged {
        return None;
    }

    // At a given edit, the total number of unchanged bytes consumed fixes
    // both offsets. Count suffix replays at each such cut, capped at two.
    // This also considers overlapping matches without backtracking.
    let (raw, shown) = (raw.as_bytes(), shown.as_bytes());
    let mut ways = vec![vec![0u8; unchanged + 1]; edits.len() + 1];
    ways[edits.len()][unchanged] = 1;
    for i in (0..=edits.len()).rev() {
        let edit = edits.get(i);
        if let Some(edit) = edit {
            original -= edit.heard.len();
            display -= edit.likely.len();
        }
        for gap in (0..=unchanged).rev() {
            let (a, b) = (original + gap, display + gap);
            if gap < unchanged && raw[a] == shown[b] {
                ways[i][gap] = ways[i][gap + 1];
            }
            if let Some(edit) = edit
                && raw[a..].starts_with(edit.heard.as_bytes())
                && shown[b..].starts_with(edit.likely.as_bytes())
            {
                ways[i][gap] = (ways[i][gap] + ways[i + 1][gap]).min(2);
            }
        }
    }
    if ways[0][0] != 1 {
        return None;
    }
    let mut spans = Vec::with_capacity(edits.len());
    let mut gap = 0;
    for (i, edit) in edits.iter().enumerate() {
        while ways[i + 1][gap] == 0
            || !raw[original..].starts_with(edit.heard.as_bytes())
            || !shown[display..].starts_with(edit.likely.as_bytes())
        {
            gap += 1;
            original += 1;
            display += 1;
        }
        let (a, b) = (original, display);
        original += edit.heard.len();
        display += edit.likely.len();
        spans.push(Span {
            raw: a..original,
            shown: b..display,
            edit,
        });
    }
    Some(spans)
}
