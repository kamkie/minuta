//! Rank complete model records against stable identities from the request snapshot.
use super::{
    assistant::{Hint, hint_from},
    conversation, hint_key,
    store::MeetingTopics,
};
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Clone, Default)]
pub(super) struct HintRun {
    pub reviewing: bool,
    pub qa: Option<(usize, String)>,
    pub timing: crate::diagnostics::HintTiming,
    pub prior: Vec<(usize, Hint)>,
    pub preview: Vec<usize>,
    pub preview_at: Option<u64>,
    pub source_changed: bool,
    // Keep the IDs even if a user action cancels a preview's pending retry.
    pub corrected_previews: HashSet<usize>,
    pub joined_sources: HashSet<u64>,
    pub preview_offset: usize,
    pub priority: String,
    pub invited: bool,
    pub commentary: bool,
    pub requested: bool,
    // A scheduled replacement still asks the model for a requested card,
    // but does not signal a new choice by the user.
    pub repair: bool,
    pub local_turns: Vec<u64>,
    pub dismissed_during: HashSet<String>,
    pub preview_requests: std::collections::HashMap<usize, Vec<u64>>,
    pub voice_handled: bool,
    pub qa_handled: bool,
    pub voice_request: Option<String>,
    pub direct: bool,
    pub explore: bool,
    pub skip_reply: bool,
    pub reword: bool,
    pub echoes: HashSet<String>,
    pub goal: String,
}
use super::hint_key as wording;
pub(super) fn spoken(text: &str) -> HashSet<String> {
    let tail = &text[text.ceil_char_boundary(text.len().saturating_sub(6000))..];
    tail.lines()
        .filter(|line| !crate::live::muted_line(line))
        .flat_map(|l| {
            l.split_once('·')
                .map_or(l, |(_, s)| s)
                .split_inclusive(['.', '!', '?'])
        })
        .filter(|s| !s.trim().is_empty())
        .map(wording)
        .collect()
}
fn same(x: &Hint, y: &Hint) -> bool {
    (!x.experiment.is_empty() && x.experiment == y.experiment)
        || wording(&x.text) == wording(&y.text)
        || x.topic == y.topic
            && (!x.topic.is_empty() || hint_key(&x.subject) == hint_key(&y.subject))
            && !x.intent.is_empty()
            && hint_key(&x.intent) == hint_key(&y.intent)
}
fn matches_card(x: &Hint, y: &Hint, requested: bool) -> bool {
    if requested {
        wording(&x.text) == wording(&y.text)
    } else {
        same(x, y)
    }
}
pub(super) fn same_topic(state: &MeetingTopics, x: &Hint, y: &Hint) -> bool {
    if !x.topic.is_empty() && !y.topic.is_empty() {
        return x.topic == y.topic;
    }
    let subject = |h: &Hint| {
        state
            .topics
            .iter()
            .find(|t| !h.topic.is_empty() && t.fields.get("id").is_some_and(|id| *id == h.topic))
            .map_or_else(|| hint_key(&h.subject), |t| hint_key(&t.title))
    };
    let key = subject(x);
    !key.is_empty() && key == subject(y)
}
pub(super) fn covered_gap(t: &super::store::Topic, intent: &str) -> bool {
    matches!(t.status, super::store::TopicStatus::Covered)
        && t.fields.get("manual") != Some(&Value::Bool(true))
        && !t
            .questions
            .iter()
            .any(|q| q.intent == intent && !q.pending())
}

pub(super) fn subject_open(state: &MeetingTopics, h: &Hint) -> bool {
    h.topic.is_empty()
        || state.topics.iter().any(|t| {
            t.fields.get("id").is_some_and(|id| *id == h.topic)
                && (conversation::open(t) || h.covered_follow_up && covered_gap(t, &h.intent))
        })
}
#[cfg(test)]
pub(super) fn records(raw: &str) -> Vec<Value> {
    if raw.trim() == "NOOP" {
        return vec![json!({"checks":[]})];
    }
    let valid =
        |v: &Value| v["checks"].is_array() || v["dismiss"].is_u64() || hint_from(v).is_some();
    let mut records: Vec<_> = raw
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .filter(valid)
        .collect();
    if records.is_empty()
        && let Ok(v) = serde_json::from_str::<Value>(raw)
        && valid(&v)
    {
        records.push(v);
    }
    records
}
pub(super) fn remember(state: &mut MeetingTopics, h: &mut Hint, ms: u64) {
    super::opportunities::record(state, h, ms, None, super::Stage::Live);
}

pub(super) fn remember_resolution(
    state: &mut MeetingTopics,
    h: &Hint,
    turn_id: u64,
    quote: &str,
    attempted: bool,
) {
    super::opportunities::resolve(state, h, turn_id, quote);
    if attempted && let Some(i) = h.record {
        state.memory["history"][i]["resolution"]["outcome"] = json!("tested_unknown");
    }
    if !state.memory.is_object() {
        state.memory = json!({});
    }
    let records = &mut state.memory["resolved_hints"];
    if !records.is_array() {
        *records = json!([]);
    }
    let items = records.as_array_mut().unwrap();
    items.retain(|v| v["text"] != h.text);
    items.push(
        json!({"text":h.text, "intent":h.intent, "experiment":h.experiment, "topic":h.topic,"subject":h.subject,
        "turn_id":turn_id,"quote":quote,"exact":true,"attempted":attempted}),
    );
    items.drain(..items.len().saturating_sub(12));
}

// A participant can answer one part while the model identifies a different gap
// on the same question. The shared intent alone cannot settle that gap.
pub(super) fn open_follow_up(state: &MeetingTopics, h: &Hint) -> bool {
    h.experiment.is_empty()
        && !h.intent.is_empty()
        && matches!(h.kind.as_str(), "ask" | "clarify" | "challenge")
        && state.topics.iter().any(|t| {
            t.fields.get("id").is_some_and(|id| *id == h.topic)
                && t.questions
                    .iter()
                    .any(|q| q.intent == h.intent && q.pending() && !q.gaps.is_empty())
        })
}

fn resolved(state: &MeetingTopics, h: &Hint) -> bool {
    state.memory["resolved_hints"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|item| {
            item["text"]
                .as_str()
                .is_some_and(|s| wording(s) == wording(&h.text))
                || !h.experiment.is_empty()
                    && item["experiment"] == h.experiment
                    && item["attempted"] != true
                || !h.intent.is_empty()
                    && item["topic"] == h.topic
                    && item["intent"] == h.intent
                    && super::opportunities::same_subject(h, &item["subject"])
                    && !open_follow_up(state, h)
        })
}

// Both model paths must identify the same suggestion and supply a direct resolution.
#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Resolution {
    Answered,
    Completed,
    Attempted,
    #[serde(rename = "tested_passed")]
    TestedPassed,
    #[serde(rename = "tested_failed")]
    TestedFailed,
    Rejected,
    Superseded,
}

pub(super) fn resolves(item: &Value, intent: &str) -> bool {
    (intent.is_empty() || item["intent"] == intent)
        && serde_json::from_value::<Resolution>(item["resolution"].clone()).is_ok()
        && item["reason"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 480)
}

impl HintRun {
    fn fresh_turn(&self, memory: &Value, id: u64) -> bool {
        self.local_turns.contains(&id) && memory["handled_requests"].get(id.to_string()).is_none()
    }

    #[cfg(test)]
    pub fn dismiss(
        &self,
        items: &[Value],
        sent: &[super::store::TranscriptTurn],
        current: &[super::store::TranscriptTurn],
        state: &mut MeetingTopics,
        live: &mut [Hint],
    ) {
        for item in items {
            let (Some(index), Some(turn), Some(quote)) = (
                item["dismiss"].as_u64(),
                item["turn_id"].as_u64(),
                item["quote"].as_str(),
            ) else {
                continue;
            };
            let Some((id, old)) = self.prior.get(index as usize) else {
                continue;
            };
            let Some(h) = live
                .iter_mut()
                .find(|h| h.hint_id == *id && !h.pinned && !h.hidden && h.text == old.text)
            else {
                continue;
            };
            let evidence = |row: &super::store::TranscriptTurn| {
                row.turn_id == turn && row.visible().contains(quote)
            };
            if resolves(item, &old.intent)
                && !quote.trim().is_empty()
                && quote.chars().count() <= 600
                && sent.iter().rev().take(3).any(evidence)
                && current.iter().any(evidence)
            {
                h.hidden = true;
                remember_resolution(state, h, turn, quote, item["resolution"] == "attempted");
            }
        }
    }

