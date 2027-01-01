//! Timeline identity is the original source and quote, independent of the
//! current caption grouping or a later change to the transcript index.
use crate::store::{Highlight, Kind, SpokenQuestion, Topic};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(in crate::desktop) fn same(a: &Value, b: &Value) -> bool {
    a["quote"] == b["quote"]
        && match (a["turn_id"].as_u64(), b["turn_id"].as_u64()) {
            (Some(left), Some(right)) => left == right,
            (None, None) => a["index"].is_u64() && a["index"] == b["index"],
            _ => false,
        }
}

/// Return only the additions, so Undo leaves existing and later readings alone.
pub(super) fn append(row: &mut Value, incoming: &Value) -> Vec<Value> {
    let mut added = Vec::new();
    for revision in incoming["revisions"].as_array().into_iter().flatten() {
        if !row["revisions"].is_array() {
            row["revisions"] = json!([]);
        }
        let revisions = row["revisions"].as_array_mut().unwrap();
        if !revisions.contains(revision) {
            revisions.push(revision.clone());
            added.push(revision.clone());
        }
    }
    added
}

fn undo_shared(rows: &mut [Value], shared: &Value) {
    for delta in shared.as_array().into_iter().flatten() {
        let Some(row) = rows.iter_mut().find(|row| same(row, delta)) else {
            continue;
        };
        if let Some(revisions) = row.get_mut("revisions").and_then(Value::as_array_mut) {
            for added in delta["revisions"].as_array().into_iter().flatten() {
                if let Some(i) = revisions.iter().position(|v| v == added) {
                    revisions.remove(i);
                }
            }
            if revisions.is_empty() {
                row.as_object_mut().unwrap().remove("revisions");
            }
        }
    }
}

fn cited(topic: &Topic, row: &Value) -> bool {
    topic
        .related
        .iter()
        .any(|h| row["turn_id"] == h.turn_id && row["quote"] == h.quote)
        || answers(&topic.questions, row)
}

fn insert(timeline: &mut Vec<Value>, row: Value) {
    if let Some(found) = timeline.iter_mut().find(|r| same(r, &row)) {
        append(found, &row);
    } else {
        timeline.push(row);
    }
}

fn proof(row: &Value) -> Value {
    let mut copy = row.clone();
    if let Some(fields) = copy.as_object_mut() {
        fields.remove("revisions");
    }
    copy
}

/// Earlier readings that predate consolidation belong only to the topic
/// that recorded them. Save only those attached to a folded entry.
pub(super) fn prior_versions(
    rows: &[Value],
    folded: &[String],
    questions: &BTreeMap<String, String>,
) -> Vec<Value> {
    let mut prior = Vec::new();
    for row in rows {
        let Some(versions) = row["revisions"].as_array() else {
            continue;
        };
        let owned = versions
            .iter()
            .filter(|v| {
                folded.iter().any(|id| v["entry_id"] == *id)
                    || questions.values().any(|id| v["question_id"] == *id)
            })
            .collect::<Vec<_>>();
        if !owned.is_empty() {
            prior.push(json!({"turn_id":row["turn_id"],"index":row["index"],
                "quote":row["quote"],"revisions":owned}));
        }
    }
    prior
}

// Keep superseded answer citations attached to the question across later moves.
pub(in crate::desktop) fn remember_answer(topic: &mut Topic, n: usize) {
    let question = &topic.questions[n];
    if !question.question_id.is_empty()
        && let Some(answer) = &question.answer
        && let Some(row) = topic
            .fields
            .get_mut("timeline")
            .and_then(Value::as_array_mut)
            .and_then(|rows| rows.iter_mut().find(|row| same(row, answer)))
    {
        append(
            row,
            &json!({"revisions":[{"question_id":question.question_id}]}),
        );
    }
}

// Older boards could record a later question's intent without replacing
// the answer on the card. Use intent only to break ties on the same value.
fn projected_answer(topic: &Topic) -> Option<usize> {
    let evidence = topic.fields.get("evidence")?;
    topic
        .questions
        .iter()
        .enumerate()
        .filter(|(_, q)| {
            q.answer.as_ref().is_some_and(|proof| same(proof, evidence))
                && topic.detail == detail(q)
                // Older gaps-only projections retained the previous answer's known value.
                && ((q.known.is_empty() && !q.gaps.is_empty())
                    || topic.fields.get("known").is_none_or(|value| *value == q.known))
        })
        .max_by_key(|(_, q)| topic.fields.get("intent").is_some_and(|id| *id == q.intent))
        .map(|(i, _)| i)
}

