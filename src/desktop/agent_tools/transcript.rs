//! Reversible wording corrections proposed by the agent. The recognized text
//! stays in raw_text, so evidence quotes survive every correction.
use super::{Meeting, Op, Reject, Status, conversation, fingerprint};
use crate::store::{Correction, TranscriptTurn};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(super) enum TranscriptOp {
    Correct {
        turn_id: u64,
        heard: String,
        likely: String,
        reason: String,
        confidence: f64,
        #[serde(default)]
        vocabulary: Option<bool>,
    },
    /// Reserved for the reversible speaker overlay. The payload is not
    /// inspected until that operation is enabled.
    Resegment {},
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
        label,
    ))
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
    next.correction = Some(Correction {
        vocabulary: false,
        heard: span(&old),
        likely: span(&new),
        reason: edit.reason.clone(),
        confidence: edit.confidence.min(earlier),
        source: "memory".into(),
    });
    next.display_text = display;
    next
}

pub(super) fn apply(m: &Meeting, rows: &mut [TranscriptTurn], op: TranscriptOp) -> Op {
    let TranscriptOp::Correct {
        turn_id,
        heard,
        likely,
        reason,
        confidence,
        vocabulary,
    } = op
    else {
        return Err(Reject::new(
            Status::Unsupported,
            "resegment_not_enabled",
            "Speaker boundaries cannot be changed yet.",
        ));
    };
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
    let first = row.correction.is_none();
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
    let next = if first {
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
    let text = next.display_text.clone();
    rows[at] = next;
    Ok(json!({"turn_id":turn_id,"text":text}) as Value)
}