    fn target(&self, item: &Value, h: &Hint) -> Option<&(usize, Hint)> {
        if let Some(index) = item["update"].as_u64() {
            return self.prior.get(index as usize);
        }
        self.prior.iter().find(|(_, old)| same(old, h)).or_else(|| {
            self.prior.iter().find(|(_, old)| {
                (item["topic"] == h.topic || item["id"] == h.topic)
                    && !h.topic.is_empty()
                    && old.topic == h.topic
                    && (old.intent.is_empty() || h.intent.is_empty())
            })
        })
    }
    pub(super) fn skipped(&mut self, items: &[Value], reason: &'static str) {
        self.timing.proposed = items.len();
        self.timing.decisions = items
            .iter()
            .enumerate()
            .map(|(i, item)| crate::diagnostics::HintDecision::new(i, item, reason))
            .collect();
    }
    fn ranked(
        &mut self,
        items: &[Value],
        state: &MeetingTopics,
        live: &[Hint],
        partial: bool,
    ) -> Vec<(usize, Option<usize>, Hint, bool)> {
        let memory = &state.memory;
        let history = memory["history"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let recent = if self.reword || !self.priority.is_empty() {
            &[][..]
        } else {
            &history[history.len().saturating_sub(60)..]
        };
        let silent = !self.invited
            && matches!(
                memory["phase"].as_str(),
                Some("listening" | "waiting" | "tangent")
            );
        let mut proposals = vec![];
        let mut decisions = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            decisions.push(crate::diagnostics::HintDecision::new(
                i,
                item,
                "invalid_candidate",
            ));
            let decision = &mut decisions[i];
            let Some(mut h) = hint_from(item) else {
                continue;
            };
            if self.dismissed_during.contains(&wording(&h.text)) {
                decision.reason = "dismissed_during_reply";
                continue;
            }
            // A dictated card can be word-for-word identical to a whole transcript turn.
            let question = self
                .qa
                .as_ref()
                .filter(|(index, _)| item["qa"].as_u64() == Some(*index as u64));
            let turn_id = item["request_turn_id"].as_u64();
            let requested_card = item["requested"] == true
                && (self.explore && question.is_some()
                    || turn_id.is_some_and(|id| self.fresh_turn(memory, id))
                    || turn_id.is_none() && self.voice_request.is_some());
            super::opportunities::link_subject(state, &mut h);
            if let Some((index, topic)) = question {
                if h.topic.is_empty() && !requested_card {
                    h.topic = topic.clone();
                }
                if requested_card || topic.is_empty() || h.topic == *topic {
                    h.qa = Some(*index);
                }
            }
            decision.topic(&h.topic);
            if !self.requested
                && !requested_card
                && h.kind != "reply"
                && h.kind != "revisit"
                && resolved(state, &h)
            {
                decision.reason = "already_resolved";
                continue;
            }
            if !requested_card && (self.skip_reply || self.commentary) && h.kind == "reply" {
                decision.reason = if self.skip_reply {
                    "reply_suppressed"
                } else {
                    "commentary_reply"
                };
                continue;
            }
            // The same reply can close an attempt and ask for its result.
            let target = if requested_card {
                self.prior.iter().find(|(id, old)| {
                    matches_card(old, &h, true)
                        && live.iter().any(|now| {
                            now.hint_id == *id
                                && now.text == old.text
                                && (!now.hidden
                                    || now.remaining.is_zero()
                                        && now
                                            .record
                                            .and_then(|i| history.get(i))
                                            .and_then(super::opportunities::stage)
                                            == Some(super::opportunities::Stage::Unaddressed))
                        })
                })
            } else {
                self.target(item, &h).filter(|(_, old)| {
                    old.intent == h.intent
                        || old.experiment.is_empty()
                        || old.experiment != h.experiment
                        || !resolved(state, old)
                })
            };
            if !requested_card && item["update"].is_number() && target.is_none() {
                decision.reason = "unknown_update";
                continue;
            }
            if let Some((index, old)) = target {
                decision.history = old.record;
                if !old.experiment.is_empty()
                    && (old.experiment == h.experiment || h.intent == old.intent)
                {
                    h.experiment.clone_from(&old.experiment);
                    h.topic.clone_from(&old.topic);
                    h.intent.clone_from(&old.intent);
                    h.qa = h.qa.or(old.qa);
                }
                if h.subject.is_empty() {
                    h.subject.clone_from(&old.subject);
                }
                if !requested_card
                    && !old.topic.is_empty()
                    && !h.topic.is_empty()
                    && old.topic != h.topic
                {
                    decision.reason = "update_topic_mismatch";
                    continue;
                }
                if h.qa.is_some() && !old.intent.is_empty() {
                    h.intent = old.intent.clone();
                }
                if partial {
                    decision.reason = "preview_update";
                    continue;
                }
                let Some(now) = live.iter().find(|v| v.hint_id == *index) else {
                    decision.reason = "update_missing";
                    continue;
                };
                // A timer can run out while the model is revising a visible card.
                // Keep the new evidence and the existing history chain in that case.
                decision.expired_during_update = now.hidden
                    && now.remaining.is_zero()
                    && now
                        .record
                        .and_then(|i| history.get(i))
                        .and_then(super::opportunities::stage)
                        == Some(super::opportunities::Stage::Unaddressed);
                let revision = wording(&h.text) != wording(&now.text)
                    && (self.reword
                        || item["development"]
                            .as_str()
                            .is_some_and(|s| !s.trim().is_empty()));
                let fresh_revision = decision.expired_during_update && (requested_card || revision);
                if now.pinned || now.hidden && !fresh_revision || now.text != old.text {
                    decision.reason = if now.pinned {
                        "update_pinned"
                    } else if now.hidden && !fresh_revision {
                        "update_hidden"
                    } else {
                        "update_changed"
                    };
                    continue;
                }
                if !self.requested
                    && !self.reword
                    && h.text != now.text
                    && !now.experiment.is_empty()
                    && now.experiment == h.experiment
                    && h.qa == now.qa
                {
                    if now.lifetime.saturating_sub(now.remaining).as_secs() < 8 {
                        decision.reason = "reading";
                        continue;
                    }
                    if item["development"]
                        .as_str()
                        .is_none_or(|s| s.trim().is_empty())
                    {
                        decision.reason = "same_experiment";
                        continue;
                    }
                }
                if h.topic.is_empty() {
                    h.topic = old.topic.clone();
                }
                if h.intent.is_empty() {
                    h.intent = old.intent.clone();
                }
                if item["ttl_s"].is_null() && item["importance"].is_null() {
                    h.lifetime = old.lifetime;
                    h.remaining = h.lifetime;
                }
            }
            decision.topic(&h.topic);
            let priority = !self.priority.is_empty() && self.priority == h.topic;
            if !self.priority.is_empty() && !priority {
                decision.reason = "other_priority";
                continue;
            }
            if silent && !priority && !requested_card {
                decision.reason = "quiet_phase";
                continue;
            }
            // Only a new or revised cue can outlive the transition to Covered.
            let topic = state
                .topics
                .iter()
                .find(|t| t.fields.get("id").is_some_and(|id| *id == h.topic));
            decision.topic_state = Some(match topic {
                None if h.topic.is_empty() => "subject",
                None => "missing",
                Some(t) if conversation::open(t) => "open",
                Some(t) if matches!(t.status, super::store::TopicStatus::Deferred) => "deferred",
                Some(t) if t.fields.get("manual") == Some(&Value::Bool(true)) => "manual_covered",
                Some(t) if covered_gap(t, &h.intent) => "covered",
                Some(_) => "answered",
            });
            h.covered_follow_up = topic.is_some_and(|t| covered_gap(t, &h.intent))
                && target.is_none_or(|(_, old)| {
                    old.covered_follow_up || wording(&old.text) != wording(&h.text)
                });
            if !subject_open(state, &h) {
                if !requested_card {
                    decision.reason = "topic_unavailable";
                    continue;
                }
                if h.subject.is_empty()
                    && let Some(topic) = topic
                {
                    h.subject.clone_from(&topic.title);
                }
                h.topic.clear();
                h.covered_follow_up = false;
                decision.topic(&h.topic);
            }
            if h.topic.is_empty()
                && target.is_none()
                && !matches!(
                    h.kind.as_str(),
                    "reply" | "suggest" | "challenge" | "remind"
                )
                && !(self.invited && matches!(h.kind.as_str(), "ask" | "clarify"))
            {
                decision.reason = "missing_topic";
                continue;
            }
            let key = wording(&h.text);
            if key.is_empty() {
                decision.reason = "empty_wording";
                continue;
            }
            if !requested_card
                && self.echoes.contains(&key)
                && !(self.requested
                    && !h.intent.is_empty()
                    && state.topics.iter().any(|t| {
                        t.fields.get("id").is_some_and(|id| *id == h.topic)
                            && t.questions
                                .iter()
                                .any(|q| q.pending() && q.intent == h.intent)
                    }))
            {
                decision.reason = "echo";
                continue;
            }
            // Honor a fresh request without undoing dismissal for automatic cues.
            if !requested_card
                && memory["dismissed"].as_array().is_some_and(|a| {
                    a.iter()
                        .any(|v| v.as_str().is_some_and(|s| wording(s) == key))
                })
            {
                decision.reason = "dismissed";
                continue;
            }
            if !requested_card
                && let Some(offset) = recent.iter().rev().position(|p| {
                    let stage = super::opportunities::stage(p);
                    if stage == Some(super::Stage::SourceChanged) {
                        return false;
                    }
                    let expired = stage == Some(super::Stage::Unaddressed);
                    p["text"].as_str().is_some_and(|s| {
                        wording(s) == key
                            && if expired {
                                !self.requested && !self.reword
                            } else {
                                !super::opportunities::waiting(p)
                                    && !self.prior.iter().any(|(_, v)| v.text == s)
                            }
                    })
                })
            {
                decision.reason =
                    if super::opportunities::stage(&history[history.len() - 1 - offset])
                        == Some(super::opportunities::Stage::Unaddressed)
                    {
                        "expired_wording"
                    } else {
                        "recent_wording"
                    };
                decision.history = Some(history.len() - 1 - offset);
                continue;
            }
            let index = target.map(|p| p.0);
            if let Some(other) = live.iter().find(|other| {
                let i = other.hint_id;
                Some(i) != index
                    && !other.hidden
                    && !self.preview.contains(&i)
                    && matches_card(other, &h, requested_card)
            }) {
                decision.reason = "visible_duplicate";
                decision.history = other.record;
                continue;
            }
            if let Some(previous) = self
                .preview
                .iter()
                .filter_map(|i| live.iter().find(|v| v.hint_id == *i))
                .find(|p| (p.hidden || p.pinned) && matches_card(p, &h, requested_card))
            {
                decision.reason = "preview_hidden_or_pinned";
                decision.history = previous.record;
                continue;
            }
            let rank = if priority {
                0
            } else if h.kind == "reply" {
                1
            } else {
                self.prior
                    .iter()
                    .position(|(_, old)| {
                        if h.topic.is_empty() {
                            old.kind == h.kind
                        } else {
                            old.topic == h.topic
                        }
                    })
                    .unwrap_or(self.prior.len())
                    + 2
            };
            proposals.push((rank, i, index, h, requested_card));
        }
        proposals.sort_by_key(|r| (!r.4, r.0));
        let mut selected = vec![];
        let mut replaced = HashSet::new();
        for (_, i, index, h, requested_card) in proposals {
            let decision = &mut decisions[i];
            if let Some((prior, _, _, _)) = selected
                .iter()
                .find(|(_, _, other, _)| matches_card(&h, other, requested_card))
            {
                decision.reason = "batch_duplicate";
                decision.related_candidate = Some(*prior);
                continue;
            }
            if let Some(index) = index
                && !replaced.insert(index)
            {
                decision.reason = "duplicate_update";
                continue;
            }
            decision.reason = if index.is_some() { "update" } else { "new" };
            selected.push((i, index, h, requested_card));
        }
        if !partial {
            self.timing.decisions = decisions;
        }
        selected
    }
    #[cfg(test)]
    pub fn preview(&mut self, raw: &str, state: &MeetingTopics, live: &mut Vec<Hint>) {
        self.preview_items(&records(raw), state, live, 0);
    }

