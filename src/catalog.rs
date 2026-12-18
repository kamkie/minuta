//! Public list prices. Provider APIs remain the source of account-specific model IDs.
use crate::{App, pricing, store};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{LazyLock, RwLock},
    time::Duration,
};

const URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
pub const ORIGINAL_REPAIR: f64 = 0.0045;
const DAY: i64 = 86400;
type Rates = (f64, Option<f64>, f64); // input, cache read and output USD per million
#[derive(Default, Serialize, Deserialize)]
struct Catalog {
    updated: i64,
    text: BTreeMap<String, BTreeMap<u64, Option<Rates>>>,
    audio: BTreeMap<String, f64>,
}
static ACTIVE: LazyLock<RwLock<Catalog>> = LazyLock::new(Default::default);

fn positive(row: &Value, key: &str) -> Option<f64> {
    row.get(key)?.as_f64().filter(|x| *x > 0. && *x < 1.)
}

fn tiers(row: &Value) -> Option<BTreeMap<u64, Option<Rates>>> {
    let mut prices = BTreeMap::new();
    for key in row.as_object()?.keys() {
        let Some(suffix) = key.strip_prefix("input_cost_per_token") else {
            continue;
        };
        let limit = if suffix.is_empty() {
            0
        } else if let Some(size) = suffix
            .strip_prefix("_above_")
            .and_then(|s| s.strip_suffix("k_tokens"))
        {
            let Some(limit) = size
                .parse::<u64>()
                .ok()
                .and_then(|n| n.checked_mul(1000))
                .filter(|n| *n > 0)
            else {
                continue;
            };
            limit
        } else {
            continue;
        };
        // Keep a gap at an incomplete threshold so a cheaper tier cannot leak into it.
        let Some((input, output)) =
            positive(row, key).zip(positive(row, &format!("output_cost_per_token{suffix}")))
        else {
            prices.insert(limit, None);
            continue;
        };
        let cache = format!("cache_read_input_token_cost{suffix}");
        let read = row[&cache]
            .as_f64()
            .filter(|x| (0.0..1.0).contains(x))
            .map(|n| n * 1e6);
        prices.insert(limit, Some((input * 1e6, read, output * 1e6)));
    }
    prices.get(&0).copied().flatten()?;
    Some(prices)
}

impl Catalog {
    fn parse(body: &Value, updated: i64) -> Option<Self> {
        let mut book = Self {
            updated,
            ..Self::default()
        };
        for (key, row) in body.as_object()? {
            let id = match row["litellm_provider"].as_str() {
                Some("openai")
                    if ["gpt-", "o3", "o4", "chatgpt-"]
                        .iter()
                        .any(|p| key.starts_with(p)) =>
                {
                    key.as_str()
                }
                Some("anthropic") if key.starts_with("claude-") => key.as_str(),
                Some("gemini") if key.starts_with("gemini/gemini-") => &key[7..],
                _ => continue,
            };
            if id.contains('/') {
                continue;
            }
            match row["mode"].as_str() {
                Some("audio_transcription") => {
                    if !crate::live::speech_model(id) {
                        continue;
                    }
                    let rate = match row["litellm_provider"].as_str() {
                        Some("openai") => positive(row, "input_cost_per_second").map(|v| v * 60.),
                        // Google's blended estimate assumes 25 audio tokens/sec and 175 text tokens/min.
                        Some("gemini") => positive(row, "input_cost_per_audio_token")
                            .zip(positive(row, "output_cost_per_token"))
                            .map(|(i, o)| i * 1500. + o * 175.),
                        _ => None,
                    };
                    if let Some(rate) = rate {
                        book.audio.insert(id.to_owned(), rate);
                    }
                }
                Some("chat" | "responses") => {
                    if let Some(prices) = tiers(row) {
                        book.text.insert(id.to_owned(), prices);
                    }
                }
                _ => {}
            }
        }
        book.valid().then_some(book)
    }

    fn valid(&self) -> bool {
        self.updated > 0
            && !(self.text.is_empty() && self.audio.is_empty())
            && self.text.values().all(|tiers| {
                tiers.get(&0).is_some_and(Option::is_some)
                    && tiers.values().flatten().all(|&(i, c, o)| {
                        [i, o].into_iter().all(|n| n > 0. && n < 1e6)
                            && c.is_none_or(|v| (0.0..1e6).contains(&v))
                    })
            })
            && self.audio.values().all(|&price| price > 0. && price < 60.)
    }

    fn fresh(&self, now: i64) -> bool {
        (0..DAY).contains(&(now - self.updated))
    }

