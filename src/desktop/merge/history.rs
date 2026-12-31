//! Timeline identity is the original source and quote, independent of the
//! current caption grouping or a later change to the transcript index.
use serde_json::{Value, json};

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
