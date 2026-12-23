//! A board update is a sequence of topic records, individual utterances and
//! one message with the current controls. Speech stays in user messages.
use serde_json::{Value, json};
#[cfg(test)]
use std::path::Path;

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

pub(super) fn follows(prev: &Value, current: &Value) -> bool {
    let old = prev["transcript"].as_array().unwrap();
    let Some(next) = old
        .iter()
        .filter_map(|v| v["index"].as_u64())
        .max()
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
        session.invalidate("input_tokens");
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
