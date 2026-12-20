//! Optional explicit cache for older Gemini models. Gemini 4 caches implicitly.
use super::{Client, Duration, Value, json};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone, Default)]
pub struct HintCache(Arc<Mutex<Option<Entry>>>);
struct Entry {
    prefix: Value,
    started: Instant,
    name: Option<String>,
    attempted: bool,
}

impl HintCache {
    // Cache three complete transcript blocks plus the goal only after seeing
    // the same prefix twice. Upload in the background off the hint path.
    pub(super) fn apply(&self, client: &Client, key: &str, model: &str, body: &mut Value) {
        if !(model.starts_with("gemini-2.5-")
            || model.starts_with("gemini-3-")
            || model.starts_with("gemini-3."))
        {
            return;
        }
        let Some(parts) = body["contents"][0]["parts"].as_array() else {
            return;
        };
        if parts.len() < 6 {
            return;
        }
        let prefix = json!({"model":format!("models/{model}"),"systemInstruction":body["systemInstruction"],"contents":[{"role":"user","parts":&parts[..4]}],"ttl":"300s"});
        let mut slot = self.0.lock().unwrap();
        if slot
            .as_ref()
            .is_none_or(|e| e.prefix != prefix || e.started.elapsed() >= Duration::from_secs(270))
        {
            *slot = Some(Entry {
                prefix,
                started: Instant::now(),
                name: None,
                attempted: false,
            });
            return;
        }
        let entry = slot.as_mut().unwrap();
        if let Some(name) = &entry.name {
            body["cachedContent"] = json!(name);
            body.as_object_mut().unwrap().remove("systemInstruction");
            body["contents"][0]["parts"]
                .as_array_mut()
                .unwrap()
                .drain(..4);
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
                    && current.prefix == prefix
                {
                    current.name = Some(name.into());
                }
            });
        }
    }
    pub(super) fn invalidate(&self) {
        *self.0.lock().unwrap() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_cache_reuses_only_identical_blocks() {
        let cache = HintCache::default();
        let client = Client::new();
        let mut body = json!({"systemInstruction":{"parts":[{"text":"coach"}]},"contents":[{"parts":[0,1,2,3,4,5]}]});
        let original = body.clone();
        let apply = |body: &mut Value| cache.apply(&client, "", "gemini-3.5-flash", body);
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
