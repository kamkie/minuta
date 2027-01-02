//! Apply proposed changes only against the completed turns sent for analysis.
use super::{
    actions, hint_key,
    merge::sides,
    store::{AnswerState, Highlight, Kind, MeetingTopics, SpokenQuestion, Topic, TopicStatus},
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, ops::Range};

fn field(v: &Value, key: &str, limit: usize) -> String {
    v[key]
        .as_str()
        .unwrap_or_default()
        .trim()
        .chars()
        .take(limit)
        .collect()
}
pub(super) fn evidence(turn: &Value, quote: &str) -> Value {
    let mut proof = json!({"turn_id":turn["turn_id"],"quote":quote,"time":turn["time"],"speaker":turn["speaker"],"index":turn["index"]});
    place(&mut proof, &turn["joined"], quote);
    proof
}

/// Let evidence tell which captions the words of a join came from. Only for
/// applying changes. Models see the joined captions alone.
pub(super) fn trace_joins(turns: &mut [Value], rows: &[crate::store::TranscriptTurn]) {
    for (turn, row) in turns.iter_mut().zip(rows) {
        if let Some(join) = &row.resegment {
            turn["joined"] = rows
                .iter()
                .enumerate()
                .filter(|(_, r)| join.group.contains(&r.turn_id))
                .map(|(i, r)| json!([i, r.turn_id, r.display_text, r.visible()]))
                .collect();
        }
    }
}

/// Record where the words quoted from a joined caption were said. Evidence
/// from a caption of its own needs no record, also if that is joined later.
fn place(proof: &mut Value, joined: &Value, quote: &str) {
    let Some(rows) = joined.as_array() else {
        return;
    };
    let texts = |column: usize| {
        let texts = rows.iter().map(|r| r[column].as_str().unwrap_or_default());
        texts.collect::<Vec<_>>()
    };
    let Some(at) = rows.iter().position(|r| r[1] == proof["turn_id"]) else {
        return;
    };
    let (first, last) = super::agent_tools::quoted_from(&texts(2), &texts(3), at, quote);
    proof["said"] =
        json!({"ids":[rows[first][1], rows[last][1]],"at":[rows[first][0], rows[last][0]]});
}

/// The first and last positions at which cited words can have been said. One
/// piece of evidence follows another only if it is later either way.
pub(super) fn said(proof: &Value) -> Option<(u64, u64)> {
    let own = proof["index"].as_u64();
    let at = &proof["said"]["at"];
    at[0].as_u64().or(own).zip(at[1].as_u64().or(own))
}
pub(super) fn follows(later: &Value, earlier: &Value) -> bool {
    said(later)
        .zip(said(earlier))
        .is_some_and(|((first, _), (_, last))| first > last)
}
pub(super) fn new_id(topics: &[Topic], memory: &Value) -> String {
    let mut n = topics.len() + 1;
    loop {
        let id = format!("item-{n}");
        if !super::merge::reserved(memory, &id)
            && !topics
                .iter()
                .any(|t| t.fields.get("id").is_some_and(|s| *s == id))
        {
            return id;
        }
        n += 1;
    }
}
pub(super) fn open(topic: &Topic) -> bool {
    matches!(topic.status, TopicStatus::Open)
}
pub(super) fn removed(memory: &Value, title: &str) -> bool {
    let key = hint_key(title);
    memory["removed"]
        .as_array()
        .is_some_and(|list| list.iter().any(|s| *s == key))
}

pub(super) fn duplicates_note(text: &str, notes: &str) -> bool {
    let key = hint_key(text);
    notes.lines().any(|line| hint_key(line) == key)
}

#[derive(serde::Deserialize, serde::Serialize)]
struct SpokenNote {
    turn_id: u64,
    quote: String,
    text: String,
}

pub(super) fn verified_notes(memory: &Value) -> Value {
    let mut notes = memory["spoken_notes"].clone();
    if let Some(rows) = notes.as_array_mut() {
        rows.retain(|n| n["needs_review"] != true);
    }
    notes
}

fn merge_notes(memory: &mut Value, turns: &[Value], data: &Value) {
    for item in data["spoken_notes"].as_array().into_iter().flatten() {
        let Ok(note) = serde_json::from_value::<SpokenNote>(item.clone()) else {
            continue;
        };
        if note.text.trim().is_empty()
            || note.text.chars().count() > 1000
            || note.quote.trim().is_empty()
            || note.quote.chars().count() > 1000
            || !turns.iter().any(|t| {
                t["turn_id"] == note.turn_id
                    && t["speaker"] == "Ja"
                    && t["text"].as_str().is_some_and(|s| s.contains(&note.quote))
            })
        {
            continue;
        }
        if !memory["spoken_notes"].is_array() {
            memory["spoken_notes"] = json!([]);
        }
        let notes = memory["spoken_notes"].as_array_mut().unwrap();
        let prior = item["replaces_quote"].as_str();
        let matching = notes
            .iter()
            .position(|old| old["turn_id"] == note.turn_id && old["quote"] == note.quote);
        let pending = notes.iter().position(|old| {
            old["turn_id"] == note.turn_id
                && old["needs_review"] == true
                && prior.is_some_and(|quote| old["quote"] == quote)
        });
        if let Some(index) = pending.or(matching) {
            notes[index] = json!(note);
        } else {
            notes.push(json!(note));
        }
    }
}

pub(super) fn goal_dismissed(memory: &Value, goal: &str) -> bool {
    memory["dismissed_goals"]
        .as_array()
        .is_some_and(|list| list.iter().any(|g| g == goal))
}

// The model identifies the question and its component turns. Resolve its references
// against the same snapshot used for the containing board update.
fn answers_earlier_question(item: &Topic, change: &Value, turn: &Value) -> bool {
    let Some(end) = turn["index"].as_u64() else {
        return false;
    };
    let Some(intent) = change["intent"].as_str().filter(|v| !v.is_empty()) else {
        return false;
    };
    matches!(change["state"].as_str(), Some("negative" | "answered"))
        && item.questions.iter().any(|q| {
            q.intent == intent
                && q.sources
                    .iter()
                    .any(|s| s["index"].as_u64().is_some_and(|i| i < end))
        })
}

/// Compare transcript positions. Turn IDs survive edits and need not be
/// chronological after inserting a missed turn. A verified reading can also
/// revise what the same turn was taken to say.
fn supersedes(turn: &Value, quote: &str, previous: &Value) -> bool {
    let proof = evidence(turn, quote);
    follows(&proof, previous)
        || ((turn["audio_verified"] == true || turn["user_verified"] == true)
            && turn["turn_id"].is_u64()
            && previous["turn_id"] == turn["turn_id"]
            // Another caption's words are not a new reading of this one.
            && [&proof, previous].iter().all(|v| {
                said(v).is_some_and(|(first, last)| first == last && v["index"] == first)
            }))
}

fn answers_later_in_turn(item: &Topic, change: &Value, turn: &Value, answer: &str) -> bool {
    let Some(text) = turn["text"].as_str() else {
        return false;
    };
    let Some(intent) = change["intent"].as_str().filter(|s| !s.is_empty()) else {
        return false;
    };
    matches!(
        change["state"].as_str(),
        Some("partial" | "tentative" | "unknown" | "answered" | "negative" | "deferred")
    ) && item.questions.iter().any(|q| {
        q.intent == intent
            && q.sources.last().is_some_and(|s| {
                s["turn_id"] == turn["turn_id"]
                    && s["quote"].as_str().is_some_and(|asked| {
                        text.rsplit_once(asked)
                            .is_some_and(|(_, tail)| tail.contains(answer))
                    })
            })
    })
}

fn update_question(
    item: &mut Topic,
    change: &Value,
    proof: &Value,
    gaps: &[String],
    turns: &[Value],
    first: usize,
    later_in_turn: bool,
) -> bool {
    use AnswerState::*;
    let intent = field(change, "intent", 600);
    let status = match change["state"].as_str().unwrap_or("open") {
        "answered" => Answered,
        "negative" => Negative,
        "partial" => Partial,
        "tentative" => Tentative,
        "unknown" => Unknown,
        "deferred" => Deferred,
        _ => Open,
    };
    let end = proof["index"].as_u64().unwrap_or_default() as usize;
    let asked = change["asked"].as_u64().and_then(|i| turns.get(i as usize));
    let mut ids = Vec::new();
    // A bad optional source leaves the question unchanged. The containing change
    // already has independently checked evidence from a new turn.
    if let Some(list) = change["question_turn_ids"].as_array() {
        for v in list {
            let Some(id) = v.as_u64() else { return true };
            ids.push(id);
        }
    }
    let existing = item
        .questions
        .iter()
        .position(|q| !intent.is_empty() && q.intent == intent);
    if ids.is_empty() && existing.is_none() {
        if let Some(id) = asked.and_then(|t| t["turn_id"].as_u64()) {
            ids.push(id);
        }
        if change["kind"] == "question"
            && status == Open
            && let Some(id) = proof["turn_id"].as_u64()
            && !ids.contains(&id)
        {
            ids.push(id);
        }
    }
    let split = ids.iter().any(|id| proof["turn_id"] != *id);
    let mut sources = vec![];
    for id in ids {
        let Some((index, t)) = turns.iter().enumerate().find(|(_, t)| t["turn_id"] == id) else {
            return true;
        };
        let text = t["text"].as_str().unwrap_or_default();
        if index > end
            || text.trim().is_empty()
            || t["muted"] == true
            || (index < first.saturating_sub(3)
                && !item
                    .questions
                    .iter()
                    .any(|q| q.sources.iter().any(|s| s["turn_id"] == id)))
        {
            return true;
        }
        if status == Open && change["kind"] == "question" && index == end {
            let mut clause = proof.clone();
            if split {
                clause["continuation"] = json!(true);
            }
            sources.push(clause);
        } else {
            sources.push(evidence(t, text));
        }
    }
    let existing = existing.or_else(|| {
        item.questions.iter().position(|q| {
            (intent.is_empty()
                || q.sources
                    .first()
                    .is_some_and(|s| q.intent == format!("turn-{}", s["turn_id"])))
                && sources
                    .iter()
                    .any(|s| q.sources.iter().any(|t| s["turn_id"] == t["turn_id"]))
        })
    });
    // A topic-level answer has an unambiguous target only with one pending
    // question. The account of a replaced fact belongs to that fact.
    let (entry, earlier) = (
        field(change, "replaces_id", 64),
        field(change, "replaces", 480),
    );
    let replaces = item.related.iter().any(|h| {
        h.kind != Kind::Question
            && (!entry.is_empty() && h.entry_id == entry
                || !earlier.is_empty() && h.text == earlier)
    });
    let existing = existing.or_else(|| {
        if replaces
            || status == Open
            || !sources.is_empty()
            || !intent.is_empty()
            || !change["asked"].is_null()
        {
            return None;
        }
        let mut pending = item
            .questions
            .iter()
            .enumerate()
            .filter(|(_, q)| q.pending());
        let (index, question) = pending.next()?;
        let earlier = !question.sources.is_empty()
            && question
                .sources
                .iter()
                .all(|s| s["index"].as_u64().is_some_and(|i| i < end as u64));
        (earlier && pending.next().is_none()).then_some(index)
    });
    if existing.is_none() && sources.is_empty() {
        // Older topic-only changes still have no question identity.
        return true;
    }
    let mut text = field(change, "question_text", 600);
    if text.is_empty() && change["kind"] == "question" {
        text = field(change, "text", 600);
    }
    let mut q = if let Some(i) = existing {
        item.questions[i].clone()
    } else {
        SpokenQuestion {
            question_id: String::new(),
            intent: format!("turn-{}", sources[0]["turn_id"]),
            text: String::new(),
            sources: vec![],
            state: Open,
            known: String::new(),
            gaps: vec![],
            answer: None,
        }
    };
    if !intent.is_empty() {
        q.intent = intent;
    }
    // A later answer may repeat the question in the same turn. Keep its original sources.
    let readback = answers_earlier_question(item, change, proof);
    if status == Open
        && q.answer
            .as_ref()
            .is_some_and(|a| a["turn_id"] == proof["turn_id"])
    {
        return false;
    }
    // Only a question explicitly spanning multiple source IDs needs the
    // answering turn as a source. A paraphrased readback stands on its own.
    let continuation = later_in_turn
        && q.sources
            .last()
            .is_some_and(|last| last["continuation"] == true);
    if readback && !continuation {
        q.sources.retain(|s| s["turn_id"] != proof["turn_id"]);
        sources.retain(|s| s["turn_id"] != proof["turn_id"]);
    }
    for s in sources {
        if !q.sources.iter().any(|t| t["turn_id"] == s["turn_id"]) {
            q.sources.push(s);
        }
    }
    q.sources.sort_by_key(|s| s["index"].as_u64());
    if !text.is_empty() {
        q.text = text;
    }
    if q.text.is_empty() {
        q.text = q
            .sources
            .iter()
            .filter_map(|s| s["quote"].as_str())
            .collect::<Vec<_>>()
            .join(" ");
    }
    if status != Open {
        if q.sources.iter().any(|s| {
            s["index"]
                .as_u64()
                .is_some_and(|i| i as usize > end || (i as usize == end && !later_in_turn))
                && !follows(proof, s)
        }) {
            return false;
        }
        // Words from before the deferral cannot settle what was put off.
        if q.state == Deferred
            && status != Deferred
            && let Some(deferral) = &q.answer
            && !turns.get(end).is_some_and(|t| {
                supersedes(t, proof["quote"].as_str().unwrap_or_default(), deferral)
            })
        {
            return false;
        }
        q.answer = Some(proof.clone());
        q.known = field(change, "known", 600);
        q.gaps = gaps.to_vec();
        q.state = status;
    } else if existing.is_some() {
        if change["kind"] != "question" {
            return true;
        }
        if q.answer
            .as_ref()
            .is_some_and(|p| p["index"].as_u64().is_some_and(|i| end > i as usize))
        {
            q.answer = None;
            q.known.clear();
            q.gaps.clear();
            q.state = Open;
        }
    }
    if let Some(i) = existing {
        item.questions[i] = q;
    } else {
        item.questions.push(q);
    }
    true
}

/// Keep topic-level evidence in step with an atomic source revision. Shared
/// quotes still support other items and must stay in the timeline. `moved`
/// has the old words with the topics that cited them for the revised entry.
pub(super) fn revise_source(
    memory: &mut Value,
    item: &mut Topic,
    turn: &Value,
    moved: &[(String, sides::Holders)],
    replacement: Option<&str>,
    changed: bool,
) {
    let new = replacement.map(|quote| evidence(turn, quote));
    let before = item.status.clone();
    let revise = |item: &mut Topic, old: &Value, shared: bool| {
        if changed {
            item.fields.remove("summary");
        }
        for key in ["question", "asked", "evidence"] {
            let cites = |v: &Value| v["turn_id"] == old["turn_id"] && v["quote"] == old["quote"];
            if shared || !item.fields.get(key).is_some_and(cites) {
                continue;
            }
            if let Some(proof) = &new {
                item.fields.insert(key.into(), proof.clone());
            } else {
                item.fields.remove(key);
            }
            if key == "evidence" {
                item.quote = replacement.unwrap_or_default().into();
                if !changed {
                    continue;
                }
                item.detail.clear();
                item.fields.remove("intent");
                for field in ["known", "gaps"] {
                    item.fields.remove(field);
                }
            }
        }
    };
    let moved = moved.iter().map(|(quote, holders)| {
        let old = json!({"turn_id":turn["turn_id"],"quote":quote});
        let still = sides::citing(memory, item, &old);
        (old, [holders.clone(), still])
    });
    let moved = moved.collect::<Vec<_>>();
    for (old, [holders, still]) in &moved {
        revise(item, old, still.any());
        if let Some(rows) = item
            .fields
            .get_mut("timeline")
            .and_then(Value::as_array_mut)
        {
            sides::requote(memory, rows, holders, still, old, new.as_ref());
            rows.sort_by_key(|r| r["index"].as_u64());
        }
    }
    sync_questions(item);
    for (old, sets) in &moved {
        sides::each(memory, item, &before, sets, &mut |side, held| {
            if held[0] {
                revise(side, old, held[1]);
            }
        });
    }
}