    fn lookup(&self, model: &str, input: u64) -> Option<Rates> {
        let base = pricing::base_model(model);
        // A December cache must not extend Google's scheduled promotional pricing.
        if matches!(base, "gemini-3.6-flash" | "gemini-3.8-flash")
            && self.updated < 1798761600
            && Utc::now().timestamp() >= 1798761600
        {
            return None;
        }
        let tiers = self.text.get(model).or_else(|| self.text.get(base))?;
        let (&threshold, &price) = tiers.range(..input.max(1)).next_back()?;
        // Keep a known long-context tier if a feed omits it.
        if threshold == 0 && input > 0 && pricing::bundled(base, input) != pricing::bundled(base, 0)
        {
            return None;
        }
        let (i, c, o) = price?;
        Some((
            i,
            c.or_else(|| pricing::bundled(base, input).map(|p| p.1)),
            o,
        ))
    }
}

pub fn rates(model: &str, input: u64) -> Option<Rates> {
    ACTIVE
        .read()
        .unwrap()
        .lookup(model, input)
        .or_else(|| pricing::bundled(model, input).map(|(i, c, o)| (i, Some(c), o)))
}

fn bundled_audio(model: &str) -> Option<f64> {
    match model {
        "whisper" => Some(0.),
        "gpt-live-transcribe" => Some(0.017),
        "gpt-transcribe" => Some(ORIGINAL_REPAIR),
        "gemini-transcribe-live-1" => Some(0.0064),
        "gemini-3.5-transcribe-live" => Some(0.009),
        _ => None,
    }
}
pub fn audio_rate(model: &str) -> Option<f64> {
    ACTIVE
        .read()
        .unwrap()
        .audio
        .get(model)
        .copied()
        .or_else(|| bundled_audio(model))
}
pub fn repair_rate() -> f64 {
    audio_rate("gpt-transcribe").unwrap_or(ORIGINAL_REPAIR)
}

fn file(root: &Path) -> PathBuf {
    root.with_file_name("prices-v1.json")
}
pub fn load(root: &Path) {
    if let Some(book) = std::fs::read(file(root))
        .ok()
        .and_then(|b| serde_json::from_slice::<Catalog>(&b).ok())
        .filter(Catalog::valid)
    {
        *ACTIVE.write().unwrap() = book;
    }
}

async fn download() -> Option<Catalog> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let mut response = client.get(URL).send().await.ok()?.error_for_status().ok()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > 16 * 1024 * 1024 {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Catalog::parse(
        &serde_json::from_slice(&bytes).ok()?,
        Utc::now().timestamp(),
    )
}

#[cfg_attr(feature = "webview", tauri::command)]
pub async fn refresh_prices(
    app: crate::State<'_, App>,
    force: bool,
) -> store::Result<Option<bool>> {
    if !force && ACTIVE.read().unwrap().fresh(Utc::now().timestamp()) {
        return Ok(Some(true));
    }
    let Some(book) = download().await else {
        return Ok(Some(false));
    };
    // A recording may have started while downloading. Keep that segment on one price list.
    let recording = app.recording.lock().unwrap();
    if recording.is_some() || *app.processing.lock().unwrap() {
        return Ok(None);
    }
    let data = serde_json::to_vec(&book).map_err(|e| e.to_string())?;
    store::replace(&file(&app.root), data)?;
    *ACTIVE.write().unwrap() = book;
    Ok(Some(true))
}

