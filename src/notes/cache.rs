//! Optional explicit cache for older Gemini models. Gemini 4 caches implicitly.
use super::{Client, Duration, Value, json};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone, Default)]
pub struct GeminiCache(Arc<Mutex<Option<Entry>>>);
struct Entry {
    account: [u8; 32],
    prefix: Value,
    started: Instant,
    name: Option<String>,
    attempted: bool,
}

impl GeminiCache {
    // Board requests cache the instructions and goal. Legacy hint replays also
    // have three complete transcript blocks. Upload only on a repeated prefix.
    pub(super) fn apply(
        &self,
        client: &Client,
        key: &str,
        model: &str,
        mode: &str,
        body: &mut Value,
    ) -> Option<Value> {
        if !(model.starts_with("gemini-2.5-")
            || model.starts_with("gemini-3-")
            || model.starts_with("gemini-3."))
        {
            return None;
        }
        let parts = body["contents"][0]["parts"].as_array()?;
        let count = match mode {
            "memory" if parts.len() == 2 => 1,
            "hint" if parts.len() >= 6 => 4,
            _ => return None,
        };
        let account: [u8; 32] = Sha256::digest(key.as_bytes()).into();
        let prefix = json!({"model":format!("models/{model}"),"systemInstruction":body["systemInstruction"],"contents":[{"role":"user","parts":&parts[..count]}],"ttl":"300s"});
        let mut slot = self.0.lock().unwrap();
        if slot.as_ref().is_none_or(|e| {
            e.account != account
                || e.prefix != prefix
                || e.started.elapsed() >= Duration::from_secs(270)
        }) {
            *slot = Some(Entry {
                account,
                prefix,
                started: Instant::now(),
                name: None,
                attempted: false,
            });
            return None;
        }
        let entry = slot.as_mut().unwrap();
        if let Some(name) = &entry.name {
            let original = body.clone();
            body["cachedContent"] = json!(name);
            body.as_object_mut().unwrap().remove("systemInstruction");
            body["contents"][0]["parts"]
                .as_array_mut()
                .unwrap()
                .drain(..count);
            return Some(original);
        } else if !entry.attempted {
            entry.attempted = true;
            let cache = Arc::downgrade(&self.0);
            let request = client
                .post("https://generativelanguage.googleapis.com/v1beta/cachedContents")
                .timeout(Duration::from_secs(12))
                .header("x-goog-api-key", key)
                .json(&prefix);
            tokio::spawn(async move {
                if let Ok(response) = request.send().await
                    && response.status().is_success()
                    && let Ok(data) = response.json::<Value>().await
                    && let Some(name) = data["name"].as_str()
                    && let Some(slot) = cache.upgrade()
                    && let Some(current) = slot.lock().unwrap().as_mut()
                    && current.account == account
                    && current.prefix == prefix
                {
                    current.name = Some(name.into());
                }
            });
        }
        None
    }
    pub(super) fn invalidate(&self) {
        *self.0.lock().unwrap() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn board_cache_is_bound_to_the_key_model_and_stable_prefix() {
        let client = Client::new();
        let cache = GeminiCache::default();
        let board = |goal: &str, turn: &str| {
            super::super::request_body(
                "gemini-3.6-flash",
                "memory",
                "",
                "",
                "",
                "",
                &super::super::Extra {
                    goal: goal.into(),
                    turns: vec![json!({"text":turn})],
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let apply = |key, model, body: &mut Value| cache.apply(&client, key, model, "memory", body);
        let model = "gemini-3.6-flash";
        assert!(apply("a", model, &mut board("goal", "one")).is_none());
        cache.0.lock().unwrap().as_mut().unwrap().name = Some("cachedContents/test".into());
        let mut next = board("goal", "two");
        let original = next.clone();
        assert_eq!(apply("a", model, &mut next), Some(original.clone()));
        assert_eq!(next["cachedContent"], "cachedContents/test");
        assert_eq!(
            next["contents"][0]["parts"][0],
            original["contents"][0]["parts"][1]
        );
        assert!(next.get("systemInstruction").is_none());
        for (key, id, goal) in [
            ("a", "gemini-4-neon", "goal"),
            ("b", model, "goal"),
            ("b", model, "new"),
            ("b", "gemini-3.8-flash", "new"),
        ] {
            cache.0.lock().unwrap().as_mut().unwrap().name = Some("cachedContents/test".into());
            let mut full = board(goal, "two");
            assert!(apply(key, id, &mut full).is_none());
            assert_eq!(full, board(goal, "two"));
        }
    }

    #[test]
    fn explicit_cache_reuses_only_identical_blocks() {
        let cache = GeminiCache::default();
        let client = Client::new();
        let mut body = json!({"systemInstruction":{"parts":[{"text":"coach"}]},"contents":[{"parts":[0,1,2,3,4,5]}]});
        let original = body.clone();
        let apply = |body: &mut Value| cache.apply(&client, "", "gemini-3.5-flash", "hint", body);
        apply(&mut body);
        assert_eq!(body, original);
        cache.0.lock().unwrap().as_mut().unwrap().name = Some("cachedContents/test".into());
        body["contents"][0]["parts"][5] = json!(6);
        apply(&mut body);
        assert_eq!(body["contents"][0]["parts"], json!([4, 6]));
        assert!(body.get("systemInstruction").is_none());
        assert_eq!(body["cachedContent"], "cachedContents/test");
        let mut changed = original;
        changed["contents"][0]["parts"][1] = json!("corrected");
        apply(&mut changed);
        assert!(changed.get("cachedContent").is_none());
        cache.invalidate();
        assert!(cache.0.lock().unwrap().is_none());
    }
}