pub(in crate::desktop) fn withdraw_answer(topic: &mut Topic, n: usize) {
    remember_answer(topic, n);
    let q = &topic.questions[n];
    let Some(answer) = &q.answer else { return };
    if !topic
        .fields
        .get("evidence")
        .is_some_and(|e| same(e, answer))
    {
        return;
    }
    let owner = projected_answer(topic);
    if let Some((i, _)) = topic.questions.iter().enumerate().find(|(i, other)| {
        *i != n
            && other
                .answer
                .as_ref()
                .is_some_and(|proof| same(proof, answer))
    }) {
        if let Some(owner) = owner {
            project_answer(topic, if owner == n { i } else { owner });
        }
        return;
    }
    if owner == Some(n)
        || topic
            .fields
            .get("known")
            .is_some_and(|known| *known == q.known)
    {
        topic.fields.remove("known");
    }
    if topic.detail == q.known || topic.detail == q.gaps.join(" · ") {
        topic.detail.clear();
    }
    if topic.fields.get("gaps") == Some(&json!(q.gaps)) {
        topic.fields.remove("gaps");
    }
    if let Some(asked) = q.sources.last() {
        topic.fields.insert("evidence".into(), asked.clone());
        topic.fields.insert("kind".into(), json!(Kind::Question));
        topic.quote = asked["quote"].as_str().unwrap_or_default().into();
    } else {
        topic.fields.remove("evidence");
        topic.quote.clear();
    }
}

fn answers(questions: &[SpokenQuestion], row: &Value) -> bool {
    questions
        .iter()
        .flat_map(|q| q.sources.iter().chain(&q.answer))
        .any(|proof| same(proof, row))
}

// A folded pair shared text, turn and kind at merge time. Older journals
// recorded only that match, so retain independent task details in that case.
pub(super) fn folded_fact(
    original: &Highlight,
    current: &Highlight,
    snapshot: &Value,
) -> Highlight {
    let mut fact = original.clone();
    fact.entry_id.clone_from(&current.entry_id);
    fact.text.clone_from(&current.text);
    fact.kind = current.kind;
    if current.turn_id != original.turn_id
        || current.text != original.text
        || snapshot["quote"] == original.quote
    {
        fact.turn_id = current.turn_id;
        fact.quote.clone_from(&current.quote);
    }
    if let Ok(before) = serde_json::from_value::<Highlight>(snapshot.clone()) {
        if before.owner != current.owner {
            fact.owner.clone_from(&current.owner);
        }
        if before.deadline != current.deadline {
            fact.deadline.clone_from(&current.deadline);
        }
        if before.intent != current.intent {
            fact.intent.clone_from(&current.intent);
        }
    }
    fact
}

pub(super) fn answer_fields(topic: &Topic) -> Value {
    let owner = projected_answer(topic)
        .map(|i| &topic.questions[i])
        .or_else(|| {
            topic.questions.iter().find(|q| {
                topic.fields.get("intent").is_some_and(|id| *id == q.intent)
                    && topic
                        .fields
                        .get("evidence")
                        .is_some_and(|e| answers(std::slice::from_ref(q), e))
            })
        });
    json!({
        "question_id": owner.map(|q| &q.question_id).filter(|id| !id.is_empty()),
        "known": topic.fields.get("known"),
        "gaps": topic.fields.get("gaps"),
        "intent": owner.map(|q| json!(q.intent)).or_else(|| topic.fields.get("intent").cloned()),
        "detail": topic.detail,
        "evidence": topic.fields.get("evidence"),
        "quote": topic.quote,
        "kind": topic.fields.get("kind")
    })
}

pub(super) fn same_content(old: &SpokenQuestion, q: &SpokenQuestion) -> bool {
    old.state == q.state && old.known == q.known && old.gaps == q.gaps
}

