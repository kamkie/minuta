//! Hint cards addressed by their row in the append-only hint history. Ranking,
//! dismissal and lifetime rules stay in hints::HintRun.
use super::{
    Hint, Ledger, Meeting, Op, Reject, Stage, Status, board, checked, fingerprint, hints, line,
    opportunities,
};
use crate::store::{MeetingTopics, TranscriptTurn};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Cue {
    Reply,
    Ask,
    Clarify,
    Revisit,
    Challenge,
    Suggest,
    Remind,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Importance {
    Low,
    Normal,
    High,
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Resolution {
    Answered,
    Completed,
    Attempted,
    TestedPassed,
    TestedFailed,
    Rejected,
    Superseded,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(super) enum HintOp {
    Show {
        kind: Cue,
        text: String,
        why: String,
        #[serde(default)]
        source_turn_ids: Vec<u64>,
        topic_id: Option<String>,
        subject: Option<String>,
        intent: String,
        requested: Option<bool>,
        request_turn_id: Option<u64>,
        qa: Option<u64>,
        importance: Option<Importance>,
        merge_targets: Option<Vec<String>>,
    },
    Resolve {
        hint_id: String,
        turn_id: u64,
        quote: String,
        resolution: Resolution,
    },
}

// Followed by the one-based row number in the hint history.
const ID_PREFIX: &str = "h-";

pub(super) fn address(record: usize) -> String {
    format!("{ID_PREFIX}{}", record + 1)
}

// A revised card continues in a later row. An older address leads to it.
fn record(state: &MeetingTopics, id: &str) -> Option<usize> {
    let rows = opportunities::history(state);
    let mut at = id
        .trim()
        .strip_prefix(ID_PREFIX)?
        .parse::<usize>()
        .ok()?
        .checked_sub(1)?;
    while opportunities::stage(rows.get(at)?) == Some(Stage::Revised) {
        match rows
            .iter()
            .enumerate()
            .skip(at + 1)
            .find(|(_, row)| row["previous"] == at)
        {
            Some((next, _)) => at = next,
            None => break,
        }
    }
    Some(at)
}

/// Visible cards first, then the bounded queue of expired and drafted ones.
pub(super) fn active(state: &MeetingTopics, hints: &[Hint]) -> Vec<Value> {
    let rows = opportunities::history(state);
    let entry = |at: usize, row: &Value, place: &str| {
        json!({"hint_id":address(at),"state":place,"kind":row["kind"],"text":row["text"],
            "intent":row["intent"],"topic_id":row["id"]})
    };
    let shown = hints
        .iter()
        .filter(|h| !h.hidden)
        .filter_map(|h| {
            let at = h.record?;
            Some((
                at,
                entry(
                    at,
                    rows.get(at)?,
                    if h.pinned { "pinned" } else { "visible" },
                ),
            ))
        })
        .collect::<Vec<_>>();
    let waiting = opportunities::pending(state)
        .take(12)
        .filter(|(at, _)| !shown.iter().any(|(n, _)| n == at))
        .map(|(at, row)| entry(at, row, "waiting"))
        .collect::<Vec<_>>();
    shown.into_iter().map(|(_, v)| v).chain(waiting).collect()
}

pub(super) fn items(state: &MeetingTopics, hints: &[Hint]) -> impl Iterator<Item = (String, u64)> {
    active(state, hints).into_iter().map(|row| {
        let id = row["hint_id"].as_str().unwrap_or_default().to_owned();
        (id, fingerprint(&row["text"]))
    })
}

fn show(m: &mut Meeting, item: Value, out: &mut super::Outcome) -> Op {
    let Some(run) = m.run.as_deref_mut() else {
        return Err(Reject::locked(
            "hints_off",
            "Hints are off for this update.",
        ));
    };
    let mut state = m.topics.clone();
    let mut live = m.hints.clone();
    let earlier = std::mem::take(&mut run.timing.decisions);
    let (proposed, shown) = (run.timing.proposed, run.timing.shown);
    run.publish_one(&item, &mut state, &mut live, m.ms);
    let decision = run.timing.decisions.pop();
    let count = run.timing.shown;
    run.timing.decisions = earlier;
    run.timing.proposed = proposed + 1;
    run.timing.shown = shown;
    let Some(mut decision) = decision else {
        return Err(Reject::invalid("invalid_candidate", ""));
    };
    decision.index = proposed;
    let (selected, reason, at) = (decision.selected(), decision.reason, decision.history);
    // Leave a card in place while the user is reading it.
    let mut displaced = false;
    if m.hold {
        for h in m.hints.iter().filter(|h| !h.hidden) {
            if !live
                .iter()
                .any(|n| n.hint_id == h.hint_id && !n.hidden && n.text == h.text)
            {
                displaced = true;
                out.blocked_hints.push(h.hint_id);
            }
        }
    }
    if displaced {
        decision.reason = "reading";
    }
    run.timing.decisions.push(decision);
    let id = at.map(address);
    if displaced {
        let mut reject = Reject::locked("user_reading", "Send the update with a later batch.");
        reject.hint_id = id;
        return Err(reject);
    }
    if !selected {
        // A pin can block the update during ranking, before any card
        // would be displaced. Keep the retry tied to that history row.
        if matches!(
            reason,
            "visible_duplicate" | "update_pinned" | "preview_hidden_or_pinned"
        ) && let Some(at) = at
            && let Some(old) = m
                .hints
                .iter()
                .find(|h| h.retiring && !h.hidden && h.record == Some(at))
        {
            out.blocked_hints.push(old.hint_id);
        }
        let status = match reason {
            "dismissed" => Status::Locked,
            "dismissed_during_reply" => Status::Locked,
            "update_pinned" => Status::Locked,
            _ => Status::Invalid,
        };
        let mut reject = Reject::new(status, reason, "");
        reject.hint_id = id;
        return Err(reject);
    }
    run.timing.shown = shown + count;
    let mut reply = json!({"hint_id":id});
    let mut queued = false;
    if let Some(at) = at
        && let Some(h) = live.iter_mut().find(|h| h.record == Some(at))
    {
        let fresh = !m
            .hints
            .iter()
            .any(|old| old.hint_id == h.hint_id && !old.hidden);
        // A rewording gets a new row. Carry the request through the
        // revision link without copying the command into history.
        let previous = opportunities::history(&state)[at]["previous"]
            .as_u64()
            .map(|n| n as usize);
        h.requested =
            m.hints.iter().any(|old| {
                old.requested && old.record.is_some_and(|i| i == at || Some(i) == previous)
            }) || if m.private_command {
                item["requested"] == true
            } else {
                run.requested
            };
        if m.hold && fresh {
            h.hidden = true;
            queued = true;
        }
        out.shown_hints.push(h.hint_id);
        run.preview.retain(|id| *id != h.hint_id);
        // Later calls in the same turn can revise or answer this card.
        run.prior.retain(|(id, _)| *id != h.hint_id);
        run.prior.push((h.hint_id, h.clone()));
        if let Some(previous) = previous {
            reply["replaced_hint_id"] = json!(address(previous));
        }
    }
    if queued {
        reply["queued"] = json!(true);
    }
    *m.topics = state;
    *m.hints = live;
    Ok(reply)
}

fn supported(row: &TranscriptTurn, quote: &str) -> bool {
    row.manual_edit
        .as_deref()
        .unwrap_or(row.evidence_text())
        .contains(quote)
}

fn check_sources(m: &Meeting, sources: &[u64]) -> Result<(), Reject> {
    let mut stale = false;
    for &id in sources {
        let Some((row, _)) = m
            .rows
            .iter()
            .zip(m.transcript.lines())
            .find(|(row, _)| row.turn_id == id)
            .filter(|(row, line)| !row.private_audio && !crate::live::muted_line(line))
        else {
            return Err(Reject::invalid("source_unavailable", ""));
        };
        // A join can empty a caption the current run already saw. Once
        // that run ends the hidden ID is invalid, even if cited again.
        if row.hidden()
            && !m
                .run
                .as_ref()
                .is_some_and(|run| run.joined_sources.contains(&id))
        {
            return Err(Reject::invalid("source_unavailable", ""));
        }
        if let Some(agent) = m.agent {
            stale |= !agent
                .hint_source_current(id, row.visible(), m.private_command)
                .ok_or_else(|| Reject::invalid("source_unavailable", ""))?;
        }
    }
    // An unavailable source takes precedence over a stale one in either order.
    if stale {
        return Err(Reject::new(
            Status::Stale,
            "source_changed",
            "Check the corrected captions.",
        ));
    }
    Ok(())
}

pub(super) fn apply(
    m: &mut Meeting,
    ledger: &Ledger,
    base: u64,
    op: HintOp,
    out: Option<&mut super::Outcome>,
) -> Op {
    match op {
        HintOp::Show {
            kind,
            text,
            why,
            mut source_turn_ids,
            topic_id,
            subject,
            intent,
            requested,
            request_turn_id,
            qa,
            importance,
            merge_targets,
        } => {
            if !m.recording {
                return Err(Reject::locked(
                    "recording_stopped",
                    "New hints need an active recording. Resolving existing ones still works.",
                ));
            }
            let topic = topic_id
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(|id| board::topic(m.topics, id).map(|i| super::topic_key(&m.topics.topics[i])))
                .transpose()?
                .unwrap_or_default();
            let mut item = json!({"kind":kind,"text":checked(&text, 600, "text")?,
                "why":checked(&why, 600, "why")?,"topic":topic,
                "subject":subject.unwrap_or_default(),"intent":line(&intent, 180, "intent")?,
                "requested":requested.unwrap_or(false),"request_turn_id":request_turn_id,"qa":qa});
            source_turn_ids.extend(request_turn_id);
            source_turn_ids.sort_unstable();
            source_turn_ids.dedup();
            item["source_turn_ids"] = json!(source_turn_ids);
            if let Err(error) = check_sources(m, &source_turn_ids) {
                if out.is_some()
                    && let Some(run) = m.run.as_deref_mut()
                {
                    // Report stale sources even when the user has already
                    // dealt with this preview. Only unresolved cards retry.
                    if error.status == Status::Stale {
                        let key = super::hint_key(&text);
                        run.source_changed |= !run.dismissed_during.contains(&key)
                            && !m
                                .hints
                                .iter()
                                .any(|h| h.pinned && !h.hidden && super::hint_key(&h.text) == key);
                    }
                    let timing = &mut run.timing;
                    timing.decisions.push(crate::diagnostics::HintDecision::new(
                        timing.proposed,
                        &item,
                        error.code,
                    ));
                    timing.proposed += 1;
                }
                return Err(error);
            }
            if let Some(level) = importance {
                item["importance"] = json!(level);
            }
            if let Some(targets) = merge_targets.filter(|v| !v.is_empty()) {
                let targets = targets
                    .iter()
                    .map(|id| {
                        board::topic(m.topics, id).map(|i| super::topic_key(&m.topics.topics[i]))
                    })
                    .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
                if targets.len() < 2 {
                    return Err(Reject::invalid(
                        "merge_targets",
                        "Name at least two current topics.",
                    ));
                }
                item["operation"] = json!("merge_topics");
                item["targets"] = json!(targets);
            }
            // An expired card can lose its source after the request (or a
            // steer) took its snapshot. Rank a valid new proposal on its
            // own, keeping a deliberate dismissal as a blocked update.
            if let Some(run) = m.run.as_deref_mut() {
                run.prior.retain(|(_, old)| {
                    !opportunities::outdated(m.topics, old)
                        || run.dismissed_during.contains(&super::hint_key(&old.text))
                });
            }
            if let Some(out) = out {
                show(m, item, out)
            } else {
                // A merge button acts on the board, which is still provisional.
                if item["operation"].is_null()
                    && let Some(run) = m.run.as_deref_mut()
                {
                    run.preview_items(&[item], m.topics, m.hints, m.ms);
                }
                Ok(Value::Null)
            }
        }
        HintOp::Resolve {
            hint_id,
            turn_id,
            quote,
            resolution,
        } => {
            let at =
                record(m.topics, &hint_id).ok_or_else(|| Reject::invalid("unknown_hint", ""))?;
            let id = address(at);
            let row = &opportunities::history(m.topics)[at];
            match opportunities::stage(row) {
                Some(Stage::Addressed) => {
                    return Ok(json!({"hint_id":id,"already_resolved":true}));
                }
                Some(Stage::Dismissed) => {
                    return Err(Reject::locked("dismissed", "The user dismissed this hint."));
                }
                _ => ledger.fresh(&id, base)?,
            }
            let mut hint = m
                .hints
                .iter()
                .find(|h| h.record == Some(at))
                .cloned()
                .or_else(|| super::hint_from(row))
                .ok_or_else(|| Reject::invalid("unknown_hint", ""))?;
            hint.record = Some(at);
            if hint.pinned {
                return Err(Reject::locked("pinned", "The user pinned this hint."));
            }
            let quote = quote.trim();
            let source = m
                .rows
                .iter()
                .position(|r| r.turn_id == turn_id)
                .ok_or_else(|| Reject::invalid("unknown_turn", ""))?;
            if m.transcript
                .lines()
                .nth(source)
                .is_none_or(crate::live::muted_line)
            {
                return Err(Reject::locked("muted_turn", ""));
            }
            if quote.is_empty() || quote.chars().count() > 600 || !supported(&m.rows[source], quote)
            {
                return Err(Reject::invalid(
                    "quote_not_found",
                    "Copy a contiguous substring of the turn's text field.",
                ));
            }
            hints::remember_resolution(
                m.topics,
                &hint,
                turn_id,
                quote,
                resolution == Resolution::Attempted,
            );
            m.topics.memory["history"][at]["resolution"]["kind"] = json!(resolution);
            if let Some(h) = m.hints.iter_mut().find(|h| h.record == Some(at)) {
                h.hidden = true;
            }
            Ok(json!({"hint_id":id}))
        }
    }
}
