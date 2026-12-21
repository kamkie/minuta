//! Server-sent events for interactive HTTP requests.
use super::{Duration, Failure, Value, json, plan_limit};

pub(super) struct Events {
    service: &'static str,
    line: Vec<u8>,
    data: Vec<u8>,
    text: String,
    usage: serde_json::Map<String, Value>,
    finish: Option<String>,
}

impl Events {
    pub(super) fn new(service: &'static str) -> Self {
        Self {
            service,
            line: vec![],
            data: vec![],
            text: String::new(),
            usage: Default::default(),
            finish: None,
        }
    }

    // Buffer bytes across HTTP chunks, including splits inside UTF-8 characters.
    pub(super) fn push(
        &mut self,
        chunk: &[u8],
        emit: &impl Fn(&str),
    ) -> Result<Option<Value>, Failure> {
        for fragment in chunk.split_inclusive(|&b| b == b'\n') {
            self.line.extend_from_slice(fragment);
            if !fragment.ends_with(b"\n") {
                continue;
            }
            self.line.pop();
            let line = self.line.strip_suffix(b"\r").unwrap_or(&self.line);
            if let Some(data) = line.strip_prefix(b"data:") {
                self.data.extend_from_slice(data);
                self.data.push(b'\n');
            } else if line.is_empty() && !self.data.is_empty() {
                let event: Value = serde_json::from_slice(&self.data).map_err(|_| {
                    crate::i18n::tr(
                        "Invalid stream event.",
                        "Nieprawidłowe zdarzenie strumienia.",
                    )
                })?;
                self.data.clear();
                if let Some(done) = self.event(event, emit)? {
                    return Ok(Some(done));
                }
            }
            self.line.clear();
        }
        Ok(None)
    }

    fn append(&mut self, text: &Value, emit: &impl Fn(&str)) {
        if let Some(part) = text.as_str().filter(|s| !s.is_empty()) {
            self.text.push_str(part);
            emit(part);
        }
    }

    // Usage counters are cumulative. Preserve fields only present at message start.
    fn update(&mut self, usage: &Value, reason: &Value) {
        if let Some(counts) = usage.as_object() {
            self.usage.extend(counts.clone());
        }
        if let Some(reason) = reason.as_str() {
            self.finish = Some(reason.into());
        }
    }

    fn event(&mut self, mut event: Value, emit: &impl Fn(&str)) -> Result<Option<Value>, Failure> {
        let kind = event["type"].as_str();
        if kind == Some("error") || event["error"].is_object() {
            if self.service == "openai" && plan_limit(&event) {
                return Ok(Some(event));
            }
            let error = &event["error"];
            let message =
                crate::i18n::tr("Model stream error.", "Błąd strumienia modelu.").to_owned();
            return Err(
                if matches!(
                    error["type"].as_str(),
                    Some("overloaded_error" | "api_error")
                ) {
                    Failure::Transient(message)
                } else {
                    Failure::http(error["code"].as_u64().unwrap_or_default() as u16, message)
                },
            );
        }
        match self.service {
            "gemini" => {
                let candidate = &event["candidates"][0];
                if let Some(parts) = candidate["content"]["parts"].as_array() {
                    for part in parts.iter().filter(|p| p["thought"] != true) {
                        self.append(&part["text"], emit);
                    }
                }
                self.update(&event["usageMetadata"], &candidate["finishReason"]);
                if let Some(reason) = event["promptFeedback"]["blockReason"].as_str() {
                    self.finish = Some(reason.into());
                }
            }
            "claude" => match kind {
                Some("message_start") => self.update(&event["message"]["usage"], &Value::Null),
                Some("content_block_start") if event["content_block"]["type"] == "text" => {
                    self.append(&event["content_block"]["text"], emit);
                }
                Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                    self.append(&event["delta"]["text"], emit);
                }
                Some("message_delta") => {
                    self.update(&event["usage"], &event["delta"]["stop_reason"])
                }
                Some("message_stop") => {
                    return Ok(Some(json!({
                        "content":[{"type":"text","text":self.text}],
                        "stop_reason":self.finish,"usage":self.usage
                    })));
                }
                _ => {}
            },
            _ => match kind {
                Some("response.output_text.delta") => {
                    if let Some(text) = event["delta"].as_str().filter(|s| !s.is_empty()) {
                        emit(text);
                    }
                }
                Some("response.completed" | "response.incomplete" | "response.failed") => {
                    if event["response"].is_object() {
                        return Ok(Some(event["response"].take()));
                    }
                    return Err(crate::i18n::tr(
                        "No final response from OpenAI.",
                        "Brak końcowej odpowiedzi OpenAI.",
                    )
                    .into());
                }
                _ => {}
            },
        }
        Ok(None)
    }

    // Gemini closes the HTTP response and may send usage after the finish reason.
    fn eof(self) -> Result<Value, Failure> {
        if self.service == "gemini"
            && self.finish.is_some()
            && self.line.is_empty()
            && self.data.is_empty()
        {
            return Ok(
                json!({"candidates":[{"content":{"parts":[{"text":self.text}]},
                "finishReason":self.finish}],"usageMetadata":self.usage}),
            );
        }
        Err(Failure::Transient(
            crate::i18n::tr(
                "The stream ended without a complete response.",
                "Strumień zakończył się bez pełnej odpowiedzi.",
            )
            .into(),
        ))
    }
}

