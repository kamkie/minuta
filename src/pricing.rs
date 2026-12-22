use crate::catalog;
use chrono::Datelike;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Charge {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    #[serde(default)]
    pub reasoning: u64,
    pub usd: Option<f64>,
}

// Standard text USD per million (input, cache read, output), checked 2026-12-14.
// https://developers.openai.com/api/docs/pricing and /api/docs/models/{model}
// https://aistudio.google.com/docs/pricing
// https://platform.claude.com/docs/en/about-claude/pricing
pub(crate) const LONG_CONTEXT_INPUT: u64 = 272_000;

pub(crate) fn bundled(model: &str, input: u64) -> Option<(f64, f64, f64)> {
    let model = base_model(model);
    let (i, c, o) = match model {
        "gpt-6.3-astra" | "gpt-6.2-astra" => (8., 0.4, 40.),
        "gpt-6.2-sol" | "gpt-6.1-sol" => (2., 0.1, 10.),
        "gpt-6.1-terra" => (1., 0.05, 5.),
        "gpt-6-luna" => (0.1, 0.01, 0.5),
        "gpt-6-astra" => (10., 1., 50.),
        "gpt-6-sol" => (2., 0.2, 10.),
        "gpt-5.6-sol" | "gpt-5.5" => (5., 0.5, 30.),
        "gpt-5.6-terra" => (2., 0.2, 12.),
        "gpt-5.6-luna" => (0.2, 0.02, 1.2),
        "gpt-5.4" => (2.5, 0.25, 15.),
        "gpt-5.5-pro" | "gpt-5.4-pro" => (30., 30., 180.),
        _ => {
            return Some(match model {
                "gpt-5.4-mini" => (0.75, 0.075, 4.5),
                "gpt-5.4-nano" => (0.2, 0.02, 1.25),
                "gpt-5.2" => (1.75, 0.175, 14.),
                "gpt-5.2-pro" => (21., 21., 168.),
                "gpt-5.1" | "gpt-5" => (1.25, 0.125, 10.),
                "gpt-5-mini" => (0.25, 0.025, 2.),
                "gpt-5-nano" => (0.05, 0.005, 0.4),
                "gpt-4.1" => (2., 0.5, 8.),
                "gpt-4.1-mini" => (0.4, 0.1, 1.6),
                "gpt-4.1-nano" => (0.1, 0.025, 0.4),
                "gpt-4o" => (2.5, 1.25, 10.),
                "gpt-4o-mini" => (0.15, 0.075, 0.6),
                "gemini-4-carbon" | "gemini-4-argon" => (4., 0.2, 20.),
                "gemini-4-neon" => (3., 0.15, 15.),
                "gemini-4-hydrogen"
                | "gemini-4-helium"
                | "gemini-helium"
                | "gemini-4-helium-eap" => (1.5, 0.075, 7.5),
                "gemini-3.8-flash" | "gemini-3.6-flash" => {
                    if chrono::Utc::now().date_naive().year() < 2027 {
                        (0.75, 0.075, 3.75)
                    } else {
                        (1.5, 0.15, 7.5)
                    }
                }
                "gemini-3.5-flash-lite" => (0.3, 0.03, 2.5),
                "gemini-3.1-flash-lite" => (0.25, 0.025, 1.5),
                "gemini-3.1-pro-preview" if input > 200_000 => (4., 0.4, 18.),
                "gemini-3.1-pro-preview" => (2., 0.2, 12.),
                "gemini-3-flash-preview" => (0.5, 0.05, 3.),
                "claude-haiku-5-5" if input > 100_000 => (0.5, 0.05, 2.5),
                "claude-haiku-5-5" => (0.1, 0.01, 0.5),
                "claude-sonnet-5-5" => (2., 0.1, 10.),
                "claude-opus-5-5" => (4., 0.2, 20.),
                "claude-fable-5-2" | "claude-mythos-5-2" => (8., 0.2, 40.),
                "claude-fable-5-1" | "claude-mythos-5-1" => (10., 0.25, 50.),
                "claude-fable-5" | "claude-mythos-5" => (10., 1., 50.),
                "claude-sonnet-5" => (2., 0.2, 10.),
                "claude-opus-5" | "claude-opus-4-8" | "claude-opus-4-7" | "claude-opus-4-6"
                | "claude-opus-4-5" => (5., 0.5, 25.),
                "claude-haiku-4-5" => (1., 0.1, 5.),
                "claude-sonnet-4-6" | "claude-sonnet-4-5" | "claude-sonnet-4" => (3., 0.3, 15.),
                "claude-opus-4" | "claude-opus-4-1" => (15., 1.5, 75.),
                _ => return None,
            });
        }
    };
    Some(if input > LONG_CONTEXT_INPUT {
        (2. * i, 2. * c, 1.5 * o)
    } else {
        (i, c, o)
    })
}

// Match dated snapshots without assigning the price of a prefix to an unknown variant.
pub(crate) fn base_model(id: &str) -> &str {
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if let Some((base, date)) = id.rsplit_once('-')
        && ((id.starts_with("claude-") && date.len() == 8)
            || (id.starts_with("gemini-") && date.len() == 3))
        && digits(date)
    {
        return base;
    }
    if let Some((base, suffix)) = id.split_at_checked(id.len().saturating_sub(11))
        && suffix.len() == 11
        && suffix.starts_with('-')
        && suffix[1..].split('-').map(str::len).eq([4, 2, 2])
        && suffix[1..].split('-').all(digits)
    {
        return base;
    }
    id
}