#[cfg_attr(feature = "webview", tauri::command)]
pub fn model_prices(ids: Vec<String>) -> Value {
    let book = ACTIVE.read().unwrap();
    let mut text = BTreeMap::new();
    for id in &ids {
        let live = book.lookup(id, 0);
        let display = live
            .map(|(i, _, o)| (i, o))
            .or_else(|| pricing::bundled(id, 0).map(|(i, _, o)| (i, o)));
        if let Some((i, o)) = display {
            text.insert(id, json!({"input":i,"output":o,"live":live.is_some()}));
        }
    }
    let mut audio = BTreeMap::new();
    for id in ids
        .iter()
        .map(String::as_str)
        .chain(["gpt-transcribe", "whisper"])
    {
        if id != "whisper" && !crate::live::speech_model(id) {
            continue;
        }
        let live = book.audio.get(id).copied();
        audio.insert(
            id,
            json!({"rate":live.or_else(||bundled_audio(id)),"live":live.is_some()}),
        );
    }
    json!({"updated":book.updated,"text":text,"audio":audio})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incomplete_tier_keeps_base_and_free_cache_reads() {
        let body = json!({"gpt-example":{"litellm_provider":"openai","mode":"chat","input_cost_per_token":0.000002,"output_cost_per_token":0.000008,"cache_read_input_token_cost":0,"input_cost_per_token_above_100k_tokens":0.000004}});
        let book = Catalog::parse(&body, Utc::now().timestamp()).unwrap();
        assert_eq!(book.lookup("gpt-example", 100000), Some((2., Some(0.), 8.)));
        assert_eq!(book.lookup("gpt-example", 100001), None);
    }

    #[test]
    fn normalizes_direct_rates_and_keeps_thresholds() {
        let body = json!({
            "gpt-new":{"litellm_provider":"openai","mode":"responses","input_cost_per_token":0.000002,"output_cost_per_token":0.000008,"cache_read_input_token_cost":0.000001,
                "input_cost_per_token_above_100k_tokens_batches":0.000002,
                "input_cost_per_token_above_100k_tokens":0.000004,"output_cost_per_token_above_100k_tokens":0.000016,"cache_read_input_token_cost_above_100k_tokens":0.000002},
            "gpt-bad":{"litellm_provider":"openai","mode":"chat","input_cost_per_token":-1,"output_cost_per_token":0.000008},
            "gpt-6-luna":{"litellm_provider":"openai","mode":"chat","input_cost_per_token":0.000002,"output_cost_per_token":0.000008},
            "gemini/gemini-text":{"litellm_provider":"gemini","mode":"chat","input_cost_per_token":0.000001,"output_cost_per_token":0.000003},
            "claude-fast":{"litellm_provider":"anthropic","mode":"chat","input_cost_per_token":0.000001,"output_cost_per_token":0.000003},
            "gpt-transcribe":{"litellm_provider":"openai","mode":"audio_transcription","input_cost_per_second":0.0001},
            "gpt-next-transcribe":{"litellm_provider":"openai","mode":"audio_transcription","input_cost_per_second":0.0002},
            "gemini/gemini-3.5-transcribe-live":{"litellm_provider":"gemini","mode":"audio_transcription","input_cost_per_audio_token":0.0000035,"output_cost_per_token":0.000021},
            "gemini/gemini-transcribe-live-1":{"litellm_provider":"gemini","mode":"audio_transcription","input_cost_per_audio_token":0.0000025,"output_cost_per_token":0.000015}
        });
        let parsed = Catalog::parse(&body, Utc::now().timestamp()).unwrap();
        let restored: Catalog =
            serde_json::from_slice(&serde_json::to_vec(&parsed).unwrap()).unwrap();
        assert!(restored.valid());
        assert!(restored.fresh(restored.updated));
        assert!(!restored.fresh(restored.updated - 1));
        assert!(!restored.fresh(restored.updated + DAY));
        assert_eq!(
            restored.lookup("gpt-new-2026-12-01", 100000),
            Some((2., Some(1.), 8.))
        );
        assert_eq!(
            restored.lookup("gpt-new", 100001),
            Some((4., Some(2.), 16.))
        );
        assert_eq!(restored.lookup("gpt-bad", 0), None);
        assert_eq!(restored.lookup("gemini-text", 0), Some((1., None, 3.)));
        assert_eq!(restored.lookup("gpt-6-luna", 0), Some((2., Some(0.01), 8.)));
        assert!((restored.audio["gpt-transcribe"] - 0.006).abs() < 1e-10);
        assert!((restored.audio["gpt-next-transcribe"] - 0.012).abs() < 1e-10);
        assert!((restored.audio["gemini-transcribe-live-1"] - 0.006375).abs() < 1e-10);
        assert!((restored.audio["gemini-3.5-transcribe-live"] - 0.008925).abs() < 1e-10);
        assert!(Catalog::parse(&json!({}), Utc::now().timestamp()).is_none());
        for id in ["gpt-new", "gpt-transcribe"] {
            let partial = json!({ (id): body[id] });
            assert!(Catalog::parse(&partial, Utc::now().timestamp()).is_some());
        }
    }

    #[tokio::test]
    #[ignore = "Fetches the public LiteLLM price list"]
    async fn public_prices() {
        let book = download().await.unwrap();
        println!("{} text models, audio {:?}", book.text.len(), book.audio);
        assert!(book.audio.contains_key("gemini-3.5-transcribe-live"));
        assert!(book.audio.contains_key("gemini-transcribe-live-1"));
        for id in ["gpt-6.1-terra", "gemini-4-neon", "claude-haiku-5-5"] {
            for input in [0, 300000] {
                let price = book.lookup(id, input).expect("missing standard rate");
                println!("{id} at {input} tokens: {price:?}");
            }
        }
    }
}