fn first_chunk_wait(service: &str, mode: &str) -> Duration {
    if matches!(service, "claude" | "gemini") && mode == "ask" {
        Duration::from_secs(240)
    } else {
        Duration::from_secs(60)
    }
}

pub(super) async fn read(
    mut response: reqwest::Response,
    service: &'static str,
    name: &str,
    mode: &str,
    on_delta: impl Fn(&str) + Send + Sync,
) -> Result<Value, Failure> {
    let mut events = Events::new(service);
    let mut wait = first_chunk_wait(service, mode);
    while let Some(chunk) = tokio::time::timeout(wait, response.chunk())
        .await
        .map_err(|_| {
            Failure::Transient(localized_format!(
                crate::i18n::current(),
                "{name} stopped sending the response.",
                "{name} nie przesyła dalszej części odpowiedzi."
            ))
        })?
        .map_err(|_| {
            Failure::Transient(localized_format!(
                crate::i18n::current(),
                "Lost the connection to {name}.",
                "Przerwano połączenie z {name}."
            ))
        })?
    {
        wait = Duration::from_secs(60);
        if let Some(result) = events.push(&chunk, &on_delta)? {
            return Ok(result);
        }
    }
    events.eof()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{notes::response_text, pricing::price};

    #[test]
    fn slow_questions_keep_their_initial_budget() {
        for service in ["gemini", "claude"] {
            assert_eq!(first_chunk_wait(service, "ask").as_secs(), 240);
            assert_eq!(first_chunk_wait(service, "memory").as_secs(), 60);
        }
        assert_eq!(first_chunk_wait("openai", "ask").as_secs(), 60);
    }

    fn replay(service: &'static str, frames: &[Value]) -> (String, Value) {
        let mut events = Events::new(service);
        let output = std::cell::RefCell::new(String::new());
        let mut result = None;
        for frame in frames {
            for byte in format!("event: update\r\ndata: {frame}\r\n\r\n")
                .as_bytes()
                .chunks(1)
            {
                assert!(result.is_none());
                result = events
                    .push(byte, &|delta| output.borrow_mut().push_str(delta))
                    .unwrap();
            }
        }
        (
            output.into_inner(),
            result.unwrap_or_else(|| events.eof().unwrap()),
        )
    }

    #[test]
    fn claude_combines_usage_and_only_visible_text() {
        let (shown, body) = replay(
            "claude",
            &[
                json!({"type":"message_start","message":{"usage":{"input_tokens":10,"cache_creation_input_tokens":20,"cache_read_input_tokens":3000,"output_tokens":1}}}),
                json!({"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"internal"}}),
                json!({"type":"content_block_start","content_block":{"type":"text","text":"Ju"}}),
                json!({"type":"content_block_delta","delta":{"type":"text_delta","text":"ż"}}),
                json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":12}}),
                json!({"type":"message_stop"}),
            ],
        );
        assert_eq!(shown, "Już");
        assert_eq!(response_text("claude", &body, "ask").unwrap(), shown);
        let c = price("claude-sonnet-4-6", &body);
        assert_eq!((c.input, c.cached, c.output), (3030, 3000, 12));
        assert!(c.usd.is_some());
    }

    #[test]
    fn gemini_keeps_trailing_counters_and_drops_thoughts() {
        let (shown, body) = replay(
            "gemini",
            &[
                json!({"candidates":[{"content":{"parts":[{"thought":true,"text":"internal"},{"text":"Zaż"}]}}],"usageMetadata":{"promptTokenCount":5678,"cachedContentTokenCount":4096}}),
                json!({"candidates":[{"content":{"parts":[{"text":"ółć"}]},"finishReason":"STOP"}]}),
                json!({"usageMetadata":{"candidatesTokenCount":6,"thoughtsTokenCount":2}}),
            ],
        );
        assert_eq!(shown, "Zażółć");
        assert_eq!(response_text("gemini", &body, "memory").unwrap(), shown);
        let c = price("gemini-4-helium", &body);
        assert_eq!((c.input, c.cached, c.output), (5678, 4096, 8));
    }

    #[test]
    fn partial_streams_never_complete_an_answer() {
        for (service, frame) in [
            (
                "claude",
                json!({"type":"content_block_delta","delta":{"type":"text_delta","text":"half"}}),
            ),
            (
                "gemini",
                json!({"candidates":[{"content":{"parts":[{"text":"half"}]}}]}),
            ),
        ] {
            let mut events = Events::new(service);
            let visible = std::cell::Cell::new(false);
            assert!(
                events
                    .push(format!("data: {frame}\n\n").as_bytes(), &|s| visible
                        .set(s == "half"))
                    .unwrap()
                    .is_none()
            );
            assert!(visible.get());
            assert!(matches!(events.eof(), Err(Failure::Transient(_))));
        }
        for (service, error) in [
            (
                "claude",
                json!({"type":"error","error":{"type":"overloaded_error"}}),
            ),
            ("gemini", json!({"error":{"code":503}})),
        ] {
            assert!(matches!(
                Events::new(service).push(format!("data: {error}\n\n").as_bytes(), &|_| {}),
                Err(Failure::Transient(_))
            ));
        }
        let (_, body) = replay(
            "gemini",
            &[
                json!({"candidates":[{"content":{"parts":[{"text":"half"}]},"finishReason":"MAX_TOKENS"}]}),
            ],
        );
        assert!(response_text("gemini", &body, "ask").is_err());
    }
}