/// Topics in which a later statement took the place of a fact. A summary
/// written before that hides the current fact on the card.
pub(super) fn replaced_facts(before: &[Topic], after: &[Topic]) -> BTreeSet<String> {
    let mut topics = BTreeSet::new();
    for topic in after {
        let id = super::board::topic_key(topic);
        let Some(prior) = before.iter().find(|t| super::board::topic_key(t) == id) else {
            continue;
        };
        let replaced = |h: &Highlight| match prior.related.iter().find(|o| o.entry_id == h.entry_id)
        {
            Some(old) => !h.restates(old),
            // Recorded and replaced in one update.
            None => !h.superseded.is_empty(),
        };
        if topic
            .related
            .iter()
            .any(|h| h.kind != Kind::Question && replaced(h))
        {
            topics.insert(id);
        }
    }
    topics
}

pub(super) fn sync_questions(item: &mut Topic) {
    if item.fields.get("manual") == Some(&Value::Bool(true)) {
        return;
    }
    if item.questions.iter().any(SpokenQuestion::pending) {
        item.status = TopicStatus::Open;
        let partial = item.questions.iter().any(|q| q.state != AnswerState::Open);
        item.fields.insert(
            "progress".into(),
            json!(if partial { "partial" } else { "open" }),
        );
    } else if matches!(item.status, TopicStatus::Covered)
        && item
            .questions
            .iter()
            .any(|q| q.state == AnswerState::Deferred)
    {
        // Answering one parked question leaves its siblings parked.
        item.status = TopicStatus::Deferred;
        item.fields.insert("progress".into(), json!(item.status));
    }
}

/// The question an action follows up, by permanent ID. The question has to be
/// deferred and asked by then. A revision keeps the link it already has.
fn link(
    memory: &mut Value,
    item: &mut Topic,
    change: &Value,
    turn: &Value,
    entry: &str,
    text: &str,
) -> String {
    let Some(at) = item
        .questions
        .iter()
        .position(|q| !q.intent.is_empty() && change["follow_up"] == q.intent)
    else {
        return String::new();
    };
    super::agent_tools::number(memory, item.questions[at..=at].iter_mut());
    let q = &item.questions[at];
    let kept = item
        .related
        .iter()
        .find(|h| {
            if entry.is_empty() {
                hint_key(&h.text) == hint_key(text)
            } else {
                h.entry_id == entry
            }
        })
        .map(|h| h.follow_up.as_str())
        .filter(|id| {
            // A merge may have folded the linked question into this one.
            std::iter::successors(Some(*id), |id| memory["question_aliases"][id].as_str())
                .take(32)
                .any(|id| id == q.question_id)
        });
    let quote = change["quote"].as_str().unwrap_or_default();
    let asked = q.sources.first().and_then(said);
    if let Some(id) = kept {
        id.to_owned()
    } else if q.state == AnswerState::Deferred
        && asked
            .zip(said(&evidence(turn, quote)))
            .is_some_and(|((asked, _), (_, now))| asked <= now)
    {
        q.question_id.clone()
    } else {
        String::new()
    }
}