// Earlier journals marked explicit withdrawals on the answer citation.
pub(super) fn legacy_withdrawal(topic: &Topic, entry: &Value, id: &str) -> bool {
    let marked = |row: &Value| {
        row["revisions"].as_array().is_some_and(|versions| {
            versions
                .iter()
                .any(|v| v["question_id"] == id && v["withdrawn"] == true)
        })
    };
    topic
        .fields
        .get("timeline")
        .and_then(Value::as_array)
        .is_some_and(|rows| {
            rows.iter().any(|row| {
                marked(row)
                    && !["prior", "shared", "evidence"].iter().any(|key| {
                        entry[*key]
                            .as_array()
                            .is_some_and(|list| list.iter().any(|r| same(row, r) && marked(r)))
                    })
            })
        })
}

fn same_answer(old: &SpokenQuestion, q: &SpokenQuestion) -> bool {
    same_content(old, q)
        && match (&old.answer, &q.answer) {
            (Some(a), Some(b)) => same(a, b),
            (None, None) => true,
            _ => false,
        }
}

fn detail(q: &SpokenQuestion) -> String {
    if q.gaps.is_empty() {
        q.known.clone()
    } else {
        q.gaps.join(" · ")
    }
}

fn project_answer(topic: &mut Topic, i: usize) {
    let q = &topic.questions[i];
    topic.fields.insert("intent".into(), json!(q.intent));
    topic.fields.insert("known".into(), json!(q.known));
    topic.fields.insert("gaps".into(), json!(q.gaps));
    topic.detail = detail(q);
    if let Some(answer) = &q.answer {
        topic.fields.insert("evidence".into(), answer.clone());
        topic.quote = answer["quote"].as_str().unwrap_or_default().into();
        let kind = if q.state == crate::store::AnswerState::Deferred {
            Kind::Deferred
        } else {
            Kind::Observation
        };
        topic.fields.insert("kind".into(), json!(kind));
    }
}

pub(super) fn return_question(source: &mut Topic, i: usize, current: SpokenQuestion) {
    let owner = projected_answer(source);
    let old = std::mem::replace(&mut source.questions[i], current);
    let q = &source.questions[i];
    if same_answer(&old, q) {
        return;
    }
    source.fields.remove("summary");
    let owns_card = match owner {
        Some(index) => index == i,
        None => {
            !old.intent.is_empty()
                && source
                    .fields
                    .get("intent")
                    .is_some_and(|id| *id == old.intent)
        }
    };
    if owns_card {
        project_answer(source, i);
    }
}

// Identify the card before partitioning questions. A legacy intent can
// describe a later open question while the card shows an earlier answer.
pub(in crate::desktop) fn card_owner(topic: &Topic) -> Option<Value> {
    projected_answer(topic)
        .map(|i| &topic.questions[i])
        .or_else(|| {
            let intent = topic.fields.get("intent")?;
            topic
                .questions
                .iter()
                .find(|q| !q.intent.is_empty() && *intent == q.intent)
        })
        .map(super::asked)
}

// Return the departing owner's position so its new card can show the answer.
fn detach_answer(
    topic: &mut Topic,
    leaving: &[SpokenQuestion],
    before: &Value,
    owner: Option<Value>,
) -> Option<usize> {
    let owner = owner?;
    if topic.questions.iter().any(|q| super::asked(q) == owner) {
        return None;
    }
    let index = leaving.iter().position(|q| super::asked(q) == owner)?;
    let q = &leaving[index];
    if let Some(answer) = &q.answer
        && let Some(i) = topic.questions.iter().position(|kept| {
            kept.answer
                .as_ref()
                .is_some_and(|proof| same(proof, answer))
        })
    {
        project_answer(topic, i);
        return Some(index);
    }
    // The journal tells us which question used to supply the card. Its
    // answer may have changed before the departing question took its place.
    let mut before = before.clone();
    if let Some(kept) = topic.questions.iter().find(|q| {
        // Older journals have no owner ID. An intent alone can point at
        // a different open question, so require a matching citation too.
        if let Some(id) = before["question_id"].as_str() {
            q.question_id == id
        } else {
            before["intent"] == q.intent && answers(std::slice::from_ref(q), &before["evidence"])
        }
    }) {
        before["known"] = json!(kept.known);
        before["gaps"] = json!(kept.gaps);
        before["detail"] = json!(detail(kept));
        if let Some(proof) = kept.answer.as_ref().or_else(|| kept.sources.last()) {
            before["evidence"] = proof.clone();
            before["quote"] = proof["quote"].clone();
            before["kind"] = json!(match kept.state {
                crate::store::AnswerState::Open => Kind::Question,
                crate::store::AnswerState::Deferred => Kind::Deferred,
                _ => Kind::Observation,
            });
        }
    }
    let mut keys = vec!["intent"];
    if q.answer.is_some() && topic.detail == detail(q)
        || topic
            .fields
            .get("known")
            .is_some_and(|known| *known == q.known)
    {
        keys.push("known");
    }
    if topic.fields.get("gaps") == Some(&json!(q.gaps)) {
        keys.push("gaps");
    }
    if topic.detail == q.known || topic.detail == q.gaps.join(" · ") {
        topic.detail = before["detail"].as_str().unwrap_or_default().into();
    }
    if topic
        .fields
        .get("evidence")
        .is_some_and(|e| answers(leaving, e))
        && cited(topic, &before["evidence"])
    {
        keys.extend(["evidence", "kind"]);
        topic.quote = before["quote"].as_str().unwrap_or_default().into();
    }
    for key in keys {
        if before[key].is_null() {
            topic.fields.remove(key);
        } else {
            topic.fields.insert(key.into(), before[key].clone());
        }
    }
    q.answer.as_ref().map(|_| index)
}