pub fn price(model: &str, body: &Value) -> Charge {
    let model = model.trim();
    let gemini = model.starts_with("gemini-") || body.get("usageMetadata").is_some();
    let claude = model.starts_with("claude-");
    let usage = if gemini {
        &body["usageMetadata"]
    } else {
        &body["usage"]
    };
    let details = &usage["input_tokens_details"];
    let n = |v: &Value| v.as_u64().unwrap_or_default();
    let (cached, writes, long_writes) = if claude {
        (
            n(&usage["cache_read_input_tokens"]),
            n(&usage["cache_creation_input_tokens"]),
            n(&usage["cache_creation"]["ephemeral_1h_input_tokens"]),
        )
    } else if gemini {
        (n(&usage["cachedContentTokenCount"]), 0, 0)
    } else {
        (
            n(&details["cached_tokens"]),
            n(&details["cache_write_tokens"]),
            n(&details["cache_write_tokens_details"]["ttl_12h_tokens"]),
        )
    };
    let raw = usage[if gemini {
        "promptTokenCount"
    } else {
        "input_tokens"
    }]
    .as_u64();
    let generated = usage[if gemini {
        "candidatesTokenCount"
    } else {
        "output_tokens"
    }]
    .as_u64();
    // Only Claude separates reads and writes from input. Only Gemini reports thoughts separately.
    let mut input = raw.unwrap_or_default();
    if claude {
        input = input.saturating_add(cached).saturating_add(writes);
    }
    let mut output = generated.unwrap_or_default();
    let reasoning = if gemini {
        let thoughts = n(&usage["thoughtsTokenCount"]);
        output = output.saturating_add(thoughts);
        thoughts
    } else {
        n(&usage["output_tokens_details"]["reasoning_tokens"])
    };
    let mut charge = Charge {
        input,
        cached,
        output,
        reasoning,
        usd: None,
    };
    if raw.is_none() || generated.is_none() || long_writes > writes {
        return charge;
    }
    if let Some((i, c, o)) = catalog::rates(model, input)
        && let Some(c) = if cached == 0 { Some(0.) } else { c }
        && let Some(ordinary) = input
            .checked_sub(cached)
            .and_then(|v| v.checked_sub(writes))
    {
        // https://developers.openai.com/api/docs/guides/prompt-caching
        let write_units = (writes - long_writes) as f64 * 1.25
            + long_writes as f64 * if claude { 2. } else { 2.5 };
        charge.usd = Some(
            ((ordinary as f64 + write_units) * i + cached as f64 * c + output as f64 * o)
                / 1_000_000.,
        );
    }
    charge
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn openai_snapshot_all_cache_tiers_and_reasoning_already_in_output() {
        let c = price(
            "gpt-6-luna-2026-10-01",
            &json!({"usage":{
                "input_tokens":12000,"input_tokens_details":{"cached_tokens":4000,
                "cache_write_tokens":7000,"cache_write_tokens_details":{"ttl_30m_tokens":3000,"ttl_12h_tokens":4000}},
                "output_tokens":1000,"output_tokens_details":{"reasoning_tokens":500}
            }}),
        );
        assert_eq!((c.input, c.cached, c.output), (12000, 4000, 1000));
        assert_eq!(c.reasoning, 500);
        assert!((c.usd.unwrap() - 0.002015).abs() < 1e-12);
        assert_eq!(bundled("gpt-6-luna", 272001), Some((0.2, 0.02, 0.75)));
    }

    #[test]
    fn helium_alias_prices_reasoning_once() {
        let c = price(
            "gemini-4-helium",
            &json!({"usageMetadata":{
                "promptTokenCount":47932, "candidatesTokenCount":2809, "thoughtsTokenCount":28179
            }}),
        );
        assert_eq!(c.output, 30988);
        assert!((c.usd.unwrap() - 0.304308).abs() < 1e-10);
    }

    #[test]
    fn gemini_adds_thoughts_and_discounts_cache_hits() {
        let c = price(
            "gemini-4-hydrogen",
            &json!({"usageMetadata":{
                "promptTokenCount":1000, "cachedContentTokenCount":200,
                "candidatesTokenCount":65, "thoughtsTokenCount":35
            }}),
        );
        assert_eq!((c.input, c.cached, c.output), (1000, 200, 100));
        assert_eq!(c.reasoning, 35);
        assert!((c.usd.unwrap() - 0.001965).abs() < 1e-12);
    }

    #[test]
    fn claude_counts_reads_and_writes_towards_long_context() {
        let c = price(
            "claude-haiku-5-5",
            &json!({"usage":{
                "input_tokens":100,"cache_read_input_tokens":100000,"cache_creation_input_tokens":100,
                "cache_creation":{"ephemeral_1h_input_tokens":50,"ephemeral_5m_input_tokens":50},
                "output_tokens":100
            }}),
        );
        assert_eq!((c.input, c.cached, c.output), (100200, 100000, 100));
        assert!((c.usd.unwrap() - 0.00538125).abs() < 1e-12);
        assert_eq!(
            bundled("claude-haiku-4-5-20251001", 10),
            Some((1., 0.1, 5.))
        );
    }

    #[test]
    fn unknown_and_incomplete_usage_preserve_known_counts() {
        let c = price(
            "gpt-5-mini-custom",
            &json!({"usage":{"input_tokens":100,"output_tokens":5}}),
        );
        assert_eq!((c.input, c.output, c.usd), (100, 5, None));
        let c = price("gpt-5-mini", &json!({"usage":{"input_tokens":9}}));
        assert_eq!((c.input, c.usd), (9, None));
        assert!(price("claude-sonnet-5-5", &json!({})).usd.is_none());
    }
}