/// Returns the topics whose summary an accepted change wrote.
pub(super) fn merge(
    state: &mut MeetingTopics,
    before: &[Topic],
    turns: &[Value],
    new: Range<usize>,
    data: &Value,
    notes: Option<&str>,
) -> Option<BTreeSet<String>> {
    // {} acknowledges this batch. A malformed delta must leave the cursor retryable.
    let fields = data.as_object()?;
    let mut recognized = fields.is_empty();
    for (name, value) in fields {
        let Some(property) = crate::notes::MEMORY_SCHEMA["properties"].get(name) else {
            continue;
        };
        let valid = if property["type"] == "array" {
            value.as_array()?.iter().all(Value::is_object)
        } else {
            value.is_string() || value.is_null()
        };
        if !valid {
            return None;
        }
        recognized = true;
    }
    if !recognized {
        return None;
    }
    sides::adopt(state);
    let changes = data["changes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let phase = data.get("phase").filter(|v| !v.is_null()).map_or_else(
        || {
            state.memory["phase"]
                .as_str()
                .unwrap_or("discussion")
                .to_owned()
        },
        |_| field(data, "phase", 24).to_lowercase(),
    );
    if !matches!(
        phase.as_str(),
        "discussion" | "tangent" | "listening" | "waiting" | "return"
    ) {
        return None;
    }
    if !state.memory.is_object() {
        state.memory = json!({});
    }
    let available = turns
        .get(new.start..new.end.min(turns.len()))
        .unwrap_or_default();
    crate::discovery::merge(&mut state.memory, available, data);
    merge_notes(&mut state.memory, available, data);
    let memory = &mut state.memory;
    memory["phase"] = json!(phase);
    let mut perspective_changed = false;
    for (key, limit) in [("focus", 600), ("role", 160), ("purpose", 400)] {
        let text = field(data, key, limit);
        if !text.is_empty() {
            perspective_changed |= key != "focus" && memory[key] != text;
            memory[key] = json!(text);
        }
    }
    let automatic = !state.goal.is_empty() && memory["auto_goal"] == state.goal;
    if automatic && perspective_changed {
        // A queued revision belongs to the previous role and purpose.
        memory["suggested_goal"] = Value::Null;
    }
    let suggestion = field(data, "suggested_goal", 600);
    if (state.goal.trim().is_empty() || automatic && perspective_changed)
        && !suggestion.is_empty()
        && suggestion != state.goal
        && !goal_dismissed(memory, &suggestion)
    {
        memory["suggested_goal"] = json!(suggestion);
    }
    if phase == "listening"
        && state.goal.trim().is_empty()
        && memory["purpose"].as_str().is_none_or(str::is_empty)
        && !turns.iter().take(new.end).any(|t| t["speaker"] == "Ja")
    {
        memory["purpose"] = memory["focus"].clone();
    }
    // Retire pending proposals from older archives. Memory now owns closure.
    memory.as_object_mut()?.remove("reviews");
    let mut proposals = vec![];
    let prior_len = state.topics.len();
    let mut updated = BTreeSet::new();
    let mut summarized = BTreeSet::new();
    let mut summaries = vec![];
    // A summary that changed while this reply was prepared is newer than it.
    let newer = state
        .topics
        .iter()
        .filter(|t| {
            let id = super::board::topic_key(t);
            before.iter().any(|old| {
                super::board::topic_key(old) == id
                    && old.fields.get("summary") != t.fields.get("summary")
            })
        })
        .map(super::board::topic_key)
        .collect::<BTreeSet<_>>();
    for change in changes {
        let turn = if let Some(id) = change["turn_id"].as_u64() {
            available.iter().find(|t| t["turn_id"] == id)
        } else {
            change["turn"]
                .as_u64()
                .map(|n| n as usize)
                .filter(|n| new.contains(n))
                .and_then(|i| turns.get(i))
        };
        let Some(turn) = turn else { continue };
        let quote = field(change, "quote", 600);
        if hint_key(&quote).is_empty() || !turn["text"].as_str().is_some_and(|s| s.contains(&quote))
        {
            continue;
        }
        let mut text = field(change, "text", 480);
        if text.is_empty() && change["kind"] == "question" {
            text = field(change, "question_text", 600);
        }
        let title = field(change, "title", 180);
        let title = if title.is_empty() {
            text.clone()
        } else {
            title
        };
        let key = hint_key(&title);
        let alias = super::merge::alias(memory, &key);
        let explicit = change["id"].as_str().filter(|s| !s.is_empty());
        let proposed = explicit.or(alias.as_deref());
        let id = proposed
            .map(|id| super::merge::destination(memory, id))
            .filter(|id| {
                !super::merge::reserved(memory, id)
                    || state
                        .topics
                        .iter()
                        .any(|t| super::board::topic_key(t) == *id)
            });
        if id.is_none()
            && proposed.is_some()
            && !state.topics.iter().any(|t| hint_key(&t.title) == key)
        {
            continue;
        }
        let matches = |t: &Topic| match id {
            Some(id) => t.fields.get("id").is_some_and(|v| *v == id),
            None => !key.is_empty() && hint_key(&t.title) == key,
        };
        let old = before.iter().find(|t| matches(t));
        let current = state.topics.iter().position(matches);
        let kind = serde_json::from_value::<Kind>(change["kind"].clone()).ok();
        let valid_fact_kind = change["kind"].is_null() || kind.is_some();
        let covered_fact = current.is_some_and(|i| {
            let item = &state.topics[i];
            matches!(item.status, TopicStatus::Covered)
                && item.fields.get("manual") == Some(&Value::Bool(false))
                && valid_fact_kind
                && !matches!(kind, Some(Kind::Question | Kind::Deferred))
                && change["state"] != "deferred"
        });
        // A later answer settles a question parked with its topic, unless the
        // user parked it.
        let parked = current.is_some_and(|i| {
            let item = &state.topics[i];
            matches!(item.status, TopicStatus::Deferred)
                && item.fields.get("manual") == Some(&Value::Bool(false))
                && valid_fact_kind
                && !matches!(kind, Some(Kind::Question | Kind::Deferred))
        });
        let revised_answer = (covered_fact || parked)
            && matches!(change["state"].as_str(), Some("answered" | "negative"))
            && current.is_some_and(|i| {
                state.topics[i].questions.iter().any(|q| {
                    change["intent"] == q.intent
                        && q.answer
                            .as_ref()
                            .is_some_and(|a| supersedes(turn, &quote, a))
                })
            });
        // People still commit to things after parking a topic, including to
        // follow up its question. Recording that leaves the question as it is.
        let commitment = kind == Some(Kind::Action)
            && !text.is_empty()
            && (parked && !revised_answer && change["state"] != "deferred"
                || current.is_some_and(|i| {
                    let item = &state.topics[i];
                    open(item)
                        && item.questions.iter().any(|q| {
                            q.state == AnswerState::Deferred && change["follow_up"] == q.intent
                        })
                }));
        let supplement = covered_fact && !revised_answer && !text.is_empty();
        // A user edit, deletion or a newly added manual topic wins over an in-flight reply.
        // Several facts in one delta can still use the same newly created title.
        if let Some(i) = current {
            // A quoted revision can stand alone, even when the accompanying
            // fact duplicates a personal note. Keep the stable topic ID.
            let item = &state.topics[i];
            let revised = field(change, "revised_title", 180);
            let revised_key = hint_key(&revised);
            if !revised_key.is_empty()
                && explicit.is_some_and(|id| {
                    item.fields.get("id").is_some_and(|v| *v == id)
                        && !super::merge::reserved(memory, id)
                })
                && old.is_some_and(|prior| {
                    prior.title == item.title
                        && prior.fields.get("manual") == item.fields.get("manual")
                        && prior.fields.get("automatic_title") == Some(&Value::Bool(true))
                })
                && item.fields.get("automatic_title") == Some(&Value::Bool(true))
                && item.fields.get("manual") != Some(&Value::Bool(true))
                && !removed(memory, &revised)
                && super::merge::alias(memory, &revised_key).is_none()
                && !state
                    .topics
                    .iter()
                    .any(|t| hint_key(&t.title) == revised_key)
            {
                state.topics[i].title = revised;
                updated.insert(i);
            }
            let item = &state.topics[i];
            let returning = supplement
                || revised_answer
                || commitment
                || change["kind"] == "question"
                    && item.fields.get("manual") != Some(&json!(true))
                    && (matches!(item.status, TopicStatus::Covered)
                        || matches!(item.status, TopicStatus::Deferred)
                            && item.fields.get("manual") == Some(&Value::Bool(false)));
            if (!open(item) && !returning)
                || (i < prior_len && old.is_none())
                || !updated.contains(&i)
                    && old.is_some_and(|prior| {
                        (!open(prior) && !returning)
                            || prior.title != item.title
                            || prior.fields.get("id") != item.fields.get("id")
                            || prior.fields.get("manual") != item.fields.get("manual")
                    })
            {
                continue;
            }
        } else if old.is_some() || id.is_some() || key.is_empty() || removed(memory, &title) {
            continue;
        }
        // A later fact may update the evidence and summary of an
        // automatically covered topic without changing its settled question.
        let resolution = if supplement || commitment {
            &Value::Null
        } else {
            change
        };
        let status = field(resolution, "state", 16);
        let resolved = match status.as_str() {
            "answered" | "negative" | "deferred" => true,
            "open" | "partial" | "tentative" | "unknown" => false,
            "" if !text.is_empty() => false,
            _ => continue,
        };
        let kind = if status == "deferred" {
            Kind::Deferred
        } else {
            kind.unwrap_or(Kind::Observation)
        };
        let gaps = resolution["gaps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|s| s.trim().chars().take(240).collect::<String>())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let known = field(resolution, "known", 600);
        let fact = valid_fact_kind
            && !hint_key(&text).is_empty()
            && notes.is_some_and(|manual| !duplicates_note(&text, manual))
            && !removed(memory, &text);
        if resolved && (known.is_empty() || !gaps.is_empty())
            || known.is_empty()
                && gaps.is_empty()
                && !fact
                && !(kind == Kind::Question && !text.is_empty())
            || status == "partial" && gaps.is_empty()
            || matches!(status.as_str(), "tentative" | "unknown") && known.is_empty()
        {
            continue;
        }
        let mut item = current.map(|i| state.topics[i].clone()).unwrap_or_else(|| {
            let mut fields = serde_json::Map::new();
            fields.insert("id".into(), json!(new_id(&state.topics, memory)));
            fields.insert("automatic_title".into(), json!(true));
            Topic {
                title,
                status: TopicStatus::Open,
                related: vec![],
                questions: vec![],
                detail: String::new(),
                quote: String::new(),
                fields,
            }
        });
        let readback = answers_earlier_question(&item, resolution, turn);
        let later_in_turn = answers_later_in_turn(&item, resolution, turn, &quote);
        if readback
            && item.questions.iter().any(|q| {
                change["intent"] == q.intent
                    && (hint_key(&q.text) == hint_key(&quote)
                        || q.sources.iter().any(|s| {
                            s["turn_id"] != turn["turn_id"]
                                && s["quote"]
                                    .as_str()
                                    .is_some_and(|earlier| hint_key(earlier) == hint_key(&quote))
                        }))
            })
        {
            continue;
        }
        let mut asked = None;
        if let Some(t) = resolution["asked"]
            .as_u64()
            .map(|n| n as usize)
            .filter(|&n| {
                n >= new.start.saturating_sub(3)
                    && n <= turn["index"].as_u64().unwrap_or_default() as usize
            })
            .and_then(|n| turns.get(n))
            .filter(|t| t["muted"] != true && !(readback && t["turn_id"] == turn["turn_id"]))
        {
            let q = evidence(t, t["text"].as_str().unwrap_or_default());
            item.fields.entry("question").or_insert(q.clone());
            item.fields.insert("asked".into(), q.clone());
            asked = Some(q);
        }
        if resolved
            && status != "deferred"
            && !readback
            && !later_in_turn
            && item.fields.get("asked").is_some_and(|q| {
                let same = if q["turn_id"].is_u64() {
                    q["turn_id"] == turn["turn_id"]
                } else {
                    q["index"].is_u64() && q["index"] == turn["index"]
                };
                same && (kind == Kind::Question
                    || q["quote"].as_str().is_some_and(|s| s.contains('?')))
            })
        {
            continue;
        }
        let intent = field(resolution, "intent", 600);
        if !intent.is_empty() {
            item.fields.insert("intent".into(), json!(intent));
        }
        let mut proof = evidence(turn, &quote);
        // Repeating an answer after a join does not blur where it was said,
        // whichever caption shows it now.
        if let Some((first, last)) = said(&proof).filter(|_| proof["said"].is_object())
            && let Some(known) = item
                .questions
                .iter()
                .filter(|q| change["intent"] == q.intent)
                .filter_map(|q| q.answer.as_ref())
                .find(|a| {
                    a["quote"]
                        .as_str()
                        .is_some_and(|s| hint_key(s) == hint_key(&quote))
                        && said(a).is_some_and(|(a, b)| first <= a && b <= last)
                })
        {
            proof["said"] = if known["said"].is_object() {
                known["said"].clone()
            } else {
                json!({"ids":[known["turn_id"], known["turn_id"]],"at":[known["index"], known["index"]]})
            };
        }
        let questions = json!(item.questions);
        if !update_question(
            &mut item,
            resolution,
            &proof,
            &gaps,
            turns,
            new.start,
            later_in_turn,
        ) {
            continue;
        }
        // A tentative name can support an identity-independent answer. Check
        // the staged question so a rejected link cannot close the topic.
        if revised_answer
            && !item
                .questions
                .iter()
                .any(|q| q.intent == change["intent"] && q.answer.as_ref() == Some(&proof))
        {
            continue;
        }
        if resolved
            && turn["speaker"].as_str().is_some_and(|s| s.ends_with("(?)"))
            && !(change["speaker_independent"] == true
                && matches!(status.as_str(), "answered" | "negative")
                && (later_in_turn || answers_earlier_question(&item, change, turn))
                && item
                    .questions
                    .iter()
                    .any(|q| q.intent == change["intent"] && q.answer.as_ref() == Some(&proof)))
        {
            continue;
        }
        // An invalid source can leave the question list unchanged. Keep a parked
        // topic intact before attaching evidence or queuing an opportunity.
        if matches!(item.status, TopicStatus::Deferred)
            && !resolved
            && !commitment
            && !item.questions.iter().any(SpokenQuestion::pending)
        {
            continue;
        }
        let summary = field(change, "summary", 600);
        let id = super::board::topic_key(&item);
        let summarizes = change["summary"].is_string() && !newer.contains(&id);
        let cleared = summarizes && summary.is_empty();
        if summarizes {
            summarized.insert(id);
            if summary.is_empty() {
                item.fields.remove("summary");
            } else {
                item.fields.insert("summary".into(), json!(summary));
            }
        }
        if !resolved && let Some(data) = resolution.get("opportunity") {
            let question = change["intent"]
                .as_str()
                .filter(|intent| item.questions.iter().any(|q| q.intent == *intent));
            proposals.push((
                super::board::topic_key(&item),
                data,
                proof.clone(),
                question,
            ));
        }
        // While topics are merged, a change belongs to those that hold its
        // question or fact.
        let id = super::board::topic_key(&item);
        let touched = item
            .questions
            .iter()
            .position(|q| {
                let known = questions.as_array().into_iter().flatten();
                !known.into_iter().any(|old| *old == json!(q))
            })
            .or_else(|| {
                item.questions
                    .iter()
                    .position(|q| !intent.is_empty() && q.intent == intent)
            });
        let concluded = current.is_none() || !known.is_empty() || !gaps.is_empty();
        let mut facts = sides::Holders::default();
        let mut replaced = sides::Holders::default();
        let mut reading = None;
        if fact && let Some(turn_id) = turn["turn_id"].as_u64() {
            let detail = |key| {
                if kind == Kind::Action {
                    field(change, key, 120)
                } else {
                    String::new()
                }
            };
            let revision = field(change, "replaces_id", 64);
            // Resolve the reference against the topic snapshot sent to the model.
            let entry_id = old
                .and_then(|t| {
                    t.related
                        .iter()
                        .find(|h| !revision.is_empty() && h.entry_id == revision)
                })
                .map(|h| h.entry_id.clone())
                .unwrap_or_default();
            let follow_up = if kind == Kind::Action {
                link(memory, &mut item, change, turn, &entry_id, &text)
            } else {
                String::new()
            };
            let (entry, old) = super::board::attach(
                &mut item,
                Highlight {
                    follow_up,
                    intent: if kind == Kind::Action {
                        change["intent"]
                            .as_str()
                            .or_else(|| change["opportunity"]["intent"].as_str())
                            .unwrap_or_default()
                            .chars()
                            .take(180)
                            .collect()
                    } else {
                        String::new()
                    },
                    subject: String::new(),
                    topic: String::new(),
                    entry_id,
                    replaces: field(change, "replaces", 480),
                    kind,
                    text,
                    turn_id,
                    quote: quote.clone(),
                    owner: detail("owner"),
                    deadline: detail("deadline"),
                    superseded: vec![],
                },
                proof.clone(),
            );
            if let Some(next) = item.related.iter().find(|h| h.entry_id == entry).cloned() {
                facts = sides::fact(memory, &id, old.as_ref().unwrap_or(&next));
                if let Some(old) = old {
                    // Each topic can cite its own words for a shared fact.
                    let quoted = sides::quoted(memory, &id, &old, &|_| true);
                    if next.kind != Kind::Question {
                        replaced = sides::replaced(memory, &id, &old, &next);
                    }
                    sides::revise(memory, &id, &old, &mut |copy| {
                        let mut next = next.clone();
                        next.entry_id.clone_from(&copy.entry_id);
                        // Each copy follows up its own topic's question.
                        if next.follow_up == old.follow_up {
                            next.follow_up.clone_from(&copy.follow_up);
                        }
                        copy.supersede(next);
                        true
                    });
                    reading = Some((old, next, quoted));
                }
            }
        }
        // Without a question the account is about the fact.
        let about = match touched {
            Some(at) => sides::question(memory, &id, &item.questions[at].question_id),
            None if concluded => facts.clone().or_own(),
            None => Default::default(),
        };
        let mut holders = about.clone();
        holders.add(facts.clone());
        let holders = holders.or_own();
        if cleared {
            replaced.add(holders.clone());
        }
        if summarizes {
            let summary = item.fields.get("summary").cloned();
            summaries.push((id.clone(), holders.clone(), summary));
        }
        let mut rows = match item.fields.remove("timeline") {
            Some(Value::Array(rows)) => rows,
            _ => vec![],
        };
        if rows.is_empty()
            && let Some(prior) = old.and_then(|t| t.fields.get("evidence"))
            && *prior != proof
        {
            rows.push(prior.clone());
        }
        sides::record(memory, &mut rows, &holders, &proof);
        for source in change["support"].as_array().into_iter().flatten().take(6) {
            let Some(quote) = source["quote"]
                .as_str()
                .filter(|q| !q.trim().is_empty() && q.len() <= 1200)
            else {
                continue;
            };
            if let Some(prior) = turns.iter().take(new.start).rev().take(12).find(|r| {
                r["turn_id"].is_u64()
                    && r["turn_id"] == source["turn_id"]
                    && r["muted"] != true
                    && r["text"].as_str().is_some_and(|s| s.contains(quote))
            }) {
                sides::support(memory, &mut rows, &holders, &evidence(prior, quote));
            }
        }
        rows.sort_by_key(|r| r["index"].as_u64());
        item.fields.insert("timeline".into(), json!(rows));
        item.fields.remove("standalone");
        // An additional observation cannot erase an outstanding question or its evidence.
        let conclude = |item: &mut Topic| {
            if concluded {
                item.fields.insert("kind".into(), json!(kind));
                item.fields.insert("evidence".into(), proof.clone());
                item.quote.clone_from(&quote);
                if !known.is_empty() {
                    item.fields.insert("known".into(), json!(known));
                }
                if !gaps.is_empty() || resolved || current.is_none() {
                    item.detail = if gaps.is_empty() {
                        known.clone()
                    } else {
                        gaps.join(" · ")
                    };
                    item.fields.insert("gaps".into(), json!(gaps));
                    item.fields.insert(
                        "progress".into(),
                        json!(if status.is_empty() { "open" } else { &status }),
                    );
                } else if !known.is_empty()
                    && item
                        .fields
                        .get("gaps")
                        .and_then(Value::as_array)
                        .is_none_or(Vec::is_empty)
                {
                    item.detail.clone_from(&known);
                }
            }
            // The agent closes a topic by itself, unless it waits for this. The
            // user can have parked one of the merged topics.
            if resolved
                && (open(item) || item.fields.get("manual") != Some(&json!(true)))
                && (change["keep_status"] != true || matches!(item.status, TopicStatus::Deferred))
            {
                item.fields.insert("manual".into(), json!(false));
                item.status = if status == "deferred" {
                    TopicStatus::Deferred
                } else {
                    TopicStatus::Covered
                };
            }
        };
        let before_status = item.status.clone();
        conclude(&mut item);
        sync_questions(&mut item);
        let mut sets = vec![about, facts, replaced];
        let count = sets.len();
        if let Some((_, _, quoted)) = &reading {
            sets.extend(quoted.iter().map(|(_, holders)| holders.clone()));
        }
        let newest = item.fields.get("summary").filter(|_| newer.contains(&id));
        sides::settle(memory, &item, &before_status, sets, &mut |side, held| {
            if held[0] {
                if let Some(q) = &asked {
                    side.fields.entry("question").or_insert(q.clone());
                    side.fields.insert("asked".into(), q.clone());
                }
                if !intent.is_empty() {
                    side.fields.insert("intent".into(), json!(intent));
                }
            }
            if let Some((old, next, quoted)) = &reading {
                for ((quote, _), _) in quoted.iter().zip(&held[count..]).filter(|(_, h)| **h) {
                    let mut old = old.clone();
                    old.quote.clone_from(quote);
                    // Its saved title still leads to the merged topic.
                    let title = side.title.clone();
                    super::board::follow(side, &old, next, proof.clone());
                    side.title = title;
                }
            }
            if held[0] {
                conclude(side);
                if change["keep_status"] == true {
                    side.fields.insert("progress".into(), json!(side.status));
                }
            }
            if held[2] && (newest.is_none() || side.fields.get("summary") != newest) {
                side.fields.remove("summary");
            }
        });
        if let Some(i) = current {
            // The first accepted change checked the in-flight snapshot.
            // Further changes see our own closure or reopening in this batch.
            updated.insert(i);
            state.topics[i] = item;
        } else {
            state.topics.push(item);
        }
    }
    // A summary of this reply also covers the facts that it replaces.
    for (topic, holders, summary) in summaries {
        sides::describe(memory, &topic, &holders, summary.as_ref());
    }
    for (topic, data, proof, question) in proposals {
        super::opportunities::propose(state, &topic, data, &proof, question);
    }
    super::tasks::apply(state, before, available, data);
    super::tasks::sync_follow_ups(state);
    super::merge::suggest(state, before, data);
    Some(summarized)
}

fn refresh(v: &mut Value, lines: &[&str], rows: &[crate::store::TranscriptTurn]) -> bool {
    let Some(quote) = v["quote"].as_str() else {
        return true;
    };
    let index = if let Some(id) = v["turn_id"].as_u64() {
        rows.iter().position(|row| row.turn_id == id)
    } else {
        v["index"].as_u64().map(|n| n as usize)
    };
    let Some(i) = index.filter(|&i| {
        rows.get(i)
            .is_some_and(|r| r.supports(quote) || r.visible().contains(quote))
            && lines.get(i).is_some_and(|l| {
                let (time, speaker, _) = actions::split_line(l);
                !crate::live::muted_line(l)
                    && v["time"] == time
                    && (v["speaker"] == "Ja") == (speaker == "Ja")
            })
    }) else {
        return false;
    };
    let mut matched = rows[i]
        .parts(lines[i])
        .iter()
        .filter(|p| p.text.contains(quote));
    let speaker = match (matched.next(), matched.next()) {
        (Some(part), None) => part.speaker.as_str(),
        _ => actions::split_line(lines[i]).1,
    };
    v["turn_id"] = json!(rows[i].turn_id);
    v["index"] = json!(i);
    v["speaker"] = json!(speaker);
    // Positions move with the transcript. Where the words came from does not,
    // whatever is joined or separated later.
    let at = |id: &Value| rows.iter().position(|r| *id == r.turn_id);
    let ids = &v["said"]["ids"];
    if let Some((first, last)) = at(&ids[0]).zip(at(&ids[1])) {
        v["said"]["at"] = json!([first, last]);
    }
    true
}

#[cfg(test)]
fn reconcile(state: &mut MeetingTopics, text: &str) {
    reconcile_turns(state, text, &crate::store::TranscriptTurn::legacy(text))
}

pub(super) fn reconcile_turns(
    state: &mut MeetingTopics,
    text: &str,
    rows: &[crate::store::TranscriptTurn],
) {
    sides::adopt(state);
    let muted: std::collections::BTreeSet<_> = rows
        .iter()
        .zip(text.lines())
        .filter(|(_, line)| crate::live::muted_line(line))
        .map(|(r, _)| r.turn_id)
        .collect();
    if let Some(results) = state
        .memory
        .get_mut("task_results")
        .and_then(Value::as_object_mut)
    {
        results.retain(|_, r| {
            r["manual"] == true
                || rows.iter().any(|turn| {
                    r["turn_id"] == turn.turn_id
                        && !muted.contains(&turn.turn_id)
                        && r["quote"].as_str().is_some_and(|q| turn.supports_result(q))
                })
        });
    }
    if let Some(notes) = state
        .memory
        .get_mut("spoken_notes")
        .and_then(Value::as_array_mut)
    {
        notes.retain(|note| {
            rows.iter().any(|r| {
                !muted.contains(&r.turn_id)
                    && note["turn_id"] == r.turn_id
                    && note["quote"].as_str().is_none_or(|q| r.supports_result(q))
            })
        });
    }
    if let Some(resolved) = state
        .memory
        .get_mut("resolved_hints")
        .and_then(Value::as_array_mut)
    {
        resolved.retain(|item| {
            rows.iter().rev().any(|r| {
                !muted.contains(&r.turn_id) && item["turn_id"] == r.turn_id
                    && item["quote"].as_str().is_some_and(|quote| {
                        let source = r.manual_edit.as_deref().unwrap_or(&r.raw_text);
                        !quote.trim().is_empty() && (r.supports_result(quote) || r.visible().contains(quote)
                            // Old archives stored a punctuation-free, normalized quote.
                            || (item["exact"]!=true && format!(" {} ",hint_key(source)).contains(&format!(" {quote} "))))
                    })
            })
        });
    }
    if let Some(history) = state
        .memory
        .get_mut("history")
        .and_then(Value::as_array_mut)
    {
        for item in history {
            let valid = |proof: &Value| {
                rows.iter().any(|r| {
                    !muted.contains(&r.turn_id)
                        && proof["turn_id"] == r.turn_id
                        && proof["quote"]
                            .as_str()
                            .is_some_and(|q| r.supports_result(q) || r.visible().contains(q))
                })
            };
            if item["resolution"].is_object() && !valid(&item["resolution"]) {
                super::opportunities::reopen(item);
            }
            if item["source"].is_object()
                && !valid(&item["source"])
                && super::opportunities::waiting(item)
            {
                item["state"] = json!(super::Stage::Dismissed);
            }
        }
    }
    state.highlights.retain(|h| {
        rows.iter().any(|r| {
            !muted.contains(&r.turn_id)
                && r.turn_id == h.turn_id
                && (r.supports(&h.quote) || r.visible().contains(&h.quote))
        })
    });
    let lines = text.lines().collect::<Vec<_>>();
    for topic in &mut state.topics {
        let id = super::board::topic_key(topic);
        let memory = &mut state.memory;
        // Merged topics whose saved summary no longer holds either.
        let mut stale = sides::Holders::default();
        let mut changed = false;
        let asked = |q: &mut SpokenQuestion| q.sources.iter_mut().all(|v| refresh(v, &lines, rows));
        let answered =
            |q: &mut SpokenQuestion| q.answer.as_mut().is_none_or(|v| refresh(v, &lines, rows));
        let settle = |q: &mut SpokenQuestion| {
            if !asked(q) {
                return false;
            }
            if !answered(q) {
                q.answer = None;
                q.known.clear();
                q.gaps.clear();
                q.state = AnswerState::Open;
            }
            // The user can edit away the words of an answer that stays in
            // history. Like any other outcome, it no longer completes a task.
            if let Some(proof) = q.answer.as_mut().and_then(Value::as_object_mut) {
                let stands = proof["quote"].as_str().is_some_and(|quote| {
                    rows.iter()
                        .any(|r| proof["turn_id"] == r.turn_id && r.supports_result(quote))
                });
                if stands {
                    proof.remove("superseded");
                } else {
                    proof.insert("superseded".into(), json!(true));
                }
            }
            true
        };
        // Each topic that asked the same has sources of its own.
        for q in std::mem::take(&mut topic.questions) {
            let lost = |q: &SpokenQuestion| {
                let mut q = q.clone();
                !asked(&mut q) || !answered(&mut q)
            };
            let lost = sides::askers(memory, &id, &q, &lost);
            changed |= lost.any();
            stale.add(lost);
            let asked = sides::revise_question(memory, &id, &q, &settle);
            topic.questions.extend(asked);
        }
        if changed {
            topic.fields.remove("summary");
        }
        let cited = |h: &Highlight| {
            rows.iter().any(|r| {
                !muted.contains(&r.turn_id)
                    && r.turn_id == h.turn_id
                    && (r.supports(&h.quote) || r.visible().contains(&h.quote))
            })
        };
        let mut withdrawn = false;
        for at in (0..topic.related.len()).rev() {
            topic.related[at].superseded.retain(cited);
            let before = topic.related[at].clone();
            let lost = sides::readings(memory, &id, &before);
            if lost.iter().all(cited) {
                continue;
            }
            let holders = sides::fact(memory, &id, &before);
            withdrawn |= sides::revise_entry(memory, topic, at, &holders, &|h| {
                h.superseded.retain(cited);
                cited(h) || h.withdraw(|h| h.stands(rows))
            });
            stale.add(holders);
        }
        if withdrawn {
            topic.fields.remove("summary");
        }
        if let Some(rows_history) = topic
            .fields
            .get_mut("timeline")
            .and_then(Value::as_array_mut)
        {
            let count = rows_history.len();
            rows_history.retain_mut(|v| {
                let kept = refresh(v, &lines, rows);
                if !kept {
                    stale.add(sides::listing(memory, &id, v));
                }
                kept
            });
            if count != rows_history.len() {
                topic.fields.remove("summary");
            }
        }
        let before = topic.status.clone();
        let review = |topic: &mut Topic| {
            let mut valid = true;
            for key in ["question", "asked", "evidence"] {
                if let Some(v) = topic.fields.get_mut(key)
                    && !refresh(v, &lines, rows)
                {
                    topic.fields.remove(key);
                    valid = false;
                }
            }
            if valid {
                return;
            }
            topic.fields.remove("summary");
            if topic.fields.get("manual") != Some(&Value::Bool(true)) {
                topic.status = TopicStatus::Open;
            }
            topic.detail.clear();
            topic.quote.clear();
            for key in ["known", "progress", "gaps", "evidence", "asked", "kind"] {
                topic.fields.remove(key);
            }
        };
        review(topic);
        sync_questions(topic);
        sides::retire(memory, topic, &before, stale, &review);
    }
    super::tasks::sync_follow_ups(state);
}

// A replacement may include words already outside its quoted span. Trim the
// overlap from the replacement only, leaving the original speech untouched.
fn trim_overlap(left: &str, heard: &str, likely: &str, right: &str) -> String {
    fn key(word: &str) -> Option<String> {
        let word = word.trim_matches(['.', ',', '?', '!', ':', ';']);
        (!word.is_empty()).then(|| word.to_lowercase())
    }
    fn tokens(s: &str) -> impl DoubleEndedIterator<Item = String> + '_ {
        s.split_whitespace().filter_map(key)
    }
    let words = likely.split_whitespace().collect::<Vec<_>>();
    let (indices, keys): (Vec<_>, Vec<_>) = words
        .iter()
        .enumerate()
        .filter_map(|(i, word)| key(word).map(|k| (i, k)))
        .unzip();
    let prefix = (1..keys.len())
        .rev()
        .find(|&n| {
            tokens(left)
                .rev()
                .take(n)
                .eq(keys[..n].iter().rev().cloned())
                && !tokens(heard).take(n).eq(keys[..n].iter().cloned())
        })
        .unwrap_or(0);
    let end = (1..keys.len())
        .find(|&i| {
            let n = keys.len() - i;
            tokens(right).take(n).eq(keys[i..].iter().cloned())
                && !tokens(heard)
                    .rev()
                    .take(n)
                    .eq(keys[i..].iter().rev().cloned())
        })
        .unwrap_or(keys.len());
    if prefix == 0 && end == keys.len() {
        return likely.to_owned();
    }
    // At equal length a repetition can be intentional. Leave the ambiguous
    // span as heard instead of shortening what the speaker said.
    if end <= prefix || end - prefix < tokens(heard).count() {
        return heard.to_owned();
    }
    let start_word = if prefix == 0 { 0 } else { indices[prefix] };
    let end_word = if end == keys.len() {
        words.len()
    } else {
        indices[end - 1] + 1
    };
    words[start_word..end_word].join(" ")
}