/// A split or Undo already moved the current entries. Take their earlier
/// readings by ID, even when those were backed by a different quotation.
/// Legacy strings have no reliable owner and stay with the original topic.
fn take(
    source: &mut Topic,
    ids: &BTreeMap<String, String>,
    questions: &BTreeMap<String, String>,
    prior: &Value,
    current: impl Fn(&Value) -> bool,
    keep: impl Fn(&Value) -> bool,
) -> Vec<Value> {
    let mut moved = Vec::new();
    let mut rows = source
        .fields
        .get_mut("timeline")
        .and_then(Value::as_array_mut)
        .map(std::mem::take)
        .unwrap_or_default();
    if let Some(anchor) = source.fields.get_mut("evidence") {
        insert(&mut rows, anchor.clone());
        *anchor = proof(anchor);
    }
    rows.retain_mut(|row| {
        let mut versions = Vec::new();
        let before = prior
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| same(r, row))
            .and_then(|r| r["revisions"].as_array());
        if let Some(list) = row.get_mut("revisions").and_then(Value::as_array_mut) {
            list.retain(|version| {
                if before.is_some_and(|list| list.contains(version)) {
                    return true;
                }
                let (key, map) = if version["question_id"].is_string() {
                    ("question_id", questions)
                } else {
                    ("entry_id", ids)
                };
                let Some(id) = version[key].as_str().and_then(|id| map.get(id)) else {
                    return true;
                };
                let mut copy = version.clone();
                copy[key] = json!(id);
                versions.push(copy);
                source
                    .related
                    .iter()
                    .any(|h| version["entry_id"] == h.entry_id)
                    || source
                        .questions
                        .iter()
                        .any(|q| version["question_id"] == q.question_id)
            });
            if list.is_empty() {
                row.as_object_mut().unwrap().remove("revisions");
            }
        }
        if versions.is_empty() && !current(row) {
            return true;
        }
        let mut copy = proof(row);
        if !versions.is_empty() {
            copy["revisions"] = Value::Array(versions);
        }
        insert(&mut moved, copy);
        cited(source, row) || row["revisions"].is_array() || keep(row)
    });
    if source
        .fields
        .get("evidence")
        .is_some_and(|e| !cited(source, e) && moved.iter().any(|r| same(e, r)))
    {
        anchor(source, &rows);
    }
    source.fields.insert("timeline".into(), Value::Array(rows));
    moved.sort_by_key(|row| row["index"].as_u64());
    moved
}

fn anchor(topic: &mut Topic, rows: &[Value]) {
    if let Some(row) = rows.iter().rev().find(|row| cited(topic, row)) {
        topic.fields.insert("evidence".into(), proof(row));
        topic.quote = row["quote"].as_str().unwrap_or_default().into();
        let kind = topic
            .related
            .iter()
            .find(|h| row["turn_id"] == h.turn_id && row["quote"] == h.quote)
            .map_or(Kind::Question, |h| h.kind);
        topic.fields.insert("kind".into(), json!(kind));
    } else {
        topic.fields.remove("evidence");
        topic.quote.clear();
    }
}

