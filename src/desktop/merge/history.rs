//! Timeline identity is the original source and quote, independent of the
//! current caption grouping or a later change to the transcript index.
use crate::store::{Kind, Topic};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn same(a: &Value, b: &Value) -> bool {
    a["turn_id"].is_u64() && a["turn_id"] == b["turn_id"] && a["quote"] == b["quote"]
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

pub(super) fn undo_shared(rows: &mut [Value], shared: &Value) {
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
        || topic
            .questions
            .iter()
            .flat_map(|q| q.sources.iter().chain(&q.answer))
            .any(|proof| same(proof, row))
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

/// A split or Undo already moved the current entries. Take their earlier
/// readings by ID, even when those were backed by a different quotation.
/// Legacy strings have no reliable owner and stay with the original topic.
pub(super) fn take(
    source: &mut Topic,
    target: &Topic,
    ids: &BTreeMap<String, String>,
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
        if let Some(list) = row.get_mut("revisions").and_then(Value::as_array_mut) {
            list.retain(|version| {
                let Some(id) = version["entry_id"].as_str().and_then(|id| ids.get(id)) else {
                    return true;
                };
                let mut copy = version.clone();
                copy["entry_id"] = json!(id);
                versions.push(copy);
                false
            });
            if list.is_empty() {
                row.as_object_mut().unwrap().remove("revisions");
            }
        }
        if versions.is_empty() && !cited(target, row) {
            return true;
        }
        let mut copy = proof(row);
        if !versions.is_empty() {
            copy["revisions"] = Value::Array(versions);
        }
        insert(&mut moved, copy);
        cited(source, row) || row["revisions"].is_array()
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

pub(super) fn anchor(topic: &mut Topic, rows: &[Value]) {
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

pub(in crate::desktop) fn split(source: &mut Topic, target: &mut Topic) {
    let ids = target
        .related
        .iter()
        .filter(|h| !h.entry_id.is_empty())
        .map(|h| (h.entry_id.clone(), h.entry_id.clone()))
        .collect();
    let rows = take(source, target, &ids);
    anchor(target, &rows);
    target.fields.insert("timeline".into(), Value::Array(rows));
}