pub(super) fn corrections(
    data: &Value,
    sent: &[crate::store::TranscriptTurn],
) -> Vec<crate::store::TranscriptTurn> {
    let mut by_row =
        std::collections::BTreeMap::<usize, Vec<(Range<usize>, crate::store::Correction)>>::new();
    for candidate in data["corrections"].as_array().into_iter().flatten() {
        let Some(confidence) = candidate["confidence"]
            .as_f64()
            .filter(|n| (0.95..=1.).contains(n))
        else {
            continue;
        };
        let vocabulary = match candidate.get("vocabulary") {
            Some(Value::Bool(v)) => *v,
            None => false,
            _ => continue,
        };
        let heard = field(candidate, "heard", 120);
        let likely = field(candidate, "likely", 120);
        let reason = field(candidate, "reason", 300);
        if heard == likely
            || hint_key(&heard).is_empty()
            || hint_key(&likely).is_empty()
            || reason.is_empty()
            || likely.contains(['\n', '\r'])
            || likely.split_whitespace().count() > 6
        {
            continue;
        }
        let Some((index, row)) = sent.iter().enumerate().find(|(_, r)| {
            r.turn_id == candidate["turn_id"].as_u64().unwrap_or(0)
                && r.manual_edit.is_none()
                && r.resegment.is_none()
                && r.correction.is_none()
                && r.raw_text.matches(&heard).count() == 1
        }) else {
            continue;
        };
        let (left, right) = row.raw_text.split_once(&heard).unwrap();
        if left.ends_with(char::is_alphanumeric) || right.starts_with(char::is_alphanumeric) {
            continue;
        }
        let replacement = trim_overlap(left, &heard, &likely, right);
        let vocabulary = vocabulary && replacement == likely;
        let likely = replacement;
        if likely == heard || hint_key(&likely).is_empty() {
            continue;
        }
        let range = left.len()..left.len() + heard.len();
        let edits = by_row.entry(index).or_default();
        if edits
            .iter()
            .any(|(r, _)| r.start < range.end && range.start < r.end)
        {
            continue;
        }
        edits.push((
            range,
            crate::store::Correction {
                vocabulary,
                heard,
                likely,
                reason,
                confidence,
                source: "memory".into(),
            },
        ));
    }
    let mut updates = Vec::new();
    for (index, mut edits) in by_row {
        let mut next = sent[index].clone();
        next.display_text.clone_from(&next.raw_text);
        // All offsets refer to the unmodified transcript. Apply right to left,
        // then store one reversible change for the existing per-turn UI.
        edits.sort_by_key(|(r, _)| r.start);
        for (range, correction) in edits.iter().rev() {
            next.display_text
                .replace_range(range.clone(), &correction.likely);
        }
        let mut combined = edits[0].1.clone();
        if edits.len() > 1 {
            let start = edits[0].0.start;
            let tail = next.raw_text.len() - edits.last().unwrap().0.end;
            combined.heard = next.raw_text[start..next.raw_text.len() - tail].into();
            combined.likely = next.display_text[start..next.display_text.len() - tail].into();
            combined.vocabulary = false;
            next.correction_terms = edits
                .iter()
                .filter(|(_, c)| c.vocabulary)
                .map(|(_, c)| c.likely.clone())
                .collect();
            for (_, edit) in &edits[1..] {
                combined.confidence = combined.confidence.min(edit.confidence);
                combined.reason.push(' ');
                combined.reason.push_str(&edit.reason);
            }
            next.memory_edits = edits.into_iter().map(|(_, edit)| edit).collect();
        }
        next.correction = Some(combined);
        updates.push(next);
    }
    updates
}

// A clip can recover a name phonetically. Keep this final spelling edit
// separate from the audio reading used to validate quoted evidence.
pub(super) fn reference_spelling(
    data: &Value,
    row: &crate::store::TranscriptTurn,
) -> Option<crate::store::TranscriptTurn> {
    use crate::store::TranscriptTurn;
    if !row.short_reference() {
        return None;
    }
    let audio = TranscriptTurn::new(row.turn_id, row.visible());
    let proposal = corrections(data, &[audio]).pop()?;
    let mut edit = proposal.correction?;
    let edits = if proposal.memory_edits.is_empty() {
        std::slice::from_ref(&edit)
    } else {
        &proposal.memory_edits
    };
    if !edits
        .iter()
        .all(|change| close_spelling(&change.heard, &change.likely))
    {
        return None;
    }
    let mut next = row.clone();
    edit.heard = row.display_text.clone();
    edit.likely = proposal.display_text.clone();
    edit.vocabulary = false;
    edit.source = "reference_spelling".into();
    next.correction = Some(edit);
    next.display_text = proposal.display_text;
    Some(next)
}

fn close_spelling(heard: &str, likely: &str) -> bool {
    let mut old = heard.split_whitespace().collect::<Vec<_>>();
    let mut new = likely.split_whitespace().collect::<Vec<_>>();
    // Unchanged context must not increase the distance allowed for a name.
    while !old.is_empty() && old.last() == new.last() {
        old.pop();
        new.pop();
    }
    let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let (a, b) = (&old[start..], &new[start..]);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let (fused, split) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    // Match each input token to a nonempty group. An adjacent word cannot
    // lend letters to the spelling of a name across an existing space.
    let mut matched = vec![false; split.len() + 1];
    matched[0] = true;
    for (i, token) in fused.iter().enumerate() {
        let mut next = vec![false; matched.len()];
        let limit = split.len() - (fused.len() - i - 1);
        for start in i..limit {
            if matched[start] {
                for end in start + 1..=limit {
                    if !next[end] && close_letters(token, &split[start..end]) {
                        next[end] = true;
                    }
                }
            }
        }
        matched = next;
    }
    matched[split.len()]
}

fn prefix_distances(word: &[char], text: &[char]) -> Vec<usize> {
    let mut costs = (0..=text.len()).collect::<Vec<_>>();
    for (i, c) in word.iter().enumerate() {
        let mut diagonal = costs[0];
        costs[0] = i + 1;
        for (j, d) in text.iter().enumerate() {
            let cost = (diagonal + usize::from(c != d)).min(1 + costs[j].min(costs[j + 1]));
            diagonal = std::mem::replace(&mut costs[j + 1], cost);
        }
    }
    costs
}