    pub fn preview_items(
        &mut self,
        items: &[Value],
        state: &MeetingTopics,
        live: &mut Vec<Hint>,
        ms: u64,
    ) {
        self.preview_at = Some(ms);
        for (_, _, h, requested) in self.ranked(items, state, live, true) {
            // The streamed hints precede addressed. Publish a follow-up together
            // with retirement of the previous card on this topic.
            if live.iter().any(|old| {
                !old.hidden
                    && !old.pinned
                    && same_topic(state, old, &h)
                    && self.prior.iter().any(|(id, _)| *id == old.hint_id)
            }) {
                continue;
            }
            if live
                .iter()
                .any(|p| self.preview.contains(&p.hint_id) && matches_card(p, &h, requested))
            {
                continue;
            }
            self.timing.visible();
            self.timing.previewed += 1;
            self.preview.push(h.hint_id);
            if requested {
                let turns = items
                    .iter()
                    .filter(|item| {
                        item["requested"] == true
                            && item["text"]
                                .as_str()
                                .is_some_and(|text| wording(text) == wording(&h.text))
                    })
                    .filter_map(|item| item["request_turn_id"].as_u64())
                    .filter(|id| self.fresh_turn(&state.memory, *id))
                    .collect();
                self.preview_requests.insert(h.hint_id, turns);
            }
            live.push(h);
        }
    }

    fn answers_voice(&self, has_turn: bool, has_qa: bool) -> bool {
        // An older Q&A can inform a voice request without being its source.
        self.voice_request.is_some() && !has_turn && !(self.explore && has_qa)
    }

    pub fn voice_preview(&self, h: &Hint) -> bool {
        self.preview_requests
            .get(&h.hint_id)
            .is_some_and(|turns| self.answers_voice(!turns.is_empty(), h.qa.is_some()))
    }

    // A passive show in the same batch does not answer the voice request.
    // Pair each operation with its own receipt after the save succeeds.
    pub fn saved_voice_answer(&self, ops: &Value, results: &Value) -> bool {
        ops.as_array()
            .into_iter()
            .flatten()
            .zip(results.as_array().into_iter().flatten())
            .any(|(op, result)| {
                result["status"] == "ok"
                    && op["op"] == "show"
                    && op["requested"] == true
                    && self.answers_voice(op["request_turn_id"].is_u64(), op["qa"].is_u64())
            })
    }