pub(in crate::desktop) fn split(source: &mut Topic, target: &mut Topic, owner: Option<Value>) {
    let moved = detach_answer(source, &target.questions, &Value::Null, owner);
    let ids = target
        .related
        .iter()
        .filter(|h| !h.entry_id.is_empty())
        .map(|h| (h.entry_id.clone(), h.entry_id.clone()))
        .collect();
    let rows = take(
        source,
        &ids,
        &question_ids(&target.questions),
        &Value::Null,
        |row| cited(target, row),
        |_| false,
    );
    if let Some(i) = moved {
        project_answer(target, i);
    } else {
        anchor(target, &rows);
    }
    target.fields.insert("timeline".into(), Value::Array(rows));
}

fn question_ids(questions: &[SpokenQuestion]) -> BTreeMap<String, String> {
    questions
        .iter()
        .filter(|q| !q.question_id.is_empty())
        .map(|q| (q.question_id.clone(), q.question_id.clone()))
        .collect()
}

/// Remove snapshot readings that have since been split out or retracted.
pub(super) fn discard(
    source: &mut Topic,
    gone: &[Highlight],
    elsewhere: &[SpokenQuestion],
    owner: Option<Value>,
) {
    detach_answer(source, elsewhere, &Value::Null, owner);
    let ids = gone
        .iter()
        .map(|h| (h.entry_id.clone(), h.entry_id.clone()))
        .collect();
    take(
        source,
        &ids,
        &question_ids(elsewhere),
        &Value::Null,
        |row| {
            answers(elsewhere, row)
                || gone
                    .iter()
                    .any(|h| row["turn_id"] == h.turn_id && row["quote"] == h.quote)
        },
        |_| false,
    );
    source.fields.remove("summary");
}

pub(super) fn restore(
    source: &mut Topic,
    dest: &mut Topic,
    entry: &Value,
    owner: Option<Value>,
    returned: &BTreeMap<String, String>,
    questions: &BTreeMap<String, String>,
) {
    let leaving = source
        .questions
        .iter()
        .filter(|q| questions.values().any(|id| *id == q.question_id))
        .cloned()
        .collect::<Vec<_>>();
    if let Some(i) = detach_answer(dest, &leaving, &entry["answer_fields"], owner)
        && projected_answer(source).is_none()
        && let Some(n) = source
            .questions
            .iter()
            .position(|q| q.question_id == leaving[i].question_id)
    {
        project_answer(source, n);
    }
    let mut rows = dest
        .fields
        .get_mut("timeline")
        .and_then(Value::as_array_mut)
        .map(std::mem::take)
        .unwrap_or_default();
    undo_shared(&mut rows, &entry["shared"]);
    // The source snapshot already has these readings. Strip the imported
    // versions before transferring revisions recorded since the merge.
    undo_shared(&mut rows, &entry["evidence"]);
    let imported = |row: &Value| {
        entry["evidence"]
            .as_array()
            .is_some_and(|list| list.iter().any(|v| same(v, row)))
    };
    rows.retain(|row| !imported(row) || cited(dest, row) || row["revisions"].is_array());
    dest.fields.insert("timeline".into(), Value::Array(rows));
    if returned.is_empty() && questions.is_empty() {
        return;
    }
    let current = |row: &Value| {
        answers(&leaving, row)
            || source.related.iter().any(|h| {
                row["turn_id"] == h.turn_id
                    && row["quote"] == h.quote
                    && returned.values().any(|id| *id == h.entry_id)
            })
    };
    let moved = take(dest, returned, questions, &entry["prior"], current, |row| {
        entry["shared"]
            .as_array()
            .is_some_and(|list| list.iter().any(|v| same(v, row)))
    });
    let mut restored = source
        .fields
        .get_mut("timeline")
        .and_then(Value::as_array_mut)
        .map(std::mem::take)
        .unwrap_or_default();
    for row in moved {
        insert(&mut restored, row);
    }
    restored.sort_by_key(|row| row["index"].as_u64());
    if source
        .fields
        .get("evidence")
        .is_none_or(|e| !cited(source, e))
    {
        anchor(source, &restored);
    }
    source
        .fields
        .insert("timeline".into(), Value::Array(restored));
}
