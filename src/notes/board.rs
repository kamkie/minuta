//! A board update is a sequence of topic records, individual utterances and
//! one message with the current controls. Speech stays in user messages.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

// Topic records can contain long question and evidence histories. Keep
// changes to a known topic separate from the complete records for new IDs.
pub(super) const UPDATES: &str = "Each topic_updates entry applies to the topic with that id. Its set fields replace earlier values, including whole arrays. Its remove list names deleted fields. removed_topic_ids deletes entire topics.";

pub(super) fn topic_updates(data: &mut Value, previous: &Value) {
    let Some(topics) = data.get_mut("topics").and_then(Value::as_array_mut) else {
        return;
    };
    let mut updates = Vec::new();
    topics.retain(|topic| {
        let Some(id) = topic["id"].as_str().filter(|s| !s.is_empty()) else {
            return true;
        };
        let Some(old) = previous["topics"]
            .as_array()
            .and_then(|items| items.iter().find(|t| t["id"] == id))
        else {
            return true;
        };
        let mut set = topic.as_object().unwrap().clone();
        set.retain(|k, v| old.get(k) != Some(v));
        let remove = old
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| topic.get(k).is_none())
            .collect::<Vec<_>>();
        updates.push(json!({"id":id, "set":set, "remove":remove}));
        false
    });
    if topics.is_empty() {
        data.as_object_mut().unwrap().remove("topics");
    }
    if !updates.is_empty() {
        data["topic_updates"] = Value::Array(updates);
    }
}

pub(super) fn messages(mut data: Value) -> Vec<Value> {
    let mut messages = Vec::new();
    for key in ["topics", "topic_updates", "transcript"] {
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
    let instructions = format!(
        "{}\nEach update ends with first_new and current guidance. Combine transcript messages by turn_id and topic messages by id. Later versions replace earlier ones. {UPDATES} Omitted board and hint history fields are unchanged.",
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
        h.input.extend(update);
        h.snapshot = snapshot;
        body["input"] = Value::Array(h.input.clone());
        return true;
    }
    let mut input = vec![developer];
    input.extend(messages(snapshot.clone()));
    *history = Some(History {
        credential,
        dir: dir.into(),
        model: model.into(),
        snapshot,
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
        let updates = input[prior.len()..]
            .iter()
            .map(|m| serde_json::from_str::<Value>(m["content"].as_str().unwrap()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(updates.len(), 3);
        assert_eq!(
            updates[0]["topic_updates"],
            json!([{"id":"b","set":{"title":"New"},"remove":[]} ])
        );
        assert_eq!(updates[1]["transcript"], json!([data["transcript"][1]]));
        assert_eq!(updates[2]["removed_topic_ids"], json!(["a"]));
    }

    #[test]
    fn topic_updates_distinguish_deletion_from_null_and_replace_arrays() {
        let old = json!({"topics":[{"id":"a","title":"Keep","owner":"A","when":"Friday",
            "related":[{"id":1},{"id":2}]},{"id":"b","title":"Obsolete"}]});
        let mut current = json!({"topics":[{"id":"a","title":"Keep","owner":null,"related":[{"id":2}]},
            {"id":"c","title":"New"},{"title":"Unassigned"}]});
        topic_updates(&mut current, &old);
        assert_eq!(
            current["topics"],
            json!([{"id":"c","title":"New"},{"title":"Unassigned"}])
        );
        assert_eq!(
            current["topic_updates"],
            json!([{"id":"a","set":{"owner":null,"related":[{"id":2}]},"remove":["when"]}])
        );
        let user_messages = messages(current);
        assert_eq!(user_messages.len(), 4);
        assert!(user_messages.iter().all(|m| m["role"] == "user"));
        assert!(
            !serde_json::to_string(&user_messages)
                .unwrap()
                .contains("Keep")
        );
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
                "invalidate" => session.invalidate(),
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