    // A user action commits a preview even if the remaining stream fails.
    pub fn accept_preview(&mut self, h: &Hint, state: &mut MeetingTopics) {
        self.preview.retain(|i| *i != h.hint_id);
        self.voice_handled |= self.voice_preview(h);
        if let Some(turns) = self.preview_requests.remove(&h.hint_id) {
            self.qa_handled |= self.explore && h.qa.is_some();
            for id in turns {
                state.memory["handled_requests"][id.to_string()] = json!(true);
            }
        }
    }
    /// Outcome of cards shown one at a time through the agent tools.
    pub fn published(&self) -> &'static str {
        if self.timing.shown > 0 {
            "shown"
        } else if self.timing.proposed > 0 {
            "filtered"
        } else {
            "silent"
        }
    }
    pub fn discard(&self, live: &mut [Hint]) {
        for i in &self.preview {
            if let Some(h) = live.iter_mut().find(|v| v.hint_id == *i)
                && !h.pinned
                && !h.retiring
            {
                h.hidden = true;
            }
        }
    }
    #[cfg(test)]
    pub fn publish(
        &mut self,
        raw: &str,
        state: &mut MeetingTopics,
        live: &mut Vec<Hint>,
        ms: u64,
    ) -> &'static str {
        self.publish_items(&records(raw), state, live, ms)
    }
    pub fn publish_items(
        &mut self,
        items: &[Value],
        state: &mut MeetingTopics,
        live: &mut Vec<Hint>,
        ms: u64,
    ) -> &'static str {
        self.publish_batch(items, state, live, ms, true)
    }

    /// The agent checks each operation separately. Sibling previews remain
    /// eligible until the last operation in the update has been checked.
    pub fn publish_one(
        &mut self,
        item: &Value,
        state: &mut MeetingTopics,
        live: &mut Vec<Hint>,
        ms: u64,
    ) {
        self.publish_batch(std::slice::from_ref(item), state, live, ms, false);
    }

    fn publish_batch(
        &mut self,
        items: &[Value],
        state: &mut MeetingTopics,
        live: &mut Vec<Hint>,
        ms: u64,
        retire_previews: bool,
    ) -> &'static str {
        let selected = self.ranked(items, state, live, false);
        // Several requests can share one visible card and one history row.
        for (item, decision) in items.iter().zip(&self.timing.decisions) {
            if item["requested"] == true
                && decision.handled_request()
                && let Some(id) = item["request_turn_id"].as_u64()
                && self.local_turns.contains(&id)
            {
                state.memory["handled_requests"][id.to_string()] = json!(true);
            }
        }
        let outcome = if !selected.is_empty()
            || live
                .iter()
                .any(|h| h.pinned && !h.hidden && self.preview.contains(&h.hint_id))
        {
            "shown"
        } else if items.iter().any(|v| v["kind"].is_string()) {
            "filtered"
        } else {
            "silent"
        };
        self.timing.shown = selected.len();
        if retire_previews {
            self.discard(live);
        }
        if !selected.is_empty() {
            self.timing.visible();
        }
        for (candidate, target, mut h, requested_card) in selected {
            let decision = &mut self.timing.decisions[candidate];
            if let Some(id) = target {
                let Some(i) = live.iter().position(|v| v.hint_id == id) else {
                    continue;
                };
                if live[i].text != h.text || decision.expired_during_update {
                    super::opportunities::record(
                        state,
                        &mut h,
                        ms,
                        live[i].record,
                        super::Stage::Live,
                    );
                    decision.history = h.record;
                    let mut old = std::mem::replace(&mut live[i], h);
                    old.hidden = true;
                    live.push(old);
                } else {
                    decision.reason = "unchanged";
                    if !requested_card {
                        h.remaining = h.remaining.min(live[i].remaining);
                    }
                    h.hint_id = id;
                    h.record = live[i].record;
                    h.qa = h.qa.or(live[i].qa);
                    super::opportunities::change(state, &h, super::Stage::Live);
                    live[i] = h;
                }
            } else if let Some(p) = live
                .iter_mut()
                .find(|p| self.preview.contains(&p.hint_id) && p.text == h.text)
            {
                h.hint_id = p.hint_id;
                h.remaining = p.remaining.min(h.lifetime);
                *p = h;
                remember(state, p, self.preview_at.unwrap_or(ms));
                decision.history = p.record;
            } else {
                remember(state, &mut h, ms);
                decision.history = h.record;
                if let Some(draft) = live.iter_mut().find(|p| p.hidden && p.record == h.record) {
                    *draft = h;
                } else {
                    live.push(h);
                }
            }
        }
        outcome
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dismissal_after_preview_wins_over_the_pending_request() {
        let mut state = MeetingTopics::default();
        let mut live = vec![];
        let mut run = HintRun {
            local_turns: vec![3],
            ..Default::default()
        };
        let items =
            [json!({"kind":"suggest","requested":true,"request_turn_id":3,"text":"Ready to ship"})];
        run.preview_items(&items, &state, &mut live, 1);
        let key = wording(&live[0].text);
        run.dismissed_during.insert(key.clone());
        run.accept_preview(&live[0], &mut state);
        live[0].hidden = true;
        state.memory["dismissed"] = json!([key]);
        let mut retry = HintRun {
            local_turns: vec![3],
            ..Default::default()
        };
        assert_eq!(
            retry.publish_items(&items, &mut state, &mut live, 2),
            "filtered"
        );
        assert_eq!(
            run.publish_items(&items, &mut state, &mut live, 2),
            "filtered"
        );
        let mut later = HintRun {
            local_turns: vec![3, 4],
            ..Default::default()
        };
        assert_eq!(
            later.publish_items(&items, &mut state, &mut live, 3),
            "filtered"
        );
        assert!(live.iter().all(|h| h.hidden));
    }

    #[test]
    fn new_voice_request_preserves_an_earlier_dictation_dismissal() {
        let mut state = MeetingTopics {
            memory: json!({"handled_requests":{"3":true},"dismissed":["ready to ship"]}),
            ..Default::default()
        };
        let mut run = HintRun {
            voice_request: Some("Pricing".into()),
            local_turns: vec![3],
            ..Default::default()
        };
        let mut live = vec![];
        let items = [
            json!({"kind":"suggest","requested":true,"request_turn_id":3,"text":"Ready to ship"}),
            json!({"kind":"suggest","requested":true,"text":"Check pricing"}),
        ];
        run.preview_items(&items, &state, &mut live, 1);
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].text, "Check pricing");
        run.publish_items(&items, &mut state, &mut live, 2);
        assert_eq!(live.iter().filter(|h| !h.hidden).count(), 1);
    }

    #[test]
    fn pinned_dictation_leaves_a_separate_voice_request_pending_for_retry() {
        let mut state = MeetingTopics::default();
        let mut live = vec![];
        let mut run = HintRun {
            local_turns: vec![12],
            voice_request: Some("Pricing".into()),
            ..Default::default()
        };
        let items = [
            json!({"kind":"suggest","requested":true,"request_turn_id":12,"text":"Ready to ship"}),
            json!({"kind":"suggest","requested":true,"text":"Ask about pricing"}),
        ];
        run.preview_items(&items, &state, &mut live, 1);
        live[0].pinned = true;
        run.accept_preview(&live[0], &mut state);
        run.discard(&mut live);
        assert!(!run.voice_handled);
        assert!(live[1].hidden);
        assert_eq!(state.memory["handled_requests"]["12"], true);
    }

    #[test]
    fn stale_same_wording_does_not_take_credit_for_a_voice_preview() {
        let mut state = MeetingTopics {
            memory: json!({"handled_requests":{"7":true}}),
            ..Default::default()
        };
        let mut run = HintRun {
            voice_request: Some("Pricing".into()),
            local_turns: vec![7],
            ..Default::default()
        };
        let mut live = vec![];
        let items = [
            json!({"kind":"suggest","requested":true,"request_turn_id":7,"text":"Check pricing"}),
            json!({"kind":"suggest","requested":true,"text":"Check pricing"}),
        ];
        run.preview_items(&items, &state, &mut live, 1);
        assert_eq!(live.len(), 1);
        run.accept_preview(&live[0], &mut state);
        assert!(run.voice_handled);
    }

    #[test]
    fn dismissed_private_and_voice_previews_consume_the_retry() {
        for (voice, fresh, linked) in [
            (false, true, true),
            (true, false, false),
            (true, false, true),
            (true, true, true),
        ] {
            let mut state = MeetingTopics::default();
            let mut run = HintRun {
                voice_request: voice.then(|| "status".into()),
                explore: fresh,
                qa: linked.then(|| (0, String::new())),
                ..Default::default()
            };
            let mut live = vec![];
            let items = [json!({"kind":"suggest","requested":true,"qa":0,"text":"Ready to ship"})];
            run.preview_items(&items, &state, &mut live, 1);
            run.accept_preview(&live[0], &mut state);
            assert_eq!(run.voice_handled, voice && !fresh);
            assert_eq!(run.qa_handled, fresh);
        }
    }

    #[test]
    fn dictated_card_survives_commentary_echo_and_private_followup() {
        let mut state = MeetingTopics::default();
        let mut live = vec![];
        let mut run = HintRun {
            commentary: true,
            invited: true,
            echoes: spoken("[00:01] Ja · Show a hint saying\n[00:03] Ja · Ready to ship"),
            local_turns: vec![2],
            ..Default::default()
        };
        let mut card = json!({"kind":"reply","text":"Ready to ship","intent":"show-status"});
        let items = |v: &Value| vec![v.clone()];
        assert_eq!(
            run.publish_items(&items(&card), &mut state, &mut live, 1),
            "filtered"
        );
        card["requested"] = json!(true);
        card["request_turn_id"] = json!(2);
        run.preview_items(&items(&card), &state, &mut live, 2);
        assert_eq!(live.len(), 1);
        assert_eq!(
            run.publish_items(&items(&card), &mut state, &mut live, 3),
            "shown"
        );
        assert_eq!(live.iter().filter(|h| !h.hidden).count(), 1);
        let mut qa = HintRun {
            qa: Some((1, "earlier-question".into())),
            explore: true,
            commentary: true,
            ..Default::default()
        };
        live[0].hidden = true;
        super::super::opportunities::change(&mut state, &live[0], super::super::Stage::Unaddressed);
        let mut later = HintRun {
            local_turns: vec![2, 3],
            ..Default::default()
        };
        assert_eq!(
            later.publish_items(&items(&card), &mut state, &mut live, 4),
            "filtered"
        );
        assert!(live.iter().all(|h| h.hidden));
        card["request_turn_id"] = Value::Null;
        card["qa"] = json!(1);
        card["kind"] = json!("suggest");
        state.memory["dismissed"] = json!(["ready to ship"]);
        assert_eq!(
            later.publish_items(&items(&card), &mut state, &mut live, 4),
            "filtered"
        );
        assert_eq!(later.timing.decisions[0].reason, "dismissed");
        assert_eq!(
            qa.publish_items(&items(&card), &mut state, &mut live, 4),
            "shown"
        );
        let card = live.iter().find(|h| !h.hidden).unwrap();
        assert_eq!(card.qa, Some(1));
        assert!(card.topic.is_empty());
    }

    #[test]
    fn requested_card_keeps_the_subject_without_reopening_a_closed_topic() {
        let mut state: MeetingTopics = serde_json::from_value(json!({"topics":[
            {"id":"delivery","title":"Delivery","status":"covered","manual":true}
        ]}))
        .unwrap();
        let mut run = HintRun {
            local_turns: vec![4],
            ..Default::default()
        };
        let mut live = vec![];
        let items = [
            json!({"kind":"suggest","requested":true,"request_turn_id":4,"topic":"delivery","text":"Delivery confirmed"}),
        ];
        assert_eq!(run.publish_items(&items, &mut state, &mut live, 2), "shown");
        assert_eq!(live[0].subject, "Delivery");
        assert!(live[0].topic.is_empty());
        assert!(!conversation::open(&state.topics[0]));
    }

    #[test]
    fn subject_matches_a_followup_before_and_after_topic_creation() {
        let state: MeetingTopics = serde_json::from_value(json!({"topics":[
            {"id":"delivery","title":"Delivery","status":"open"}
        ]}))
        .unwrap();
        let mut old =
            hint_from(&json!({"kind":"suggest","subject":"delivery","text":"Check delivery."}))
                .unwrap();
        let mut next =
            hint_from(&json!({"kind":"suggest","subject":"Delivery!","text":"Check routing."}))
                .unwrap();
        assert!(same_topic(&state, &old, &next));
        next.subject.clear();
        next.topic = "delivery".into();
        assert!(same_topic(&state, &old, &next));
        old.subject.clear();
        assert!(!same_topic(&state, &old, &next));
        next.topic.clear();
        assert!(!same_topic(&state, &old, &next));
    }

    #[test]
    fn followup_appears_with_retirement_while_unrelated_cues_stream() {
        let mut state: MeetingTopics = serde_json::from_value(json!({"topics":[
            {"id":"delivery","title":"Delivery","status":"open"}
        ]}))
        .unwrap();
        let old = hint_from(&json!({"kind":"suggest","topic":"delivery","intent":"arrival","text":"Check delivery."})).unwrap();
        let mut run = HintRun {
            prior: vec![(old.hint_id, old.clone())],
            ..Default::default()
        };
        let mut live = vec![old];
        let items = [
            json!({"kind":"suggest","topic":"delivery","intent":"routing","text":"Check the destination."}),
            json!({"kind":"suggest","text":"Confirm the budget."}),
        ];
        run.preview_items(&items, &state, &mut live, 1);
        assert_eq!(live.len(), 2);
        assert_eq!(live[1].text, "Confirm the budget.");
        live[0].hidden = true;
        run.publish_items(&items, &mut state, &mut live, 2);
        assert_eq!(live.iter().filter(|h| !h.hidden).count(), 2);
        assert!(live.iter().any(|h| !h.hidden && h.intent == "routing"));
    }

    #[test]
    fn one_experiment_updates_across_topics_and_sources() {
        let old=hint_from(&json!({"kind":"suggest","topic":"t1","intent":"observe","experiment":"reload","text":"Check the log."})).unwrap();
        let other=hint_from(&json!({"kind":"suggest","topic":"t2","intent":"repeat","experiment":"reload","text":"Retry and inspect the log."})).unwrap();
        assert!(same(&old, &other));
        let mut state = MeetingTopics::default();
        remember_resolution(&mut state, &old, 9, "Retried.", true);
        assert!(resolved(&state, &old));
        assert!(!resolved(&state, &other));
        remember_resolution(&mut state, &old, 10, "Passed.", false);
        assert!(resolved(&state, &other));
        assert_eq!(
            super::super::assistant::snapshot(&other)["experiment"],
            "reload"
        );
        assert!(resolves(
            &json!({"intent":"observe","resolution":"attempted","reason":"Retried."}),
            "observe"
        ));
        assert!(!resolves(
            &json!({"intent":"repeat","resolution":"attempted","reason":"Retried."}),
            "observe"
        ));
    }

    #[test]
    fn distinct_intents_and_meta_feedback_do_not_retire_a_hint() {
        for (intent, id, other) in [
            ("dictionary-counter-labels", 133, "feedback"),
            ("transcript-correction-cost", 213, "cost-bar"),
        ] {
            let mut item = json!({"turn_id":id,"quote":"Exact quote","intent":other,"reason":"Related","resolution":"answered"});
            assert!(!resolves(&item, intent));
            item["intent"] = json!(intent);
            item["resolution"] = json!("feedback");
            assert!(!resolves(&item, intent));
            item["resolution"] = json!("completed");
            assert!(resolves(&item, intent));
        }
    }

    #[test]
    fn dismiss_requires_current_evidence_and_respects_pins() {
        let old = hint_from(&json!({"kind":"ask","text":"Which date?"})).unwrap();
        let mut live = vec![old.clone()];
        let mut state = MeetingTopics::default();
        let run = HintRun {
            prior: vec![(old.hint_id, old)],
            ..Default::default()
        };
        let items = records(
            r#"{"resolution":"answered","reason":"Direct answer","intent":"approver","dismiss":0,"turn_id":4,"quote":"Date, is irrelevant"}"#,
        );
        let rows = [super::super::store::TranscriptTurn::new(
            4,
            "The Date, is irrelevant.",
        )];
        for quote in ["", " ", "date is irrelevant", "Date is irrelevant", "Datum"] {
            run.dismiss(
                &[json!({"resolution":"answered","reason":"Direct answer","intent":"approver","dismiss":0,"turn_id":4,"quote":quote})],
                &rows,
                &rows,
                &mut state,
                &mut live,
            );
            assert!(!live[0].hidden);
        }
        run.dismiss(&items, &rows, &[], &mut state, &mut live);
        assert!(!live[0].hidden);
        live[0].pinned = true;
        run.dismiss(&items, &rows, &rows, &mut state, &mut live);
        assert!(!live[0].hidden);
        live[0].pinned = false;
        run.dismiss(&items, &rows, &rows, &mut state, &mut live);
        assert!(live[0].hidden);
        assert_eq!(state.memory["resolved_hints"][0]["turn_id"], 4);
    }

    #[test]
    fn commentary_uses_explicit_open_subject() {
        let mut state:MeetingTopics=serde_json::from_value(json!({"topics":[{"id":"audio","status":"open","title":"Speaker attribution","quote":"compare overlapping voices","question":{"speaker":"Ja"}}]})).unwrap();
        let mut live = vec![];
        let mut run = HintRun {
            invited: true,
            commentary: true,
            ..Default::default()
        };
        let raw = r#"{"kind":"suggest","topic":"audio","text":"Compare overlapping voices with separate tracks.","importance":"low","ttl_s":120}"#;
        run.preview(raw, &state, &mut live);
        assert_eq!(live.len(), 1);
        run.publish(raw, &mut state, &mut live, 12);
        assert_eq!(live[0].topic, "audio");
        assert_eq!(live[0].remaining.as_secs(), 30);
        live[0].intent = "compare".into();
        let mut separate = HintRun {
            prior: vec![(live[0].hint_id, live[0].clone())],
            ..Default::default()
        };
        separate.publish(
            r#"{"kind":"suggest","topic":"audio","intent":"latency","text":"Measure latency for overlapping voices."}"#,
            &mut state,
            &mut live,
            13,
        );
        assert_eq!(
            live.iter()
                .filter(|h| !h.hidden && h.topic == "audio")
                .count(),
            2
        );
        remember_resolution(&mut state, &live[0], 4, "already done", false);
        let mut next = vec![];
        HintRun::default().publish(
            r#"{"kind":"suggest","topic":"audio","intent":"compare","text":"Test overlapping voices again."}"#,
            &mut state,
            &mut next,
            14,
        );
        assert!(next.is_empty());
    }

    #[test]
    fn does_not_block_hints_by_wording_prefixes() {
        let mut state = MeetingTopics::default();
        let mut live = vec![];
        let mut run = HintRun {
            invited: true,
            ..Default::default()
        };
        let raw = r#"{"kind":"clarify","text":"Czy chcesz zanotować, że to działa?"}
{"kind":"clarify","text":"Would you like to note this?"}"#;
        run.publish(raw, &mut state, &mut live, 12);
        assert_eq!(live.len(), 2);
    }

    #[test]
    fn meeting_session_allows_specific_follow_up_to_revised_hint() {
        let mut state = MeetingTopics::default();
        state.topics.push(
            serde_json::from_value(json!({"id":"upload","title":"Upload","status":"open"}))
                .unwrap(),
        );
        let mut first = hint_from(
            &json!({"kind":"ask","topic":"upload","text":"What went wrong?","intent":"failure"}),
        )
        .unwrap();
        remember(&mut state, &mut first, 100);
        state.memory["history"][0]["state"] = json!("revised");
        let mut live = vec![];
        let mut run = HintRun {
            invited: true,
            ..Default::default()
        };
        let next = json!({"kind":"ask","topic":"upload","text":"How did sharing a variable break the third request?","intent":"failure"});
        assert_eq!(
            run.publish_items(&[next], &mut state, &mut live, 200),
            "shown"
        );
        assert_eq!(live.len(), 1);
    }

    #[test]
    fn answered_detail_leaves_room_for_the_next_gap_in_the_same_question() {
        let mut board = MeetingTopics {
            topics: vec![
                serde_json::from_value(json!({
                    "id":"network","title":"Network","status":"open","questions":[{
                        "intent":"failure","text":"What broke and why?","sources":[],
                        "state":"partial","known":"Timeout","gaps":["Cause"]
                    }]
                }))
                .unwrap(),
            ],
            ..Default::default()
        };
        let first =
            json!({"kind":"clarify","topic":"network","intent":"failure","text":"What failed?"});
        let next = json!({"text":"Why did it time out?","kind":"clarify","topic":"network","intent":"failure"});
        let mut old = hint_from(&first).unwrap();
        remember(&mut board, &mut old, 1000);
        remember_resolution(&mut board, &old, 4, "Timeout", false);
        let mut live = vec![];
        let mut run = HintRun::default();
        assert_eq!(
            run.publish_items(&[first], &mut board, &mut live, 2000),
            "filtered"
        );
        assert_eq!(run.timing.decisions[0].reason, "already_resolved");
        assert_eq!(
            run.publish_items(&[next], &mut board, &mut live, 3000),
            "shown"
        );
        assert_eq!(live[0].text, "Why did it time out?");
        board.topics[0].questions[0].gaps.clear();
        assert!(resolved(&board, &live[0]));
    }

    #[test]
    fn resolved_intents_survive_reopen_until_the_evidence_changes() {
        let mut state = MeetingTopics::default();
        let old =
            hint_from(&json!({"kind":"ask","text":"Who signs off?","intent":"approver"})).unwrap();
        remember_resolution(&mut state, &old, 1, "ada signs off", false);
        let mut loaded: MeetingTopics =
            serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();
        let mut run = HintRun {
            invited: true,
            ..Default::default()
        };
        let mut live = vec![];
        let again = r#"{"kind":"ask","text":"Who approves this?","intent":"approver"}"#;
        run.publish(again, &mut loaded, &mut live, 1);
        assert!(live.is_empty());
        let text = "[00:01] Ja · We still need approval.";
        conversation::reconcile_turns(
            &mut loaded,
            text,
            &crate::store::TranscriptTurn::legacy(text),
        );
        run.publish(again, &mut loaded, &mut live, 2);
        assert_eq!(live.len(), 1);
    }

    #[test]
    fn retired_preview_does_not_count_as_a_published_reply() {
        let mut run = HintRun::default();
        let mut state = MeetingTopics::default();
        let mut live = vec![];
        let raw = r#"{"kind":"reply","text":"Friday works"}"#;
        run.preview(raw, &state, &mut live);
        run.skip_reply = true;
        assert_eq!(run.publish(raw, &mut state, &mut live, 100), "filtered");
        assert!(live[0].hidden);
        assert_eq!((run.timing.previewed, run.timing.shown), (1, 0));
        assert!(run.timing.first_visible_ms.is_some());
    }

    #[test]
    fn streams_complete_records_once_and_keeps_interactive_changes() {
        assert_eq!(records("{\n  \"checks\": []\n}").len(), 1);
        let mut run = HintRun::default();
        let mut state = MeetingTopics::default();
        let mut live = vec![];
        let part = r#"{"kind":"reply","text":"First","ttl_s":205}
invalid
{"kind":"suggest","text":"Second"#;
        run.preview(part, &state, &mut live);
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].remaining.as_secs(), 120);
        live[0].pinned = true;
        let full = format!("{part}\"}}");
        run.preview(&full, &state, &mut live);
        assert_eq!(live.len(), 2);
        live[1].hidden = true;
        run.publish(&full, &mut state, &mut live, 100);
        assert_eq!(live.len(), 2);
        assert!(live[0].pinned && !live[0].hidden && live[1].hidden);
    }

    #[test]
    fn refresh_addresses_the_original_slot_and_skips_a_new_pin() {
        let mut old = hint_from(&json!({"kind":"ask","text":"Old","importance":"high"})).unwrap();
        let mut state = MeetingTopics::default();
        remember(&mut state, &mut old, 40);
        let mut live = vec![
            hint_from(&json!({"kind":"ask","text":"Old"})).unwrap(),
            old.clone(),
        ];
        live[0].hidden = true;
        let mut run = HintRun {
            prior: vec![(old.hint_id, old)],
            invited: true,
            ..Default::default()
        };
        let raw = r#"{"kind":"ask","text":"New","update":0}"#;
        live[1].pinned = true;
        run.publish(raw, &mut state, &mut live, 42);
        assert_eq!(live[1].text, "Old");
        live[1].pinned = false;
        run.publish(raw, &mut state, &mut live, 43);
        assert_eq!(live[1].text, "New");
        assert_eq!(live[1].remaining.as_secs(), 60);
        assert_eq!(state.memory["history"][1]["at"], 43);
        assert_eq!(run.timing.decisions[0].history, Some(1));
        assert_eq!(state.memory["history"][1]["previous"], 0);
    }

    #[test]
    fn requested_repeat_can_move_topics_while_visible_or_expiring() {
        for expired in [false, true] {
            let mut state: MeetingTopics = serde_json::from_value(json!({"topics":[
                {"id":"a","title":"Build","status":"open"},
                {"id":"b","title":"Release","status":"open"}
            ]}))
            .unwrap();
            let mut old =
                hint_from(&json!({"kind":"suggest","topic":"a","text":"Ready to ship"})).unwrap();
            remember(&mut state, &mut old, 0);
            let mut run = HintRun {
                local_turns: vec![7],
                prior: vec![(old.hint_id, old.clone())],
                ..Default::default()
            };
            old.remaining = std::time::Duration::from_secs(1);
            if expired {
                old.hidden = true;
                old.remaining = std::time::Duration::ZERO;
                super::super::opportunities::change(
                    &mut state,
                    &old,
                    super::super::Stage::Unaddressed,
                );
            }
            let mut live = vec![old];
            let item = json!({"kind":"suggest","topic":"b","text":"Ready to ship","requested":true,"request_turn_id":7});
            assert_eq!(
                run.publish_items(&[item], &mut state, &mut live, 45_000),
                "shown"
            );
            let shown = live.iter().filter(|h| !h.hidden).collect::<Vec<_>>();
            assert_eq!(shown.len(), 1);
            assert_eq!(shown[0].topic, "b");
            assert_eq!(shown[0].remaining, shown[0].lifetime);
            assert_eq!(state.memory["handled_requests"]["7"], true);
        }
    }

    #[test]
    fn a_retiring_card_cannot_swallow_two_requests_targeting_the_same_index() {
        let mut state = MeetingTopics::default();
        let old = hint_from(&json!({"kind":"suggest","text":"Build","intent":"status"})).unwrap();
        let mut run = HintRun {
            local_turns: vec![4, 5],
            prior: vec![(old.hint_id, old.clone())],
            ..Default::default()
        };
        let mut live = vec![old];
        live[0].hidden = true;
        let items=[(4,"Build"),(5,"Rollback")].map(|(id,text)|json!({"kind":"suggest","requested":true,"request_turn_id":id,"text":text,"intent":"status","update":0}));
        run.publish_items(&items, &mut state, &mut live, 12);
        assert_eq!(
            live.iter()
                .filter(|h| !h.hidden)
                .map(|h| h.text.as_str())
                .collect::<Vec<_>>(),
            ["Build", "Rollback"]
        );
        assert_eq!(state.memory["handled_requests"], json!({"4":true,"5":true}));
    }

    #[test]
    fn distinct_requested_wordings_on_one_subject_survive_pin_and_batch_deduplication() {
        let items = [(9, "March price"), (12, "Support included?")].map(|(id,text)|json!({
            "kind":"suggest","requested":true,"request_turn_id":id,"text":text,"intent":"price","subject":"Quote"
        }));
        let mut state = MeetingTopics::default();
        let mut live = vec![];
        let mut run = HintRun {
            local_turns: vec![9, 12],
            ..Default::default()
        };
        run.preview_items(&items, &state, &mut live, 1);
        assert_eq!(live.len(), 2);
        live[0].pinned = true;
        run.accept_preview(&live[0], &mut state);
        assert_eq!(state.memory["handled_requests"], json!({"9":true}));
        run.publish_items(&items, &mut state, &mut live, 2);
        assert_eq!(live.iter().filter(|h| !h.hidden).count(), 2);
        assert_eq!(live[1].text, "Support included?");
        assert_eq!(
            state.memory["handled_requests"],
            json!({"9":true,"12":true})
        );
    }

    #[test]
    fn duplicate_requests_are_consumed_when_one_card_is_published_or_pinned() {
        let items = [9, 12].map(|id|json!({"kind":"suggest","requested":true,"request_turn_id":id,"text":"Ready to ship"}));
        for pinned in [false, true] {
            let mut state = MeetingTopics::default();
            let mut live = vec![];
            let mut run = HintRun {
                local_turns: vec![9, 12],
                ..Default::default()
            };
            run.preview_items(&items, &state, &mut live, 1);
            assert_eq!(live.len(), 1);
            if pinned {
                live[0].pinned = true;
                run.preview.clear();
            }
            run.publish_items(&items, &mut state, &mut live, 2);
            assert_eq!(
                state.memory["handled_requests"],
                json!({"9":true,"12":true})
            );
            live[0].hidden = true;
            state.memory["dismissed"] = json!(["ready to ship"]);
            let mut later = HintRun {
                local_turns: vec![9, 12],
                ..Default::default()
            };
            assert_eq!(
                later.publish_items(&items, &mut state, &mut live, 3),
                "filtered"
            );
        }
    }

    #[test]
    fn successive_requests_for_one_visible_card_are_both_remembered() {
        let mut state = MeetingTopics::default();
        let mut live: Vec<Hint> = vec![];
        for id in [9, 12] {
            if let Some(card) = live.first_mut() {
                card.remaining = std::time::Duration::from_secs(1);
            }
            let mut run = HintRun {
                local_turns: vec![9, 12],
                prior: live.iter().map(|h| (h.hint_id, h.clone())).collect(),
                ..Default::default()
            };
            let mut items = vec![
                json!({"kind":"suggest","requested":true,"request_turn_id":id,"text":"Ready to ship"}),
            ];
            if id == 12 {
                items.insert(0, json!({"kind":"reply","text":"Ready to ship"}));
            }
            assert_eq!(
                run.publish_items(&items, &mut state, &mut live, id),
                "shown"
            );
        }
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].remaining, live[0].lifetime);
        assert_eq!(
            state.memory["handled_requests"],
            json!({"9":true,"12":true})
        );
    }

    #[test]
    fn new_request_renews_a_card_expiring_during_the_reply() {
        let mut state = MeetingTopics::default();
        let item = json!({"kind":"suggest","intent":"status","text":"Ready to ship","requested":true,"request_turn_id":9});
        let mut old = hint_from(&item).unwrap();
        remember(&mut state, &mut old, 0);
        let mut run = HintRun {
            local_turns: vec![9],
            prior: vec![(old.hint_id, old.clone())],
            ..Default::default()
        };
        old.hidden = true;
        old.remaining = std::time::Duration::ZERO;
        super::super::opportunities::change(&mut state, &old, super::super::Stage::Unaddressed);
        let mut live = vec![old];
        assert_eq!(
            run.publish_items(&[item], &mut state, &mut live, 60_000),
            "shown"
        );
        assert_eq!(live.iter().filter(|h| !h.hidden).count(), 1);
        assert!(!live[0].remaining.is_zero());
        assert_eq!(state.memory["handled_requests"]["9"], true);
    }

    #[test]
    fn expiry_during_revision_keeps_only_a_new_step_with_evidence() {
        let mut state = MeetingTopics::default();
        let mut old =
            hint_from(&json!({"kind":"ask","text":"Why integration tests?","intent":"tradeoff"}))
                .unwrap();
        remember(&mut state, &mut old, 0);
        let mut live = vec![old.clone()];
        let mut run = HintRun {
            prior: vec![(old.hint_id, old)],
            invited: true,
            ..Default::default()
        };
        live[0].hidden = true;
        let revision = r#"{"kind":"ask","text":"Which test survived a change?","intent":"tradeoff","update":0,"development":"Unit tests needed rewrites."}"#;
        use crate::desktop::{Stage, opportunities};
        opportunities::change(&mut state, &live[0], Stage::Unaddressed);
        assert_eq!(run.publish(revision, &mut state, &mut live, 1), "filtered");
        assert_eq!(run.timing.decisions[0].reason, "update_hidden");
        assert!(!run.timing.decisions[0].expired_during_update);
        live[0].remaining = std::time::Duration::ZERO;
        live[0].pinned = true;
        assert_eq!(run.publish(revision, &mut state, &mut live, 1), "filtered");
        assert_eq!(run.timing.decisions[0].reason, "update_pinned");
        live[0].pinned = false;
        live[0].text = "Another revision".into();
        assert_eq!(run.publish(revision, &mut state, &mut live, 1), "filtered");
        assert_eq!(run.timing.decisions[0].reason, "update_changed");
        live[0].text.clone_from(&run.prior[0].1.text);
        for stage in [Stage::Dismissed, Stage::Addressed, Stage::Revised] {
            opportunities::change(&mut state, &live[0], stage);
            assert_eq!(run.publish(revision, &mut state, &mut live, 2), "filtered");
        }
        opportunities::change(&mut state, &live[0], Stage::Unaddressed);
        for stale in [
            r#"{"kind":"ask","text":"Why integration tests!","update":0,"development":"More evidence"}"#,
            r#"{"kind":"ask","text":"Why these tests?","update":0}"#,
        ] {
            assert_eq!(run.publish(stale, &mut state, &mut live, 3), "filtered");
            assert_eq!(run.timing.decisions[0].reason, "update_hidden");
            assert!(run.timing.decisions[0].expired_during_update);
        }
        run.reword = true;
        let reword = [json!({"kind":"ask","text":"Why these tests?","update":0})];
        assert_eq!(run.ranked(&reword, &state, &live, false).len(), 1);
        run.reword = false;
        assert_eq!(run.publish(revision, &mut state, &mut live, 4), "shown");
        assert!(run.timing.decisions[0].expired_during_update);
        assert_eq!(live[0].text, "Which test survived a change?");
        assert!(!live[0].hidden && !live[0].remaining.is_zero());
        assert_eq!(state.memory["history"][1]["previous"], 0);
        assert_eq!(state.memory["history"][0]["state"], "revised");
    }

    #[test]
    fn expiry_keeps_late_answers_but_does_not_offer_the_same_card_again() {
        let mut state = MeetingTopics {
            memory: json!({"history":[{"id":"","text":"What changed?","state":"unaddressed","at":10}]}),
            ..Default::default()
        };
        let mut run = HintRun::default();
        let item = [json!({"kind":"suggest","intent":"details","text":"What changed?"})];
        assert_eq!(crate::desktop::opportunities::pending(&state).count(), 1);
        assert_eq!(crate::desktop::opportunities::drafts(&state).count(), 0);
        for partial in [true, false] {
            assert!(run.ranked(&item, &state, &[], partial).is_empty());
        }
        assert_eq!(run.timing.decisions[0].reason, "expired_wording");
        let fresh = [
            json!({"kind":"suggest","intent":"details","text":"Compare the old delay to the new one."}),
        ];
        assert_eq!(run.ranked(&fresh, &state, &[], false).len(), 1);
        run.requested = true;
        assert_eq!(run.ranked(&item, &state, &[], false).len(), 1);
        run.requested = false;
        state.memory["history"][0]["state"] = json!("pending");
        assert_eq!(run.ranked(&item, &state, &[], false).len(), 1);
    }

    #[test]
    fn fresh_gap_on_a_covered_topic_keeps_its_link_and_respects_manual_closure() {
        let mut state = MeetingTopics::default();
        let mut run = HintRun::default();
        let item = [
            json!({"kind":"ask","topic":"item-9","text":"How would you catch regressions before merging?","intent":"premerge"}),
        ];
        state.topics.push(
            serde_json::from_value(
                json!({"title":"Testing","id":"item-9","status":"covered","manual":false}),
            )
            .unwrap(),
        );
        for partial in [true, false] {
            assert_eq!(run.ranked(&item, &state, &[], partial)[0].2.topic, "item-9");
        }
        assert!(!conversation::open(&state.topics[0]));
        let earlier = hint_from(&item[0]).unwrap();
        assert!(!subject_open(&state, &earlier));
        let mut edit = item.clone();
        edit[0]["text"] = json!(earlier.text.to_uppercase());
        edit[0]["update"] = json!(0);
        run.prior.push((earlier.hint_id, earlier.clone()));
        assert!(run.ranked(&edit, &state, &[earlier], false).is_empty());
        assert_eq!(run.timing.decisions[0].reason, "topic_unavailable");
        run.prior.clear();
        let mut live = vec![];
        run.preview_items(&item, &state, &mut live, 10);
        run.publish_items(&item, &mut state, &mut live, 11);
        assert!(subject_open(&state, &live[0]));
        assert_eq!(state.memory["history"][0]["covered_follow_up"], true);
        crate::desktop::opportunities::change(
            &mut state,
            &live[0],
            crate::desktop::Stage::Unaddressed,
        );
        assert_eq!(crate::desktop::opportunities::pending(&state).count(), 1);
        assert_eq!(crate::desktop::opportunities::drafts(&state).count(), 0);
        state.topics[0].fields.insert("manual".into(), json!(true));
        assert_eq!(crate::desktop::opportunities::pending(&state).count(), 0);
        assert!(run.ranked(&item, &state, &[], false).is_empty());
        assert_eq!(run.timing.decisions[0].topic_state, Some("manual_covered"));
        state.topics[0].fields.insert("manual".into(), json!(false));
        state.topics[0].status = crate::store::TopicStatus::Deferred;
        assert!(run.ranked(&item, &state, &[], false).is_empty());
        state.topics.clear();
        assert!(run.ranked(&item, &state, &[], false).is_empty());
    }

    #[test]
    fn silence_and_spoken_conditions_are_successful_empty_results() {
        assert_eq!(records(" NOOP\n"), records(r#"{"checks":[]}"#));
        let mut run = HintRun {
            echoes: spoken("[00:01] Ja · Dopiero po testach.\n[00:02] Ada · Sprawdzę rano."),
            ..Default::default()
        };
        for words in ["Dopiero po testach!", "Sprawdzę rano"] {
            assert!(
                run.ranked(
                    &[json!({"kind":"reply","text":words})],
                    &MeetingTopics::default(),
                    &[],
                    false
                )
                .is_empty()
            );
        }
    }

    #[test]
    fn suppresses_echoes_duplicates_and_uninvited_interruptions() {
        let mut run = HintRun {
            echoes: spoken("[00:10] A · Could you please explain?"),
            ..Default::default()
        };
        let items = records(
            r#"{"kind":"ask","text":"Could you please explain?"}
{"kind":"reply","text":"Say yes","intent":"confirm"}
{"kind":"reply","text":"Say no","intent":"confirm"}
{"kind":"reply","text":"Seen"}
{"kind":"reply","text":"Dismissed!"}"#,
        );
        for phase in ["waiting", "listening", "tangent"] {
            let state = MeetingTopics {
                memory: json!({"phase":phase,"history":[{"text":"Seen"}],"dismissed":["dismissed"]}),
                ..Default::default()
            };
            run.invited = false;
            assert!(run.ranked(&items, &state, &[], false).is_empty());
            run.invited = true;
            let ranked = run.ranked(&items, &state, &[], false);
            assert_eq!(ranked.len(), 1);
            assert_eq!(ranked[0].2.text, "Say yes");
            assert_eq!(
                run.timing
                    .decisions
                    .iter()
                    .map(|d| d.reason)
                    .collect::<Vec<_>>(),
                [
                    "echo",
                    "new",
                    "batch_duplicate",
                    "recent_wording",
                    "dismissed"
                ]
            );
            assert_eq!(run.timing.decisions[2].related_candidate, Some(1));
            assert_eq!(run.timing.decisions[3].history, Some(0));
        }
    }
}