fn close_letters(fused: &str, split: &[&str]) -> bool {
    if split == [fused] {
        return true;
    }
    if fused
        .chars()
        .chain(split.iter().flat_map(|s| s.chars()))
        .any(char::is_numeric)
    {
        return false;
    }
    let letters = |s: &str| {
        s.to_lowercase()
            .chars()
            .filter(|c| c.is_alphabetic())
            .collect::<Vec<_>>()
    };
    let a = letters(fused);
    if split.len() > a.len() {
        return false;
    }
    let words = split.iter().map(|s| letters(s)).collect::<Vec<_>>();
    if words.iter().any(Vec::is_empty) {
        return false;
    }
    let cost = |s: &[char]| prefix_distances(s, &a)[a.len()];
    let total = cost(&words.concat());
    if words.len() == 1 {
        return total * 2 <= a.len().max(words[0].len());
    }
    if total == 0 {
        return true;
    }
    // A proposed extra word must contribute evidence of its own.
    let mut offset = 0;
    for word in &words {
        let mut omitted = words.concat();
        omitted.drain(offset..offset + word.len());
        if cost(&omitted) <= total {
            return false;
        }
        offset += word.len();
    }
    // Among equally close alignments, accept one only if every word is
    // supported independently by the letters assigned to it.
    let mut best = vec![usize::MAX; a.len() + 1];
    best[0] = 0;
    for word in &words {
        let mut next = vec![usize::MAX; best.len()];
        for (start, &prior) in best.iter().enumerate().take(a.len()) {
            if prior <= total {
                for (width, d) in prefix_distances(word, &a[start..])
                    .into_iter()
                    .enumerate()
                    .skip(1)
                {
                    if d * 2 <= word.len().max(width) {
                        next[start + width] = next[start + width].min(prior + d);
                    }
                }
            }
        }
        best = next;
    }
    best[a.len()] == total
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spelling_after_audio_preserves_both_readings_and_excludes_manual_edits() {
        let mut row = crate::store::TranscriptTurn::new(1, "Mister");
        row.display_text = "Mr. Jon Smythe".into();
        row.correction = Some(crate::store::Correction {
            heard: "Mister".into(),
            likely: row.display_text.clone(),
            reason: "short_reference".into(),
            source: "repair".into(),
            confidence: 1.,
            vocabulary: false,
        });
        let data = |word: &str| json!({"corrections":[{"turn_id":1,"heard":"Jon","likely":word,"confidence":0.99,"vocabulary":false,"reason":"spelling"}]});
        let fixed = reference_spelling(&data("John"), &row).unwrap();
        assert_eq!(fixed.visible(), "Mr. John Smythe");
        assert_eq!(fixed.evidence_text(), "Mr. Jon Smythe");
        assert_eq!(fixed.raw_text, "Mister");
        let mut manual = fixed.clone();
        manual.manual_edit = Some("Dr. Lee".into());
        assert_eq!(manual.visible(), "Dr. Lee");
        assert!(manual.supports_result("Dr. Lee"));
        assert!(!manual.supports_result("Jon"));
        assert_eq!(manual.evidence_text(), "Mr. Jon Smythe");
        assert!(!close_spelling(
            "Here is the bishop Paul",
            "Here is the bishop Peter"
        ));
        assert!(!close_spelling("Mr. Jon Smythe", "Mr. Charles Smythe"));
        assert!(close_spelling(
            "4th century Jon Smythe",
            "4th century John Smythe"
        ));
        assert!(!close_spelling("Jon 4th", "John 5th"));
        assert!(!close_spelling("Jon Smythe Paul", "John Smythe Peter"));
        assert!(close_spelling("thebishop Jon", "the bishop John"));
        assert!(close_spelling("Rusterious", "Asterius"));
        assert!(!close_spelling("thebishop Paul", "the bishop Peter"));
        assert!(!close_spelling("the bishop Paul", "The bishop of Rome"));
        assert!(!close_spelling(
            "Mr.Jon Smythe Paul",
            "Mr. John Smythe Peter"
        ));
        assert!(!close_spelling("ArchbishopJohn", "Archbishop Peter"));
        assert!(!close_spelling("ArchbishopJohn", "Archbishop John Smith"));
        assert!(close_spelling("Mr.Jon 4th Smythe", "Mr. John 4th Smith"));
        assert!(close_spelling("MisterJon", "Mister John"));
        for (fused, extra) in [
            ("ArchbishopJohn", "Archbishop John Kahn"),
            ("thebishop Ed", "the bishop Pete"),
            ("Archbishop Pen", "Arch bishop Hopper"),
            ("Elizabeth", "Elizabeth Beth"),
            ("Archbishop", "Archbishop Hope"),
            ("Mr. Jon a than", "Mr. Jonathan Lee"),
            ("Lee ArchbishopJohnPaul", "Archbishop John Paul"),
            ("John Smith", "John in Smith"),
            ("David", "David Reid"),
            ("Elizabeth", "Elizabeth Roth"),
            ("4th", "4th th"),
        ] {
            assert!(!close_spelling(fused, extra));
            assert!(!close_spelling(extra, fused));
        }
        assert!(reference_spelling(&data("Elizabeth"), &row).is_none());
        assert!(reference_spelling(&data("Jon2"), &row).is_none());
        row.manual_edit = Some("Jon".into());
        assert!(reference_spelling(&data("John"), &row).is_none());
    }
    #[test]
    fn followup_connects_to_prior_quoted_evidence_in_time_order() {
        let turns = [
            json!({"turn_id":1,"index":0,"speaker":"Speaker 1 (?)","text":"Wait 30 minutes."}),
            json!({"turn_id":2,"index":1,"speaker":"Ja","text":"","muted":true}),
            json!({"turn_id":3,"index":2,"speaker":"Ja","text":"How long?"}),
        ];
        let mut board = MeetingTopics::default();
        merge(&mut board,&[],&turns,2..3,&json!({"phase":"discussion","changes":[
            {"kind":"observation","title":"Timing","text":"Duration","turn_id":3,"quote":"How long?",
             "support":[{"turn_id":1,"quote":"30 minutes"},{"turn_id":2,"quote":"private"},{"turn_id":1,"quote":"Wrong"}]}
        ]}),Some("")).unwrap();
        let history = board.topics[0].fields["timeline"].as_array().unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0]["turn_id"], 1);
        assert_eq!(history[1]["turn_id"], 3);
    }

    #[test]
    fn invalid_question_links_preserve_independently_quoted_legacy_updates() {
        let turns=(0..6).map(|i|json!({"index":i,"turn_id":i+1,"text":"The release is ready.","speaker":"Ada","muted":i==3})).collect::<Vec<_>>();
        for refs in [
            json!({"asked":0}),
            json!({"asked":3}),
            json!({"question_turn_ids":[999]}),
        ] {
            let mut board: MeetingTopics = serde_json::from_value(
                json!({"topics":[{"title":"Release","id":"release","status":"open"}]}),
            )
            .unwrap();
            let before = board.topics.clone();
            let mut change = json!({"id":"release","turn_id":6,"quote":"release is ready","text":"Ready","state":"answered","known":"Ready"});
            change
                .as_object_mut()
                .unwrap()
                .extend(refs.as_object().unwrap().clone());
            merge(
                &mut board,
                &before,
                &turns,
                5..6,
                &json!({"phase":"discussion","changes":[change]}),
                Some(""),
            )
            .unwrap();
            assert!(board.topics[0].questions.is_empty());
            assert!(!open(&board.topics[0]));
            assert_eq!(board.topics[0].fields["evidence"]["turn_id"], 6);
            assert_eq!(board.topics[0].related.len(), 1);
        }
    }

    #[test]
    fn earlier_or_same_turn_fact_survives_without_answering_a_new_question() {
        let turns = [
            json!({"turn_id":9,"index":0,"speaker":"Ada","text":"Budget approved."}),
            json!({"turn_id":10,"index":1,"speaker":"Ja","text":"Budget approved. Who signs?"}),
        ];
        for id in [9, 10] {
            let mut board = MeetingTopics::default();
            let changes = json!({"phase":"discussion","changes":[
                {"title":"Budget","turn_id":10,"kind":"question","quote":"Who signs?","text":"Who signs?"},
                {"title":"Budget","turn_id":id,"state":"answered","known":"Approved","quote":"Budget approved."}
            ]});
            merge(&mut board, &[], &turns, 0..2, &changes, Some("")).unwrap();
            let topic = &board.topics[0];
            assert!(open(topic));
            assert!(topic.questions[0].pending());
            assert_eq!(topic.fields["known"], "Approved");
            assert_eq!(topic.fields["evidence"]["turn_id"], id);
        }
    }

    #[test]
    fn topic_level_answer_resolves_one_pending_question_but_never_guesses_between_two() {
        let turns = [
            json!({"turn_id":1,"index":0,"speaker":"Ja","text":"Who signs?"}),
            json!({"turn_id":2,"index":1,"speaker":"Ja","text":"When?"}),
            json!({"turn_id":3,"index":2,"speaker":"Ada","text":"Leo signs."}),
        ];
        for count in [1, 2] {
            let mut board = MeetingTopics::default();
            let questions=turns[..count].iter().map(|t|json!({"title":"Review","turn_id":t["turn_id"],"quote":t["text"],"text":t["text"],"kind":"question"})).collect::<Vec<_>>();
            merge(
                &mut board,
                &[],
                &turns,
                0..2,
                &json!({"phase":"discussion","changes":questions}),
                Some(""),
            )
            .unwrap();
            let before = board.topics.clone();
            merge(
                &mut board,
                &before,
                &turns,
                2..3,
                &json!({"phase":"discussion","changes":[{
                    "id":"item-1","turn_id":3,"quote":"Leo signs.","state":"answered","known":"Leo"
                }]}),
                Some(""),
            )
            .unwrap();
            let item = &board.topics[0];
            assert_eq!(open(item), count == 2);
            assert!(item.questions.iter().all(|q| q.pending() == (count == 2)));
        }
    }

    #[test]
    fn tentative_and_unknown_responses_remain_revisitable() {
        let turns = [
            json!({"turn_id":1,"index":0,"speaker":"Ada","text":"Who and when?"}),
            json!({"turn_id":2,"index":1,"speaker":"Bo (?)","text":"Probably A."}),
            json!({"turn_id":3,"index":2,"speaker":"Bo (?)","text":"Time disputed."}),
        ];
        let mut board = MeetingTopics::default();
        merge(&mut board,&[],&turns,0..1,&json!({"phase":"discussion","changes":[
            {"title":"Event","turn_id":1,"quote":"Who","intent":"who","kind":"question","question_text":"Who?"},
            {"title":"Event","turn_id":1,"quote":"when","intent":"when","kind":"question","question_text":"When?"}
        ]}),Some("")).unwrap();
        let before = board.topics.clone();
        merge(&mut board,&before,&turns,1..3,&json!({"phase":"discussion","changes":[
            {"id":"item-1","turn_id":2,"quote":"Probably A","intent":"who","state":"tentative","known":"Probably A"},
            {"id":"item-1","turn_id":3,"quote":"Time disputed","intent":"when","state":"unknown","known":"Date disputed"}
        ]}),Some("")).unwrap();
        let q = &board.topics[0].questions;
        assert_eq!(q[0].state, AnswerState::Tentative);
        assert_eq!(q[1].state, AnswerState::Unknown);
        assert!(q.iter().all(SpokenQuestion::pending));
    }

    #[test]
    fn test_failure_completes_the_task_and_leaves_the_issue() {
        let turns = [
            json!({"turn_id":1,"index":0,"speaker":"Ja","text":"Test closing."}),
            json!({"turn_id":2,"index":1,"speaker":"Ja","text":"It failed."}),
        ];
        let mut board = MeetingTopics::default();
        merge(&mut board,&[],&turns,0..1,&json!({"phase":"discussion","changes":[
            {"kind":"action","title":"UI","intent":"test","turn_id":1,"text":"Test closing","quote":"Test closing","opportunity":{"intent":"test","kind":"suggest","text":"Test closing now."}}
        ]}),Some("")).unwrap();
        let before = board.topics.clone();
        let id = super::super::tasks::context(&board)[0]["id"].clone();
        let data = json!({"phase":"discussion","changes":[{"id":"item-1","kind":"issue","turn_id":2,"text":"Close failed","quote":"failed"}],
            "action_results":[{"id":id,"outcome":"tested_failed","turn_id":2,"quote":"It failed."}]});
        merge(&mut board, &before, &turns, 1..2, &data, Some("")).unwrap();
        assert_eq!(board.memory["history"][0]["state"], "addressed");
        assert_eq!(
            super::super::tasks::context(&board)[0]["outcome"],
            "tested_failed"
        );
        assert_eq!(board.topics[0].related[1].kind, Kind::Issue);
        assert!(open(&board.topics[0]));
        let mut reopened = board.clone();
        let key = id.as_str().unwrap();
        for state in ["unaddressed", "addressed", "unaddressed"] {
            assert!(super::super::tasks::toggle(&mut reopened, key));
            assert_eq!(reopened.memory["history"][0]["state"], state);
            assert!(reopened.memory["history"][0]["resolution"].is_null());
        }

        let text = "[00:00] Ja · Test closing.\n[00:02] Ja · It failed.";
        let mut rows = crate::store::TranscriptTurn::legacy(text);
        rows[1].display_text = "It failed!".into();
        super::reconcile_turns(&mut board, text, &rows);
        assert_eq!(board.memory["history"][0]["state"], "addressed");
        assert_eq!(
            board.memory["task_results"][id.as_str().unwrap()]["outcome"],
            "tested_failed"
        );
        rows[1].manual_edit = Some("It succeeded.".into());
        super::reconcile_turns(&mut board, text, &rows);
        assert_eq!(board.memory["history"][0]["state"], "unaddressed");
        assert!(board.memory["task_results"][id.as_str().unwrap()].is_null());
    }

    #[test]
    fn proposal_revisions_preserve_identity_and_earlier_evidence() {
        let turns = [
            json!({"turn_id":33,"index":0,"text":"Shift or Ctrl","speaker":"Ja"}),
            json!({"turn_id":35,"index":1,"text":"Prefer Shift","speaker":"Ja"}),
        ];
        let mut state = MeetingTopics::default();
        merge(&mut state, &[], &turns, 0..1, &json!({"phase":"discussion","changes":[
            {"title":"Input","kind":"proposal","text":"Shift or Ctrl","summary":"Alternatives","turn_id":33,"quote":"Shift or Ctrl"},
            {"title":"Input","kind":"proposal","text":"Other proposal","turn_id":33,"quote":"Ctrl"}
        ]}), Some("")).unwrap();
        let before = state.topics.clone();
        let id = &before[0].related[0].entry_id;
        assert!(!id.is_empty());
        assert_ne!(*id, before[0].related[1].entry_id);
        merge(&mut state, &before, &turns, 1..2, &json!({"phase":"discussion","changes":[
            {"id":"item-1","kind":"proposal","replaces_id":id,"text":"Prefer Shift","turn_id":35,"quote":"Prefer Shift","summary":""}
        ]}), Some("")).unwrap();
        let item = &state.topics[0];
        assert_eq!(item.related.len(), 2);
        assert_eq!(item.related[0].entry_id, *id);
        assert_eq!(item.related[0].text, "Prefer Shift");
        assert_eq!(item.related[1].text, "Other proposal");
        assert!(!item.fields.contains_key("summary"));
        let earlier = &item.related[0].superseded;
        assert_eq!(earlier.len(), 1);
        assert_eq!(earlier[0].text, "Shift or Ctrl");
        assert_eq!(
            (earlier[0].turn_id, earlier[0].quote.as_str()),
            (33, "Shift or Ctrl")
        );
        assert!(item.related[1].superseded.is_empty());
    }

    #[test]
    fn spoken_questions_span_turns_and_close_independently() {
        let turns = [
            json!({"turn_id":39,"index":0,"time":"03:21","speaker":"Ja","text":"Ile więcej energii zużywa pociąg"}),
            json!({"turn_id":40,"index":1,"time":"03:26","speaker":"Ja","text":"Przyspieszając ze 160 do 220 na godzinę."}),
            json!({"turn_id":42,"index":2,"time":"03:32","speaker":"Ja","text":"How long is it?"}),
            json!({"turn_id":45,"index":3,"time":"03:43","speaker":"Ada","text":"It is 200 m long."}),
            json!({"turn_id":50,"index":4,"time":"04:10","speaker":"Ada","text":"Our meter logged 51 kWh more."}),
        ];
        let mut state = MeetingTopics::default();
        merge(&mut state,&[],&turns,0..2,&json!({"phase":"discussion","suggested_goal":"Compare trains","changes":[
            {"title":"Train","turn_id":40,"quote":"160 do 220","kind":"question","question_text":"Energy from 160 to 220?","intent":"energy","question_turn_ids":[39,40]}
        ]}),Some("")).unwrap();
        assert_eq!(state.goal, "");
        assert_eq!(state.memory["suggested_goal"], "Compare trains");
        assert_eq!(state.topics[0].questions[0].sources.len(), 2);
        let before = state.topics.clone();
        merge(&mut state,&before,&turns,2..4,&json!({"phase":"discussion","changes":[
            {"id":"item-1","turn_id":42,"quote":"How long","kind":"question","text":"How long?","intent":"length"},
            {"id":"item-1","turn_id":45,"quote":"200 m","kind":"observation","state":"answered","known":"200 m","intent":"length"}
        ]}),Some("")).unwrap();
        let topic = &state.topics[0];
        assert_eq!(topic.questions.len(), 2);
        assert!(topic.questions[0].pending());
        assert_eq!(topic.questions[1].state, AnswerState::Answered);
        assert!(open(topic));
        assert_eq!(topic.fields["progress"], "partial");
        let before = state.topics.clone();
        let response = |id| json!({"phase":"discussion","changes":[{"id":"item-1","turn_id":id,"quote":"51 kWh more","intent":"energy","state":"answered","known":"51 kWh more"}]});
        merge(&mut state, &before, &turns, 4..5, &response(1234), Some("")).unwrap();
        assert!(state.topics[0].questions[0].pending());
        merge(&mut state, &before, &turns, 4..5, &response(50), Some("")).unwrap();
        assert!(!open(&state.topics[0]));
        let mut state: MeetingTopics = serde_json::from_value(json!(state)).unwrap();
        let text = turns
            .iter()
            .map(|t| {
                format!(
                    "[{}] {} · {}",
                    t["time"].as_str().unwrap(),
                    t["speaker"].as_str().unwrap(),
                    t["text"].as_str().unwrap()
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut rows = crate::store::TranscriptTurn::legacy(&text);
        for (r, t) in rows.iter_mut().zip(&turns) {
            r.turn_id = t["turn_id"].as_u64().unwrap();
        }
        rows.pop();
        reconcile_turns(&mut state, &text, &rows);
        assert!(open(&state.topics[0]));
        assert!(state.topics[0].questions[0].pending());
        assert!(!state.topics[0].questions[1].pending());
    }
    #[test]
    fn legacy_resolutions_survive_reopen_but_new_evidence_is_exact() {
        let mut state = MeetingTopics {
            memory: json!({"resolved_hints":[
              {"turn_id":1,"quote":"ada signs off"},{"turn_id":1,"quote":"ada signs off","exact":true}
            ]}),
            ..Default::default()
        };
        reconcile(&mut state, "[00:02] Ada · Ada signs off.");
        assert_eq!(state.memory["resolved_hints"].as_array().unwrap().len(), 1);
        assert!(state.memory["resolved_hints"][0]["exact"].is_null());
        reconcile(&mut state, "[00:02] Ada · No approval.");
        assert!(
            state.memory["resolved_hints"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn covered_answers_require_later_evidence_or_verified_audio_from_the_same_turn() {
        let board: MeetingTopics = serde_json::from_value(json!({"topics":[{
            "id":"meter","title":"Limit","status":"covered","manual":false,"known":"15",
            "questions":[{"intent":"limit","text":"Limit?","sources":[{"turn_id":1,"index":0}],
            "state":"answered","known":"15","answer":{"turn_id":2,"index":1,"quote":"15"}}]
        }]}))
        .unwrap();
        for (verified, id, index, intent, want) in [
            (true, 2, 1, "limit", "5"),
            (false, 2, 1, "limit", "15"),
            (true, 3, 1, "limit", "15"),
            (true, 2, 1, "other", "15"),
            (false, 3, 2, "limit", "5"),
            (false, 3, 2, "other", "15"),
        ] {
            let mut turns = vec![json!({"index":0,"turn_id":1,"text":"Limit?"})];
            if index == 2 {
                turns.push(json!({"index":1,"turn_id":2,"text":"15"}));
            }
            turns.push(
                json!({"index":index,"turn_id":id,"text":"5 volts","audio_verified":verified}),
            );
            for text in ["", "Revised limit"] {
                let mut current = board.clone();
                let data = json!({"changes":[{"id":"meter","kind":"observation","turn_id":id,
                "quote":"5 volts","text":text,"state":"answered","known":"5","intent":intent}]});
                merge(
                    &mut current,
                    &board.topics,
                    &turns,
                    index..index + 1,
                    &data,
                    Some(""),
                )
                .unwrap();
                let item = &current.topics[0];
                assert_eq!(item.fields["known"], want);
                assert_eq!(item.questions[0].known, want);
                assert!(!open(item));
            }
        }
    }

    #[test]
    fn later_evidence_can_retitle_an_automatic_topic_in_place() {
        let turns = [
            json!({"turn_id":1,"index":0,"text":"Blue wrapping"}),
            json!({"turn_id":2,"index":1,"text":"The packaging policy changed."}),
        ];
        let mut board = MeetingTopics::default();
        merge(&mut board,&[],&turns,0..1,&json!({"changes":[{"title":"Blue wrapping","turn_id":1,"quote":"Blue wrapping","text":"Blue wrapping"}]}),Some("")).unwrap();
        let id = board.topics[0].fields["id"].clone();
        let delta = json!({"changes":[{"id":id,"turn_id":2,"quote":"packaging policy","text":"The policy changed","revised_title":"Packaging policy"}]});
        let title_only = json!({"changes":[{"id":id,"turn_id":2,"quote":"packaging policy","revised_title":"Packaging policy"}]});
        let mut renamed = board.clone();
        merge(
            &mut renamed,
            &board.topics,
            &turns,
            1..2,
            &title_only,
            Some(""),
        )
        .unwrap();
        assert_eq!(renamed.topics[0].title, "Packaging policy");
        assert_eq!(
            renamed.topics[0].related.len(),
            board.topics[0].related.len()
        );
        let mut stale = board.clone();
        stale.topics[0].title = "Edited".into();
        merge(
            &mut stale,
            &board.topics,
            &turns,
            1..2,
            &title_only,
            Some(""),
        )
        .unwrap();
        assert_eq!(stale.topics[0].title, "Edited");
        for protected in [true, false] {
            let mut state = board.clone();
            if protected {
                state.topics[0].fields.remove("automatic_title");
            }
            let before = state.topics.clone();
            merge(&mut state, &before, &turns, 1..2, &delta, Some("")).unwrap();
            assert_eq!(state.topics.len(), 1);
            assert_eq!(state.topics[0].fields["id"], id);
            assert_eq!(
                state.topics[0].title,
                if protected {
                    "Blue wrapping"
                } else {
                    "Packaging policy"
                }
            );
        }
    }

    #[test]
    fn observations_extend_automatic_coverage_without_changing_the_answer() {
        let board: MeetingTopics = serde_json::from_value(json!({"topics":[{
            "id":"meter","title":"Meter","status":"covered","manual":false,
            "known":"A sensor","summary":"A sensor","intent":"inside",
            "questions":[{"intent":"inside","text":"What's inside?","sources":[{"turn_id":1,"index":0}],
            "state":"answered","known":"A sensor","answer":{"turn_id":2,"index":1,"quote":"sensor"}}]
        }]})).unwrap();
        let turns = [
            json!({"turn_id":1,"index":0,"text":"What's inside?"}),
            json!({"turn_id":2,"index":1,"text":"A sensor."}),
            json!({"turn_id":3,"index":2,"text":"It draws six microamps.","speaker":"Speaker 1 (?)"}),
        ];
        let data = json!({"changes":[{"id":"meter","kind":"observation","turn_id":3,
            "quote":"six microamps","text":"Idle current is 6 µA","summary":"A sensor drawing 6 µA",
            "state":"partial","intent":"inside","known":"New","gaps":["Cost"]}]});
        let mut current = board.clone();
        merge(&mut current, &board.topics, &turns, 2..3, &data, Some("")).unwrap();
        let item = &current.topics[0];
        assert!(matches!(item.status, TopicStatus::Covered));
        assert_eq!(json!(item.questions), json!(board.topics[0].questions));
        assert_eq!(item.fields["known"], "A sensor");
        assert_eq!(item.fields["summary"], "A sensor drawing 6 µA");
        assert_eq!(item.related[0].turn_id, 3);
        assert_eq!(item.fields["timeline"][0]["quote"], "six microamps");
        let mut implicit = data.clone();
        implicit["changes"][0]
            .as_object_mut()
            .unwrap()
            .remove("kind");
        let mut other = board.clone();
        merge(&mut other, &board.topics, &turns, 2..3, &implicit, Some("")).unwrap();
        assert_eq!(json!(other.topics), json!(current.topics));
        for kind in ["decision", "action", "issue", "proposal"] {
            let mut other = board.clone();
            let mut fact = data.clone();
            fact["changes"][0]["kind"] = json!(kind);
            merge(&mut other, &board.topics, &turns, 2..3, &fact, Some("")).unwrap();
            let item = &other.topics[0];
            assert_eq!(json!(item.related[0].kind), kind);
            assert_eq!(json!(item.questions), json!(board.topics[0].questions));
            assert!(matches!(item.status, TopicStatus::Covered));
        }
        let mut pending = MeetingTopics::default();
        merge(&mut pending,&[],&turns,0..1,&json!({"changes":[
            {"kind":"question","title":"Meter","turn_id":1,"intent":"inside","quote":"What's inside?","text":"What's inside?"}
        ]}),Some("")).unwrap();
        let before = pending.topics.clone();
        let mut fact = data["changes"][0].clone();
        fact["id"] = before[0].fields["id"].clone();
        let batch = json!({"changes":[
            {"id":fact["id"],"turn_id":2,"intent":"inside","quote":"A sensor.","known":"A sensor","state":"answered"},
            fact
        ]});
        merge(&mut pending, &before, &turns, 1..3, &batch, Some("")).unwrap();
        assert!(matches!(pending.topics[0].status, TopicStatus::Covered));
        assert_eq!(pending.topics[0].related.last().unwrap().turn_id, 3);
        for manual in [true, false] {
            let mut closed = board.clone();
            if manual {
                closed.topics[0].fields.insert("manual".into(), json!(true));
            } else {
                closed.topics[0].status = TopicStatus::Deferred;
            }
            let before = closed.topics.clone();
            merge(&mut closed, &before, &turns, 2..3, &data, Some("")).unwrap();
            assert_eq!(json!(closed.topics), json!(before));
        }
    }

    #[test]
    fn corrections_trim_only_added_context_at_the_splice() {
        for (raw, heard, likely, want) in [
            ("Gen need those", "Gen", "you need", "you need those"),
            ("Vous vené ?", "vené ?", "venez ?", "Vous venez ?"),
            ("Vous vené ?", "vené ?", "vous venez ?", "Vous venez ?"),
            ("Gen need those", "Gen", "you , need", "you need those"),
            (
                "Jen eat need those",
                "Jen eat",
                "you need",
                "Jen eat need those",
            ),
            (
                "no, mo problem",
                "mo problem",
                "no problem",
                "no, mo problem",
            ),
            (
                "very, fery good",
                "fery good",
                "very good",
                "very, fery good",
            ),
            ("Gen need, those", "Gen", "you need", "you need, those"),
            ("Gen, need those", "Gen", "you need", "you, need those"),
            (
                "We reed the manual",
                "reed",
                "we read",
                "We read the manual",
            ),
            (
                "very, fery good day",
                "fery",
                "very good",
                "very, fery good day",
            ),
            ("I need nee to go", "nee", "need to", "I need nee to go"),
            ("go go nw", "go nw", "go now", "go go now"),
            ("we can reed", "reed", "can read", "we can read"),
            (
                "we saw blip in Paris",
                "blip",
                "we saw it in Paris",
                "we saw it in Paris",
            ),
            ("very very bod", "bod", "bad", "very very bad"),
            ("tak tak", "absent", "tak", "tak tak"),
        ] {
            let row = crate::store::TranscriptTurn::new(1, raw);
            let data = json!({"corrections":[{"turn_id":1,"heard":heard,"likely":likely,"confidence":0.99,"reason":"context","vocabulary":false}]});
            let updates = corrections(&data, std::slice::from_ref(&row));
            let result = updates.first().unwrap_or(&row);
            assert_eq!(result.visible(), want);
            assert_eq!(result.raw_text, raw);
            if let Some(c) = &result.correction {
                assert_eq!(raw.replacen(&c.heard, &c.likely, 1), want);
            }
        }
    }

    #[test]
    fn independent_repairs_use_original_offsets_and_keep_the_original_quote() {
        let row = crate::store::TranscriptTurn::new(73, "Zły  A przykład jest na końcu B.");
        let edit = |heard: &str, likely: &str| {
            json!({"turn_id":73,"heard":heard,"likely":likely,
            "confidence":0.97,"reason":"context","vocabulary":false})
        };
        let data = json!({"corrections":[edit("B","zdania"),edit("A","krótki"),edit("A przykład","ignored")]});
        let corrected = corrections(&data, std::slice::from_ref(&row));
        assert_eq!(corrected.len(), 1);
        assert_eq!(
            corrected[0].visible(),
            "Zły  krótki przykład jest na końcu zdania."
        );
        assert_eq!(corrected[0].raw_text, row.raw_text);
        assert_eq!(corrected[0].memory_edits.len(), 2);
        let c = corrected[0].correction.as_ref().unwrap();
        assert_eq!(
            row.raw_text.replace(&c.heard, &c.likely),
            corrected[0].visible()
        );
        assert!(!c.vocabulary);
    }

    #[test]
    fn correction_requires_a_model_vocabulary_decision() {
        let row = crate::store::TranscriptTurn::new(73, "Example");
        for (likely, expected) in [
            ("prompt od hintów", false),
            ("Nvidia", true),
            ("pyannote", true),
            ("Terra", true),
            ("den neuen Dienst", false),
            ("v nové verzi", false),
        ] {
            let mut data = json!({"corrections":[{"turn_id":73,"heard":"Example","likely":likely,"confidence":0.99,"reason":"context","vocabulary":expected}]});
            let rows = std::slice::from_ref(&row);
            let accepted = corrections(&data, rows);
            assert_eq!(accepted[0].visible(), likely);
            assert_eq!(
                accepted[0].correction.as_ref().unwrap().vocabulary,
                expected
            );
            data["corrections"][0]["vocabulary"] = json!("true");
            assert!(corrections(&data, rows).is_empty());
            data["corrections"][0]
                .as_object_mut()
                .unwrap()
                .remove("vocabulary");
            let legacy = corrections(&data, rows);
            assert_eq!(legacy[0].visible(), likely);
            assert!(!legacy[0].correction.as_ref().unwrap().vocabulary);
        }
    }

    #[test]
    fn pending_notes_can_share_a_corrected_quote() {
        let mut memory = json!({"spoken_notes":[
            {"turn_id":1,"quote":"15 volts","text":"15 V","needs_review":true},
            {"turn_id":1,"quote":"AAA","text":"AAA","needs_review":true}
        ]});
        let turns = [json!({"turn_id":1,"speaker":"Ja","text":"5 volts and AA"})];
        let data = json!({"spoken_notes":[
            {"turn_id":1,"quote":"5 volts and AA","text":"5 V","replaces_quote":"15 volts"},
            {"turn_id":1,"quote":"5 volts and AA","text":"AA","replaces_quote":"AAA"}
        ]});
        merge_notes(&mut memory, &turns, &data);
        let notes = verified_notes(&memory);
        assert_eq!(notes[0]["text"], "5 V");
        assert_eq!(notes[1]["text"], "AA");
    }

    #[test]
    fn multilingual_notes_require_exact_local_evidence() {
        for fact in [
            "Test trwał 30 sekund",
            "It took 30 seconds",
            "Es dauerte 30 Sekunden",
            "Trvalo to 30 sekund",
        ] {
            let mut s = MeetingTopics::default();
            let turns = [
                json!({"speaker":"Ja","turn_id":1,"text":fact}),
                json!({"speaker":"Ada","turn_id":2,"text":fact}),
            ];
            let data = json!({"phase":"discussion","spoken_notes":[
                {"turn_id":1,"quote":fact,"text":fact},
                {"turn_id":2,"quote":fact,"text":fact},
                {"turn_id":3,"quote":fact,"text":"x"},
                {"turn_id":1,"quote":" ","text":"x"},
                {"turn_id":1,"quote":"unquoted","text":"x"},
                {"turn_id":1,"quote":fact,"text":"  "}],
                "changes":[{"turn_id":2,"kind":"observation","text":fact,"quote":fact}]});
            for _ in 0..2 {
                merge(&mut s, &[], &turns, 0..2, &data, Some("")).unwrap();
            }
            assert_eq!(
                s.memory["spoken_notes"],
                json!([{"turn_id":1,"quote":fact,"text":fact}])
            );
            assert_eq!(s.topics[0].related.len(), 1);
            let mut stale = MeetingTopics::default();
            merge(&mut stale, &[], &turns, 1..2, &data, Some("")).unwrap();
            assert!(stale.memory["spoken_notes"].is_null());
        }
    }

    #[test]
    fn typed_facts_validate_quotes_and_survive_reopen() {
        let mut state = MeetingTopics::default();
        let data = json!({"phase":"discussion","changes":[
            {"turn_id":77,"quote":"fix this","kind":"action","text":"Repair search","owner":"Ada","deadline":"Friday"},
            {"turn_id":77,"quote":"unspoken","kind":"decision","text":"Approved"},
            {"turn_id":99,"quote":"fix this","kind":"action","text":"Other turn"},
            {"turn_id":77,"quote":"fix this","kind":"guess","text":"Invalid"}
        ]});
        let turns = [json!({"turn_id":77,"text":"Ada, could you fix this by Friday?"})];
        for _ in 0..2 {
            merge(&mut state, &[], &turns, 0..1, &data, Some("")).unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        crate::store::save_topics(dir.path(), &state).unwrap();
        let mut state = crate::store::topics(dir.path()).unwrap();
        assert_eq!(state.topics[0].related.len(), 1);
        let h = &state.topics[0].related[0];
        assert_eq!(h.kind, Kind::Action);
        assert_eq!(
            (&*h.owner, &*h.deadline, h.turn_id, &*h.quote),
            ("Ada", "Friday", 77, "fix this")
        );
        assert!(duplicates_note(&h.text, "Other\n- Repair search."));
        reconcile_turns(&mut state, "", &[]);
        assert!(state.topics[0].related.is_empty());
    }
    fn turns() -> Vec<Value> {
        vec![
            json!({"index":0,"time":"49:43","speaker":"Ja","text":"Which databases? Who designed the schema?"}),
            json!({"index":1,"time":"49:59","speaker":"Adam","text":"I use PostgreSQL."}),
        ]
    }
    fn change(title: &str) -> Value {
        json!({"title":title,"intent":title,"asked":0,"turn":1,"quote":"I use PostgreSQL.","state":"answered","known":"Uses PostgreSQL","gaps":[]})
    }
    fn analyze(changes: Vec<Value>) -> MeetingTopics {
        let mut state = MeetingTopics::default();
        merge(
            &mut state,
            &[],
            &turns(),
            0..2,
            &json!({"phase":"discussion","changes":changes}),
            Some(""),
        )
        .unwrap();
        state
    }
    #[test]
    fn live_findings_and_closures_use_one_board() {
        let turns = vec![
            json!({"index":0,"turn_id":8,"speaker":"Ja","text":"The volume bars now move."}),
            json!({"index":1,"turn_id":11,"speaker":"Ja","text":"They also use a log scale."}),
            json!({"index":2,"turn_id":189,"speaker":"Ja","text":"Which typo?"}),
            json!({"index":3,"turn_id":191,"speaker":"Ja","text":"It corrected Deportivo."}),
        ];
        let mut state = MeetingTopics::default();
        merge(&mut state,&[],&turns,0..3,&json!({"phase":"discussion","changes":[
            {"title":"Audio","turn_id":8,"text":"Meters move","quote":"volume bars"},
            {"title":"Audio","turn_id":11,"text":"Logarithmic","quote":"log scale"},
            {"title":"Correction","turn_id":189,"state":"open","gaps":["Which typo?"],"quote":"Which typo?"}
        ]}),Some("")).unwrap();
        assert_eq!(state.topics.len(), 2);
        assert_eq!(state.topics[0].related.len(), 2);
        assert!(!state.topics[0].fields.contains_key("standalone"));
        let before = state.topics.clone();
        let topic = &mut state.topics[1];
        topic.fields.insert("progress".into(), json!("partial"));
        let id = topic.fields["id"].clone();
        merge(&mut state,&before,&turns,3..4,&json!({"phase":"return","changes":[
            {"id":id,"turn_id":191,"state":"answered","known":"Deportivo","quote":"corrected Deportivo","gaps":[]},
            {"title":"Stale","turn_id":8,"text":"Old","quote":"volume bars"}
        ]}),Some("")).unwrap();
        assert_eq!(state.topics.len(), 2);
        assert!(!open(&state.topics[1]));
        assert_eq!(state.topics[1].fields["evidence"]["turn_id"], 191);
        assert_eq!(state.topics[1].fields["gaps"], json!([]));
    }
    #[test]
    fn provisional_attribution_supports_observations_but_not_unlinked_closure() {
        let mut turns = turns();
        turns[1]["speaker"] = json!("Adam (?)");
        let mut state = MeetingTopics::default();
        let mut topic = change("Database");
        topic["state"] = json!("open");
        merge(
            &mut state,
            &[],
            &turns,
            0..2,
            &json!({"phase":"discussion","changes":[topic,change("Owner")]}),
            Some(""),
        )
        .unwrap();
        assert_eq!(state.topics.len(), 1);
        assert!(open(&state.topics[0]));
    }
    #[test]
    fn tentative_speaker_can_settle_a_linked_factual_question() {
        let turns = [
            json!({"turn_id":12,"index":0,"speaker":"Speaker 1 (?)","text":"Is it the same size?"}),
            json!({"turn_id":9,"index":1,"speaker":"Speaker 1 (?)","text":"Slightly smaller."}),
        ];
        let mut board = MeetingTopics::default();
        let question = json!({"title":"Dimensions","kind":"question","intent":"size","turn_id":12,
            "text":"Is it the same size?","quote":"Is it the same size?","state":"open"});
        merge(
            &mut board,
            &[],
            &turns,
            0..1,
            &json!({"changes":[question]}),
            Some(""),
        )
        .unwrap();
        let answer = json!({"id":board.topics[0].fields["id"],"kind":"observation","intent":"size",
            "turn_id":9,"quote":"Slightly smaller.","known":"It is smaller.","state":"answered",
            "speaker_independent":true,"gaps":[]});
        for (key, value) in [
            ("speaker_independent", json!(false)),
            ("speaker_independent", json!("true")),
            ("question_turn_ids", json!([99])),
            ("intent", json!("different")),
            ("quote", json!("Much smaller.")),
            ("state", json!("deferred")),
            ("gaps", json!(["Width?"])),
        ] {
            let mut change = answer.clone();
            change[key] = value;
            let mut trial = board.clone();
            merge(
                &mut trial,
                &board.topics,
                &turns,
                1..2,
                &json!({"changes":[change]}),
                Some(""),
            )
            .unwrap();
            assert!(trial.topics[0].questions[0].pending(), "{key}");
            assert!(open(&trial.topics[0]));
        }
        let before = board.topics.clone();
        merge(
            &mut board,
            &before,
            &turns,
            1..2,
            &json!({"changes":[answer]}),
            Some(""),
        )
        .unwrap();
        let q = &board.topics[0].questions[0];
        assert!(!open(&board.topics[0]));
        assert!(!q.pending());
        assert_eq!(q.answer.as_ref().unwrap()["turn_id"], 9);
    }
    #[test]
    fn a_reopened_topic_accepts_its_answer_in_the_same_update() {
        for speaker in ["Ada", "Speaker 1 (?)"] {
            for same_turn in [false, true] {
                let turns = [
                    json!({"turn_id":1,"index":0,"speaker":speaker,"text":if same_turn {"Heavier? Lighter."} else {"Heavier?"}}),
                    json!({"turn_id":2,"index":1,"speaker":speaker,"text":"Lighter."}),
                ];
                let mut board: MeetingTopics = serde_json::from_value(json!({"topics":[
                    {"id":"dimensions","title":"Size","status":"covered","manual":false}
                ]}))
                .unwrap();
                let before = board.topics.clone();
                let end = if same_turn { 1 } else { 2 };
                let data = json!({"changes":[
                    {"id":"dimensions","turn_id":1,"kind":"question","intent":"weight","quote":"Heavier?","text":"Heavier?"},
                    {"id":"dimensions","turn_id":end,"kind":"observation","intent":"weight","quote":"Lighter.","known":"Lighter","state":"answered","speaker_independent":true}
                ]});
                merge(&mut board, &before, &turns, 0..end, &data, Some("")).unwrap();
                let topic = &board.topics[0];
                assert!(!open(topic));
                assert_eq!(topic.questions[0].answer.as_ref().unwrap()["turn_id"], end);
            }
        }
    }

    #[test]
    fn readback_with_a_negative_answer_closes_an_earlier_question() {
        for repeated in ["Can we mute it?", "So can we mute this?"] {
            let turns = [
                json!({"turn_id":34,"index":0,"time":"00:01","speaker":"Ja","text":"Can we mute it?"}),
                json!({"turn_id":126,"index":1,"time":"00:02","speaker":"Ja","text":format!("{repeated} We decided against it.")}),
            ];
            let mut board = MeetingTopics::default();
            merge(&mut board,&[],&turns,0..1,&json!({"phase":"discussion","changes":[{"title":"Controls","kind":"question","intent":"mute","turn_id":34,"text":"Can we mute it?","quote":"Can we mute it?","state":"open"}]}),Some("")).unwrap();
            let before = board.topics.clone();
            let id = &before[0].fields["id"];
            let mut changes = json!([
                {"id":id,"kind":"question","intent":"mute","turn_id":126,"quote":repeated,"text":"Can we mute it?","question_turn_ids":[126],"state":"open"},
                {"id":id,"kind":"observation","intent":"mute","turn_id":126,"quote":"We decided against it.","asked":1,"question_turn_ids":[126],"state":"negative","known":"No mute control planned.","gaps":[]}
            ]);
            for _ in 0..2 {
                let mut current = board.clone();
                merge(
                    &mut current,
                    &before,
                    &turns,
                    1..2,
                    &json!({"phase":"discussion","changes":changes}),
                    Some(""),
                )
                .unwrap();
                let q = &current.topics[0].questions[0];
                assert_eq!(q.state, AnswerState::Negative);
                assert_eq!(q.sources.len(), 1);
                assert_eq!(q.sources[0]["turn_id"], 34);
                assert_eq!(q.answer.as_ref().unwrap()["turn_id"], 126);
                let text = format!(
                    "[00:01] Ja · Can we mute it?\n[00:02] Ja (muted) · {repeated} We decided against it."
                );
                let mut rows = crate::store::TranscriptTurn::legacy(&text);
                rows[0].turn_id = 34;
                rows[1].turn_id = 126;
                reconcile_turns(&mut current, &text, &rows);
                assert!(current.topics[0].questions[0].pending());
                changes.as_array_mut().unwrap().reverse();
            }
        }
    }
    #[test]
    fn answer_after_a_split_question_keeps_both_clauses() {
        let turns = [
            json!({"turn_id":1,"index":0,"speaker":"Ada","text":"How much"}),
            json!({"turn_id":2,"index":1,"speaker":"Ada","text":"does it cost? Five euros."}),
        ];
        let mut board = MeetingTopics::default();
        let data = json!({"changes":[
            {"title":"Cost","kind":"question","turn_id":2,"intent":"cost","question_turn_ids":[1,2],"question_text":"How much does it cost?","quote":"does it cost?"},
            {"title":"Cost","kind":"observation","turn_id":2,"intent":"cost","quote":"Five euros.","known":"Five euros","state":"answered"}
        ]});
        merge(&mut board, &[], &turns, 0..2, &data, Some("")).unwrap();
        let q = &board.topics[0].questions[0];
        assert_eq!(q.sources.len(), 2);
        assert_eq!(q.sources[1]["quote"], "does it cost?");
        assert!(!q.pending());
    }

    #[test]
    fn repeated_question_is_not_an_answer_quote() {
        let turns = [
            json!({"turn_id":1,"index":0,"speaker":"Ja","text":"Can we mute it?"}),
            json!({"turn_id":2,"index":1,"speaker":"Ja","text":"Can we mute it?"}),
        ];
        let mut board = MeetingTopics::default();
        merge(&mut board,&[],&turns,0..1,&json!({"phase":"discussion","changes":[{"title":"Controls","kind":"question","intent":"mute","turn_id":1,"text":"Can we mute it?","quote":"Can we mute it?","state":"open"}]}),Some("")).unwrap();
        let before = board.topics.clone();
        merge(&mut board,&before,&turns,1..2,&json!({"phase":"discussion","changes":[{"id":before[0].fields["id"],"kind":"question","intent":"mute","turn_id":2,"quote":"Can we mute it?","asked":1,"state":"answered","known":"Yes","gaps":[]}]}),Some("")).unwrap();
        assert!(board.topics[0].questions[0].pending());
        assert!(open(&board.topics[0]));
    }

    #[test]
    fn same_turn_uncertainty_is_kept_and_deferral_requires_confirmed_attribution() {
        for speaker in ["Ada", "Speaker 1 (?)"] {
            for state in ["tentative", "unknown", "partial", "deferred"] {
                let turns = [
                    json!({"index":0,"turn_id":5,"speaker":speaker,"text":"How much? To be confirmed."}),
                ];
                let mut board = MeetingTopics::default();
                let gaps = if state == "partial" {
                    vec!["Tax"]
                } else {
                    vec![]
                };
                let data = json!({"changes":[
                    {"title":"Cost","kind":"question","turn_id":5,"intent":"cost","text":"How much?","quote":"How much?"},
                    {"title":"Cost","turn_id":5,"intent":"cost","quote":"To be confirmed.","known":"Pending confirmation","state":state,"speaker_independent":true,"gaps":gaps}
                ]});
                merge(&mut board, &[], &turns, 0..1, &data, Some("")).unwrap();
                let q = &board.topics[0].questions[0];
                let blocked = state == "deferred" && speaker != "Ada";
                assert_eq!(json!(q.state), if blocked { "open" } else { state });
                assert_eq!(q.answer.is_some(), !blocked);
                assert_eq!(q.pending(), state != "deferred" || blocked);
            }
        }
    }

    #[test]
    fn repeated_short_answers_can_follow_distinct_question_clauses() {
        let turns = [
            json!({"index":0,"turn_id":7,"speaker":"Ada","text":"Smaller? Smaller? Yes. Does it fit? Yes."}),
        ];
        let mut board = MeetingTopics::default();
        let mut changes = vec![];
        for (intent, question) in [("size", "Smaller?"), ("fit", "Does it fit?")] {
            changes.push(json!({"title":"Dimensions","kind":"question","turn_id":7,"intent":intent,"text":question,"quote":question}));
            changes.push(json!({"title":"Dimensions","kind":"observation","turn_id":7,"intent":intent,"quote":"Yes.","known":"Yes","state":"answered"}));
        }
        merge(
            &mut board,
            &[],
            &turns,
            0..1,
            &json!({"changes":changes}),
            Some(""),
        )
        .unwrap();
        let topic = &board.topics[0];
        assert_eq!(topic.questions.len(), 2);
        assert!(
            topic
                .questions
                .iter()
                .all(|q| q.state == AnswerState::Answered)
        );
    }

    #[test]
    fn same_turn_answer_needs_a_distinct_later_quote() {
        for speaker in ["Ada", "Speaker 1 (?)"] {
            for (quote, closed) in [
                ("Smaller.", true),
                ("Same size?", false),
                ("Earlier.", false),
                ("size? Smaller.", false),
            ] {
                let turns = [
                    json!({"index":0,"turn_id":5,"speaker":speaker,"text":"Earlier. Same size? Smaller."}),
                ];
                let mut board = MeetingTopics::default();
                let data = json!({"changes":[
                    {"title":"Size","kind":"question","turn_id":5,"intent":"compare","text":"Same size?","quote":"Same size?","asked":0},
                    {"title":"Size","kind":"observation","turn_id":5,"intent":"compare","quote":quote,"known":"Smaller","state":"answered","speaker_independent":true}
                ]});
                merge(&mut board, &[], &turns, 0..1, &data, Some("")).unwrap();
                let q = &board.topics[0].questions[0];
                assert_eq!(q.sources[0]["quote"], "Same size?");
                assert_eq!(q.pending(), !closed);
                assert_eq!(open(&board.topics[0]), !closed);
            }
        }
    }

    #[test]
    fn question_cannot_answer_itself() {
        let mut question = change("Database");
        question["turn"] = json!(0);
        question["quote"] = json!("Which databases?");
        assert!(analyze(vec![question.clone()]).topics.is_empty());
        question["state"] = json!("open");
        question["known"] = json!("");
        question["gaps"] = json!(["Which databases?"]);
        assert!(open(&analyze(vec![question]).topics[0]));
    }
    #[test]
    fn missing_tail_does_not_discard_available_turns() {
        let turns = [json!({"index":0,"turn_id":7,"speaker":"Ja","text":"Measure latency"})];
        let mut state = MeetingTopics::default();
        merge(
            &mut state,
            &[],
            &turns,
            0..2,
            &json!({"phase":"discussion","changes":[
                {"turn_id":8,"text":"Missing","quote":"Measure"},
                {"turn_id":7,"text":"Latency","quote":"Measure latency"}
            ]}),
            Some(""),
        )
        .unwrap();
        assert_eq!(state.topics.len(), 1);
        assert_eq!(state.topics[0].title, "Latency");
    }
    #[test]
    fn unfamiliar_fact_kind_does_not_discard_a_valid_answer() {
        let mut answer = change("Database");
        answer["kind"] = json!("answer");
        let state = analyze(vec![answer]);
        assert!(!open(&state.topics[0]));
        assert_eq!(state.topics[0].fields["kind"], "observation");
        assert_eq!(state.topics[0].fields["known"], "Uses PostgreSQL");
    }
    #[test]
    fn independent_gaps_and_direct_closure() {
        let mut partial = change("Schema design");
        partial["state"] = json!("partial");
        partial["gaps"] = json!(["Who designed the schema?"]);
        let mut invalid = change("Index design");
        invalid["gaps"] = json!(["Who?"]);
        let state = analyze(vec![
            change("Database"),
            partial,
            invalid,
            change("Database!"),
        ]);
        assert_eq!(state.topics.len(), 2);
        assert!(state.memory["reviews"].is_null());
        assert!(!open(&state.topics[0]) && open(&state.topics[1]));
        assert_eq!(state.topics[0].fields["question"]["time"], "49:43");
        assert_eq!(state.topics[0].fields["evidence"]["time"], "49:59");
    }
    #[test]
    fn a_new_question_can_resume_an_automatically_deferred_topic() {
        let turns = vec![
            json!({"turn_id":1,"index":0,"speaker":"Ja","text":"Have you worked on retrieval?"}),
            json!({"turn_id":2,"index":1,"speaker":"Ja","text":"Let's come back to this later."}),
            json!({"turn_id":3,"index":2,"speaker":"Ja","text":"How did you verify the answers?"}),
        ];
        let mut original = MeetingTopics::default();
        merge(&mut original,&[],&turns,0..1,&json!({"changes":[
            {"title":"Retrieval","kind":"question","turn_id":1,"quote":"worked on retrieval",
             "question_text":"Have you worked on retrieval?","intent":"retrieval","question_turn_ids":[1],"state":"open"}
        ]}),Some("")).unwrap();
        let initial = original.topics.clone();
        let defer = json!({"changes":[{"id":initial[0].fields["id"], "kind":"question","turn_id":2,
             "quote":"come back to this later","intent":"retrieval","state":"deferred","known":"Return later."}]});
        merge(&mut original, &initial, &turns, 1..2, &defer, Some("")).unwrap();
        assert!(matches!(original.topics[0].status, TopicStatus::Deferred));
        assert_eq!(original.topics[0].fields.get("manual"), Some(&json!(false)));
        for manual in [Some(false), Some(true), None] {
            let mut board = original.clone();
            if manual == Some(true) {
                board.topics[0].fields.insert("manual".into(), json!(true));
            } else if manual.is_none() {
                board.topics[0].fields.remove("manual");
            }
            let before = board.topics.clone();
            let update = json!({"changes":[{"id":before[0].fields["id"],"kind":"question",
                "turn_id":3,"quote":"verify the answers","question_text":"How did you verify the answers?",
                "intent":"validation","question_turn_ids":[3],"state":"open"}]});
            let mut invalid = update.clone();
            invalid["changes"][0]["question_turn_ids"] = json!([999]);
            invalid["changes"][0]["opportunity"] =
                json!({"kind":"ask","text":"Who verified?","intent":"evaluator"});
            merge(&mut board, &before, &turns, 2..3, &invalid, Some("")).unwrap();
            assert_eq!(json!(board.topics), json!(before));
            assert!(super::super::opportunities::history(&board).is_empty());
            merge(&mut board, &before, &turns, 2..3, &update, Some("")).unwrap();
            let resumed = manual == Some(false);
            assert_eq!(open(&board.topics[0]), resumed);
            assert_eq!(board.topics[0].questions.len(), if resumed { 2 } else { 1 });
            assert!(!board.topics[0].questions[0].pending());
        }
    }

    #[test]
    fn a_later_answer_settles_an_automatically_deferred_topic_and_its_follow_up() {
        let turns = [
            ("Ada", "Who covers first aid? Who chairs?"),
            ("Ada", "Later. I will ask HR and print the maps."),
            ("Ada", "Maria covers first aid. Nobody chairs."),
            ("Speaker 1 (?)", "I can cover first aid."),
        ]
        .iter()
        .enumerate()
        .map(
            |(i, (speaker, text))| json!({"turn_id":i + 1,"index":i,"speaker":speaker,"text":text}),
        )
        .collect::<Vec<_>>();
        let question = |intent: &str, text: &str| {
            json!({"id":"item-1","title":"Safety","kind":"question","turn_id":1,
            "quote":text,"question_text":text,"intent":intent,"question_turn_ids":[1],"state":"open"})
        };
        let defer = |intent: &str| {
            json!({"id":"item-1","kind":"observation","turn_id":2,"quote":"Later.",
            "intent":intent,"state":"deferred","known":"Later"})
        };
        let outcomes = |board: &MeetingTopics| {
            let rows = super::super::tasks::context(board);
            assert_eq!(rows.len(), 2);
            [0, 1].map(|i| rows[i]["outcome"].clone())
        };
        let open_tasks = [Value::Null, Value::Null];
        for (sibling, state, quote) in [
            (false, "answered", "Maria covers first aid."),
            (false, "negative", "Nobody"),
            (true, "answered", "Maria covers first aid."),
        ] {
            let mut board = MeetingTopics::default();
            let mut asked = vec![question("first-aid", "Who covers first aid?")];
            asked[0]["id"] = Value::Null;
            let mut parked = vec![defer("first-aid")];
            if sibling {
                asked.push(question("chair", "Who chairs?"));
                parked.push(defer("chair"));
            }
            // The deferral parks the topic. Its follow-up is still recorded.
            parked.push(
                json!({"id":"item-1","kind":"action","turn_id":2,"quote":"ask HR",
                "text":"Ask HR","intent":"ask-hr","state":"open","follow_up":"first-aid"}),
            );
            // A separate commitment from the same turn is kept without a link,
            // whatever it claims about the question.
            parked.push(
                json!({"id":"item-1","kind":"action","turn_id":2,"quote":"print the maps",
                "text":"Print maps","intent":"first-aid","state":"open"}),
            );
            merge(
                &mut board,
                &[],
                &turns,
                0..1,
                &json!({"changes":asked}),
                Some(""),
            )
            .unwrap();
            let before = board.topics.clone();
            merge(
                &mut board,
                &before,
                &turns,
                1..2,
                &json!({"changes":parked}),
                Some(""),
            )
            .unwrap();
            assert!(matches!(board.topics[0].status, TopicStatus::Deferred));
            assert!(
                board.topics[0]
                    .questions
                    .iter()
                    .all(|q| q.state == AnswerState::Deferred)
            );
            board = serde_json::from_value(json!(board)).unwrap();
            let before = board.topics.clone();
            let id = super::super::tasks::context(&board)[0]["id"].clone();
            // A redundant action result cannot stand in for the answer.
            let data = json!({"changes":[{"id":"item-1","kind":"observation","turn_id":3,"quote":quote,
                    "intent":"first-aid","state":state,"known":quote,"gaps":[]}],
                "action_results":[{"id":id,"outcome":"completed","turn_id":3,"quote":quote}]});

            // A deferral by the user stays in force.
            let mut manual = board.clone();
            manual.topics[0].fields.insert("manual".into(), json!(true));
            let held = manual.topics.clone();
            merge(&mut manual, &held, &turns, 2..3, &data, Some("")).unwrap();
            assert_eq!(json!(manual.topics), json!(held));
            assert_eq!(outcomes(&manual), open_tasks);

            // So does one that only an unconfirmed speaker or another question settles.
            let mut provisional = data.clone();
            for row in ["changes", "action_results"] {
                provisional[row][0]["turn_id"] = json!(4);
                provisional[row][0]["quote"] = json!("I can cover first aid.");
            }
            let mut unknown = data.clone();
            unknown["changes"][0]["intent"] = json!("parking");
            for (range, refused) in [(3..4, provisional), (2..3, unknown)] {
                let mut other = board.clone();
                merge(&mut other, &before, &turns, range, &refused, Some("")).unwrap();
                assert_eq!(json!(other.topics), json!(before));
                assert_eq!(outcomes(&other), open_tasks);
            }

            merge(&mut board, &before, &turns, 2..3, &data, Some("")).unwrap();
            let topic = &board.topics[0];
            assert_eq!(json!(topic.questions[0].state), state);
            assert_eq!(topic.questions[0].answer.as_ref().unwrap()["turn_id"], 3);
            // A question still parked keeps the topic parked.
            let expected = if sibling { "deferred" } else { "covered" };
            assert_eq!(json!(topic.status), expected);
            assert_eq!(outcomes(&board), [json!("completed"), Value::Null]);

            // Asking again withdraws the answer.
            let before = board.topics.clone();
            let mut again = question("first-aid", "cover first aid");
            again["turn_id"] = json!(4);
            again["question_turn_ids"] = json!([4]);
            merge(
                &mut board,
                &before,
                &turns,
                3..4,
                &json!({"changes":[again]}),
                Some(""),
            )
            .unwrap();
            assert!(board.topics[0].questions[0].pending());
            assert_eq!(outcomes(&board), open_tasks);
        }
    }

    #[test]
    fn manual_state_wins_and_corrected_automatic_evidence_reopens() {
        let mut question = change("Schema");
        question["state"] = json!("open");
        let mut state = analyze(vec![change("Database"), question]);
        let before = state.topics.clone();
        state.topics[1].status = TopicStatus::Deferred;
        state.topics[1].fields.insert("manual".into(), json!(true));
        merge(
            &mut state,
            &before,
            &turns(),
            0..2,
            &json!({"phase":"discussion","changes":[change("Schema")]}),
            Some(""),
        )
        .unwrap();
        assert!(matches!(state.topics[1].status, TopicStatus::Deferred));
        let text = "[49:43] Ja · Which databases? Who designed the schema?\n[49:59] Ewa · I use PostgreSQL.";
        reconcile(&mut state, text);
        assert_eq!(state.topics[0].fields["evidence"]["speaker"], "Ewa");
        assert!(!open(&state.topics[0]));
        reconcile(&mut state, &text.replace("PostgreSQL", "MySQL"));
        assert!(open(&state.topics[0]));
        assert!(matches!(state.topics[1].status, TopicStatus::Deferred));
    }
    #[test]
    fn quoted_remote_evidence_is_independent_of_phase_and_goal() {
        let mut state = MeetingTopics::default();
        let mut remote = turns();
        remote[0]["speaker"] = json!("Ada");
        for phase in ["listening", "tangent", "discussion"] {
            merge(&mut state,&[],&remote,0..2,&json!({"phase":phase,"focus":"Now","purpose":"Old","changes":[change("Unrelated")]}), Some("")).unwrap();
            assert_eq!(state.topics.len(), 1);
            if phase == "listening" {
                assert_eq!(state.memory["purpose"], "Old");
            }
        }
        assert!(
            merge(
                &mut state,
                &[],
                &remote,
                0..2,
                &json!({"phase":"invalid","changes":[]}),
                Some("")
            )
            .is_none()
        );
    }
    #[test]
    fn listening_topics_keep_evidence_without_a_goal_and_update_in_place() {
        let mut state = MeetingTopics::default();
        let turns = vec![
            json!({"index":0,"turn_id":34,"speaker":"Ada","text":"The library opens on Tuesday."}),
            json!({"index":1,"turn_id":35,"speaker":"Ada","text":"The opening moved to Wednesday."}),
        ];
        let first = json!({"title":"Library opening","intent":"Track the opening date","turn":0,"quote":"opens on Tuesday","known":"Opening on Tuesday","state":"open","gaps":[]});
        let mut unsupported = first.clone();
        unsupported["title"] = json!("Unrelated");
        unsupported["quote"] = json!("never said");
        merge(
            &mut state,
            &[],
            &turns,
            0..1,
            &json!({"phase":"listening","changes":[unsupported,first]}),
            Some(""),
        )
        .unwrap();
        assert_eq!(state.topics.len(), 1);
        assert!(open(&state.topics[0]));
        assert_eq!(state.topics[0].fields["evidence"]["turn_id"], 34);
        let before = state.topics.clone();
        let update = json!({"id":before[0].fields["id"],"turn":1,"quote":"moved to Wednesday","known":"Opening on Wednesday","state":"partial","gaps":["At what time?"]});
        merge(
            &mut state,
            &before,
            &turns,
            1..2,
            &json!({"phase":"listening","changes":[update]}),
            Some(""),
        )
        .unwrap();
        assert_eq!(state.topics.len(), 1);
        assert_eq!(state.topics[0].fields["evidence"]["turn_id"], 35);
        assert_eq!(state.topics[0].detail, "At what time?");
    }
    #[test]
    fn quoted_negative_answer_closes_immediately() {
        let mut question = change("Design");
        question["state"] = json!("open");
        let mut state = analyze(vec![question]);
        let before = state.topics.clone();
        let mut turns = turns();
        turns.push(json!({"index":2,"speaker":"Adam","time":"50:18","text":"I did not."}));
        let changes = json!({"phase":"return","changes":[{"id":before[0].fields["id"],"state":"negative","turn":2,"known":"Someone else did","quote":"I did not."}]});
        merge(&mut state, &before, &turns, 2..3, &changes, Some("")).unwrap();
        assert_eq!(state.topics[0].fields["progress"], "negative");
        assert!(!open(&state.topics[0]));
    }
}
