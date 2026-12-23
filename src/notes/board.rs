//! A board update is a sequence of topic records, individual utterances and
//! one message with the current controls. Speech stays in user messages.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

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

// An HTTP fallback has no socket parent. Replay the exact prior messages,
// then append only the changes. Keep the current snapshot for recovery.
pub(super) struct History {
    credential: [u8; 32],
    dir: PathBuf,
    model: String,
    snapshot: Value,
    board: super::events::State,
    input: Vec<Value>,
}

impl History {
    // Private questions read the live session without advancing its speech cursor.
    pub(super) fn question(&self, body: &mut Value, key: &str, dir: &Path) -> bool {
        let credential: [u8; 32] = Sha256::digest(key.as_bytes()).into();
        if self.credential != credential || self.dir != dir || body["model"] != self.model {
            return false;
        }
        let current = body["input"].take();
        let data = current
            .as_str()
            .or_else(|| current[0]["content"][0]["text"].as_str())
            .and_then(|text| serde_json::from_str::<Value>(text).ok());
        if !data.is_some_and(|d| {
            ["[My note]", "requirements", "goal", "private_direction"]
                .iter()
                .all(|k| d.get(k) == self.snapshot.get(k))
        }) {
            body["input"] = current;
            return false;
        }
        let mut input = self.input.clone();
        let task = body
            .as_object_mut()
            .unwrap()
            .remove("instructions")
            .unwrap();
        input.push(json!({"role":"developer","content":format!("Switch to private Q&A for this turn. Answer the latest question in prose using the meeting so far. The final message contains the current snapshot. {}",task.as_str().unwrap())}));
        if let Value::Array(messages) = current {
            input.extend(messages);
        } else {
            input.push(json!({"role":"user","content":current}));
        }
        body["input"] = Value::Array(input);
        true
    }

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
            && ["[My note]", "requirements", "goal", "spoken_notes"]
                .iter()
                .all(|key| current.get(key) == prev.get(key))
    }
}

pub(super) fn http(body: &mut Value, key: &str, dir: &Path, history: &mut Option<History>) -> bool {
    let snapshot: Value = serde_json::from_str(body["input"].as_str().unwrap()).unwrap();
    let task = body
        .as_object_mut()
        .unwrap()
        .remove("instructions")
        .unwrap();
    let instructions = format!("{}\n{}", task.as_str().unwrap(), super::events::SCHEMA);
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
        let (board, update) = super::events::batch(&snapshot, Some((&h.snapshot, &h.board)));
        h.board = board;
        h.input.extend(update);
        h.snapshot = snapshot;
        body["input"] = Value::Array(h.input.clone());
        return true;
    }
    let mut input = vec![developer];
    let (board, seed) = super::events::batch(&snapshot, None);
    input.extend(seed);
    *history = Some(History {
        credential,
        dir: dir.into(),
        model: model.into(),
        snapshot,
        board,
        input: input.clone(),
    });
    body["input"] = Value::Array(input);
    false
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
    fn meeting_session_keeps_large_updates_and_forks_private_questions() {
        let session = Session::default();
        let seed = send(&session, snapshot(0, "Initial"), "token", "one");
        let next = send(&session, snapshot(1, &"a".repeat(40000)), "token", "one");
        let history = next["input"].as_array().unwrap();
        assert!(history.starts_with(seed["input"].as_array().unwrap()));
        let mut question = json!({"model":"gpt-6.1-terra","instructions":"answer","input":json!({"question":"Find our risk"}).to_string()});
        let mut other = question.clone();
        assert!(!session.plan_request("ask", "other", Path::new("one"), &mut other));
        assert!(other["input"].is_string());
        assert!(session.plan_request("ask", "token", Path::new("one"), &mut question));
        assert!(question["input"].as_array().unwrap().starts_with(history));
        assert!(
            question["input"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()
                .to_string()
                .contains("Find our risk")
        );
        let more = send(&session, snapshot(2, "Next"), "token", "one");
        assert!(more["input"].as_array().unwrap().starts_with(history));
        assert!(!more.to_string().contains("Find our risk"));
        session.plan_usage(crate::pricing::LONG_CONTEXT_INPUT);
        assert_eq!(
            send(&session, snapshot(3, "Current"), "token", "one"),
            send(&Session::default(), snapshot(3, "Current"), "token", "one")
        );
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
        let updates = &input[prior.len()..];
        assert_eq!(updates.len(), 2);
        assert_eq!(updates[0]["content"], r#"T[2,1,null,"1",null]"#);
        let batch = updates[1]["content"].as_str().unwrap();
        assert!(batch.contains(r#"P["b",{"title":"New"}]"#));
        assert!(batch.contains(r#"P["a",{"$delete":true}]"#));
        assert!(batch.ends_with(r#"B[1,"auto"]"#));
    }

    #[test]
    fn stale_plan_history_restarts_with_current_input() {
        for reason in [
            "invalidate",
            "correction",
            "note",
            "model",
            "account",
            "path",
            "instructions",
            "cursor",
        ] {
            let session = Session::default();
            let seed = send(&session, snapshot(0, "Obsolete"), "token", "one");
            let mut body = snapshot(1, "Current");
            let mut data: Value = serde_json::from_str(body["input"].as_str().unwrap()).unwrap();
            match reason {
                "invalidate" => session.invalidate("test"),
                "correction" => data["transcript"][0]["text"] = json!("corrected"),
                "note" => data["[My note]"] = json!("private"),
                "model" => body["model"] = json!("another"),
                "instructions" => body["instructions"] = json!("new"),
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
