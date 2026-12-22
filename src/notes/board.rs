//! A board update is a sequence of topic records, individual utterances and
//! one message with the current controls. Speech stays in user messages.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

// About one socket checkpoint of added text. Refresh before the replay
// grows by another large board's worth of superseded state.
const MAX_UPDATE_BYTES: usize = 32 * 1024;

pub(super) fn messages(mut data: Value) -> Vec<Value> {
    let mut messages = Vec::new();
    for key in ["topics", "transcript"] {
        if let Some(items) = data.get_mut(key).and_then(Value::as_array_mut)
            && !items.is_empty()
        {
            for item in std::mem::take(items) {
                let text = json!({(key): [item]}).to_string();
                messages.push(json!({"role":"user","content":text}));
            }
            data.as_object_mut().unwrap().remove(key);
        }
    }
    messages.push(json!({"role":"user","content":data.to_string()}));
    messages
}

// A plan request has no socket parent. Replay the exact prior messages,
// then append only the changes. Keep the current snapshot for recovery.
pub(super) struct History {
    credential: [u8; 32],
    dir: PathBuf,
    model: String,
    snapshot: Value,
    input: Vec<Value>,
    growth: usize,
}

impl History {
    fn follows(&self, current: &Value) -> bool {
        let prev = &self.snapshot;
        let old = prev["transcript"].as_array().unwrap();
        let Some(next) = old
            .last()
            .and_then(|v| v["index"].as_u64())
            .and_then(|i| i.checked_add(1))
        else {
            return false;
        };
        // Refreshes, corrections and replaced private context start a clean history.
        current["first_new"] == next
            && current["transcript"]
                .as_array()
                .unwrap()
                .iter()
                .take_while(|t| t["index"].as_u64().is_some_and(|i| i < next))
                .all(|t| old.contains(t))
            && [
                "[My note]",
                "requirements",
                "goal",
                "last_qa",
                "spoken_notes",
            ]
            .iter()
            .all(|key| current.get(key) == prev.get(key))
    }
}

pub(super) fn http(body: &mut Value, key: &str, dir: &Path, history: &mut Option<History>) {
    let snapshot: Value = serde_json::from_str(body["input"].as_str().unwrap()).unwrap();
    let task = body
        .as_object_mut()
        .unwrap()
        .remove("instructions")
        .unwrap();
    let instructions = format!(
        "{}\nEach update ends with first_new and current guidance. Combine transcript messages by turn_id and topic messages by id. Later versions replace earlier ones. Omitted board and hint history fields are unchanged.",
        task.as_str().unwrap()
    );
    let developer = json!({"role":"developer","content":instructions});
    let credential: [u8; 32] = Sha256::digest(key.as_bytes()).into();
    let model = body["model"].as_str().unwrap();
    if let Some(h) = history.as_mut()
        && h.credential == credential
        && h.dir == dir
        && h.model == model
        && h.input.first() == Some(&developer)
        && h.follows(&snapshot)
    {
        let mut delta = snapshot.clone();
        super::socket::compact("board", &mut delta, &h.snapshot);
        let update = messages(delta);
        let bytes = update
            .iter()
            .map(|m| m["content"].as_str().unwrap().len())
            .sum::<usize>();
        if h.growth + bytes <= MAX_UPDATE_BYTES {
            h.growth += bytes;
            h.input.extend(update);
            h.snapshot = snapshot;
            body["input"] = Value::Array(h.input.clone());
            return;
        }
    }
    let mut input = vec![developer];
    input.extend(messages(snapshot.clone()));
    *history = Some(History {
        credential,
        dir: dir.into(),
        model: model.into(),
        snapshot,
        input: input.clone(),
        growth: 0,
    });
    body["input"] = Value::Array(input);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::Session;

    fn snapshot(first: usize, latest: &str) -> Value {
        let data = json!({
            "first_new":first, "guidance":{"live_hints":true},
            "topics":[{"id":"a","title":"Stable"},{"id":"b","title":latest}],
            "transcript":(0..=first).map(|i|json!({"index":i,"turn_id":i+1,"text":i.to_string()})).collect::<Vec<_>>(),
        });
        json!({"model":"gpt-6.1-terra","instructions":"task","input":data.to_string()})
    }

    fn send(session: &Session, mut body: Value, key: &str, dir: &str) -> Value {
        session.plan_request("memory", key, Path::new(dir), &mut body);
        body
    }

    #[test]
    fn changed_and_removed_topics_travel_with_current_controls() {
        let s = Session::default();
        let seed = send(&s, snapshot(0, "Old"), "token", "one");
        let mut body = snapshot(1, "New");
        let mut data: Value = serde_json::from_str(body["input"].as_str().unwrap()).unwrap();
        data["topics"].as_array_mut().unwrap().remove(0);
        body["input"] = json!(data.to_string());
        let next = send(&s, body, "token", "one");
        assert_eq!(seed["prompt_cache_key"], next["prompt_cache_key"]);
        let prior = seed["input"].as_array().unwrap();
        let input = next["input"].as_array().unwrap();
        assert!(input.starts_with(prior));
        let updates = input[prior.len()..]
            .iter()
            .map(|m| serde_json::from_str::<Value>(m["content"].as_str().unwrap()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(updates.len(), 3);
        assert_eq!(updates[0]["topics"], data["topics"]);
        assert_eq!(updates[1]["transcript"], json!([data["transcript"][1]]));
        assert_eq!(updates[2]["removed_topic_ids"], json!(["a"]));
    }

    #[test]
    fn stale_or_oversized_plan_history_restarts_with_current_input() {
        for reason in [
            "invalidate",
            "correction",
            "note",
            "model",
            "account",
            "path",
            "instructions",
            "size",
            "cursor",
        ] {
            let session = Session::default();
            let seed = send(&session, snapshot(0, "Obsolete"), "token", "one");
            let mut body = snapshot(1, "Current");
            let mut data: Value = serde_json::from_str(body["input"].as_str().unwrap()).unwrap();
            match reason {
                "invalidate" => session.invalidate(),
                "correction" => data["transcript"][0]["text"] = json!("corrected"),
                "note" => data["[My note]"] = json!("private"),
                "model" => body["model"] = json!("another"),
                "instructions" => body["instructions"] = json!("new"),
                "size" => data["guidance"]["current"] = json!("x".repeat(MAX_UPDATE_BYTES)),
                "cursor" => data["first_new"] = json!(0),
                _ => {}
            }
            body["input"] = json!(data.to_string());
            let key = if reason == "account" {
                "other"
            } else {
                "token"
            };
            let dir = if reason == "path" { "two" } else { "one" };
            let result = send(&session, body.clone(), key, dir);
            assert_eq!(
                result,
                send(&Session::default(), body, key, dir),
                "{reason}"
            );
            if reason == "path" {
                assert_ne!(result["prompt_cache_key"], seed["prompt_cache_key"]);
            }
        }
    }
}
