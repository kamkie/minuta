//! Model-specific controls shared by settings and request construction.
use serde_json::{Value, json};

pub fn levels(model: &str) -> &'static [&'static str] {
    let id = crate::pricing::base_model(model.trim());
    match id {
        "gpt-6-luna" | "gpt-6.1-terra" => &["none", "low", "medium", "high", "xhigh", "max"],
        "gpt-6-astra" | "gpt-6.2-astra" | "gpt-6.3-astra" | "gpt-6-sol" | "gpt-6.1-sol"
        | "gpt-6.2-sol" => &["low", "medium", "high", "xhigh", "max"],
        "gpt-5.2" | "gpt-5.4" | "gpt-5.4-mini" | "gpt-5.4-nano" | "gpt-5.5" | "gpt-5.6-terra"
        | "gpt-5.6-luna" => &["none", "low", "medium", "high", "xhigh"],
        "gpt-5.1" => &["none", "low", "medium", "high"],
        "gpt-5" | "gpt-5-mini" | "gpt-5-nano" => &["minimal", "low", "medium", "high"],
        "o3"
        | "o3-mini"
        | "o4-mini"
        | "gemini-3.1-pro-preview"
        | "gemini-3.8-flash"
        | "gemini-4-carbon"
        | "gemini-4-argon"
        | "claude-opus-4-5" => &["low", "medium", "high"],
        "gemini-4-helium" | "gemini-helium" | "gemini-4-helium-eap" => {
            &["minimal", "low", "medium", "high", "xhigh"]
        }
        "gemini-4-neon" | "gemini-4-hydrogen" => &["low", "medium", "high", "xhigh"],
        "gemini-3.6-flash"
        | "gemini-3.5-flash-lite"
        | "gemini-3.1-flash-lite"
        | "gemini-3-flash-preview" => &["minimal", "low", "medium", "high"],
        "claude-sonnet-4-6" | "claude-opus-4-6" => &["low", "medium", "high", "max"],
        _ if id.starts_with("claude-")
            && ["-4-7", "-4-8", "-5", "-5-2", "-5-5"]
                .iter()
                .any(|suffix| id.ends_with(suffix)) =>
        {
            &["low", "medium", "high", "xhigh", "max"]
        }
        _ => &[],
    }
}

pub fn automatic(model: &str, mode: &str) -> Option<&'static str> {
    match (crate::pricing::base_model(model.trim()), mode) {
        ("gpt-6-luna", "hint" | "ask" | "memory") | ("gpt-6.1-terra", "hint" | "memory") => {
            Some("none")
        }
        ("gemini-4-neon", "hint" | "memory") => Some("low"),
        ("gemini-4-helium" | "gemini-helium" | "gemini-4-helium-eap", "hint") => Some("minimal"),
        _ => None,
    }
}

pub fn resolve<'a>(model: &str, mode: &str, selection: &'a str) -> Option<&'a str> {
    match selection {
        "" | "auto" => automatic(model, mode),
        value if levels(model).contains(&value) => Some(value),
        _ => None,
    }
}

pub(super) fn apply(body: &mut Value, model: &str, mode: &str, selection: &str) {
    let Some(value) = resolve(model, mode, selection) else {
        return;
    };
    match super::provider(model) {
        "gemini" => {
            body["generationConfig"]["thinkingConfig"]["thinkingLevel"] =
                json!(value.to_ascii_uppercase())
        }
        "claude" => body["output_config"]["effort"] = json!(value),
        _ => body["reasoning"]["effort"] = json!(value),
    }
}
