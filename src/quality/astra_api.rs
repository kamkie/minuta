//! A short-lived binary upload per audio window. Keep this independent of
//! ChatGPT plan routing and of the streaming transcription connection.
use crate::{i18n::tr, pricing, store::Result};
use reqwest::{Client, multipart};
use serde_json::{Value, json};
use std::time::Duration;

pub(super) const MODEL: &str = "gpt-6.3-astra";
const BASE: &str = "https://api.openai.com/v1";

pub(super) struct Api {
    client: Client,
    key: String,
    base: String,
}

pub(super) fn instructions(
    windows: &[[u64; 3]],
    examples: &[[u64; 3]],
    languages: &[String],
    keywords: &[String],
) -> (String, Value) {
    let task = "Produce a complete verbatim transcript in the languages actually spoken, including short replies, interruptions and code-switching. Listen across pauses to resolve words, names and sentence boundaries. Each input interval is [id, start_ms, end_ms] on this clip. Return one entry per interval in order with the matching id. Assign each spoken word once, to the interval in which it starts. Return empty parts for silence. Within an interval start a new part whenever the voice changes, including overlapping voices. Give each distinct voice one consistent positive integer speaker number throughout the clip, or 0 for an uncertain voice. Set offset_ms to the elapsed milliseconds from the start of that interval, starting the first part at 0. Put just the spoken words, with conventional punctuation, in text.";
    let part = json!({"type":"object","additionalProperties":false,
        "properties":{"speaker":{"type":"integer"},"offset_ms":{"type":"integer"},"text":{"type":"string"}},
        "required":["speaker","offset_ms","text"]});
    let turn = json!({"type":"object","additionalProperties":false,
        "properties":{"id":{"type":"integer"},"parts":{"type":"array","items":part}},
        "required":["id","parts"]});
    let mut context = json!({"likely_languages":languages,"intervals":windows});
    if !keywords.is_empty() {
        context["spelling_hints"] = json!(keywords);
    }
    if !examples.is_empty() {
        context["voice_examples"] = json!(examples);
        context["matching"] = json!(
            "The prefix contains reference voices [speaker number, start_ms, end_ms]. Use these numbers for matching voices, 0 if uncertain. Transcribe the numbered intervals following the examples."
        );
    }
    (
        format!("{task}\n{context}"),
        json!({"type":"object","additionalProperties":false,
        "properties":{"turns":{"type":"array","items":turn}},"required":["turns"]}),
    )
}

fn request(file: &str, windows: &[[u64; 3]], examples: &[[u64; 3]], languages: &[String]) -> Value {
    let (prompt, schema) = instructions(windows, examples, languages, &[]);
    json!({"model":MODEL,"store":false,"reasoning":{"effort":"medium"},"max_output_tokens":32000,
        "input":[{"role":"user","content":[{"type":"input_audio","file_id":file},
            {"type":"input_text","text":prompt}]}],
        "text":{"format":{"type":"json_schema","name":"transcription","strict":true,
            "schema":schema}}})
}

fn failure(e: reqwest::Error) -> String {
    let reason = tr(
        "Astra request failed",
        "Nie udało się wykonać żądania Astry",
    );
    match e.status() {
        Some(code) => format!("{reason} (HTTP {}).", code.as_u16()),
        None if e.is_timeout() => tr(
            "Astra timed out.",
            "Przekroczono czas oczekiwania na Astrę.",
        )
        .into(),
        None => format!("{reason}."),
    }
}

fn retry_delay(status: u16, after: Option<&str>, deleting: bool) -> Option<u64> {
    match status {
        500..=599 if deleting => Some(1),
        429 | 503 => after?.parse().ok().filter(|s: &u64| *s <= 10),
        _ => None,
    }
}

// Retry a failed connection or an explicit rejection with bounded backoff.
// A gateway timeout may come after a paid run. File deletion is idempotent.
async fn send(
    build: impl Fn() -> Result<reqwest::RequestBuilder>,
    deleting: bool,
) -> Result<Value> {
    let response = build()?.send().await;
    let delay = match &response {
        Ok(r) => retry_delay(
            r.status().as_u16(),
            r.headers().get("retry-after").and_then(|v| v.to_str().ok()),
            deleting,
        ),
        Err(e) if e.is_connect() || (deleting && e.is_timeout()) => Some(1),
        _ => None,
    };
    let result = if let Some(seconds) = delay {
        drop(response);
        tokio::time::sleep(Duration::from_secs(seconds)).await;
        build()?.send().await
    } else {
        response
    };
    result
        .and_then(|r| r.error_for_status())
        .map_err(failure)?
        .json()
        .await
        .map_err(failure)
}

impl Api {
    pub fn new(account: &str) -> Result<Self> {
        let key = crate::live::key(account)?;
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(600))
            .build()
            .map_err(failure)?;
        Ok(Self {
            client,
            key,
            base: BASE.into(),
        })
    }

    async fn upload(&self, wav: Vec<u8>) -> Result<String> {
        let data = send(
            || {
                let file = multipart::Part::bytes(wav.clone())
                    .file_name("speech.wav")
                    .mime_str("audio/wav")
                    .map_err(failure)?;
                let form = multipart::Form::new()
                    .text("purpose", "user_data")
                    .text("expires_after[anchor]", "created_at")
                    .text("expires_after[seconds]", "3600")
                    .part("file", file);
                Ok(self
                    .client
                    .post(format!("{}/files", self.base))
                    .bearer_auth(self.key.trim())
                    .multipart(form))
            },
            false,
        )
        .await?;
        data["id"]
            .as_str()
            .filter(|s| {
                s.starts_with("file-")
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
            .map(str::to_owned)
            .ok_or_else(|| {
                tr(
                    "Missing OpenAI file ID.",
                    "Brak identyfikatora pliku OpenAI.",
                )
                .into()
            })
    }

    async fn remove(&self, id: &str) -> Result<bool> {
        let deleted = send(
            || {
                Ok(self
                    .client
                    .delete(format!("{}/files/{id}", self.base))
                    .bearer_auth(self.key.trim())
                    .timeout(Duration::from_secs(15)))
            },
            true,
        )
        .await?;
        Ok(deleted["deleted"] == true && deleted["id"] == id)
    }

    pub async fn transcribe(
        &self,
        wav: Vec<u8>,
        windows: &[[u64; 3]],
        examples: &[[u64; 3]],
        languages: &[String],
        bill: &mut impl FnMut(pricing::Charge) -> Result<()>,
        cleanup_warning: &mut bool,
    ) -> Result<String> {
        let id = self.upload(wav).await?;
        let response = async {
            let body = send(
                || {
                    Ok(self
                        .client
                        .post(format!("{}/responses", self.base))
                        .bearer_auth(self.key.trim())
                        .json(&request(&id, windows, examples, languages)))
                },
                false,
            )
            .await?;
            bill(pricing::price(MODEL, &body))?;
            crate::notes::response_text("openai", &body, "transcript")
        }
        .await;
        // Even incomplete and unparseable responses may incur charges.
        // Expiry also covers interrupted uploads and application shutdown.
        *cleanup_warning |= !self.remove(&id).await.unwrap_or(false);
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    #[tokio::test]
    async fn astra_binary_upload_bills_and_deletes_even_on_incomplete_response() {
        fixture(false).await;
    }

    #[test]
    fn astra_paid_retry_needs_bounded_backoff() {
        for code in [429, 503] {
            assert_eq!(retry_delay(code, Some("2"), false), Some(2));
            assert_eq!(retry_delay(code, None, false), None);
            assert_eq!(retry_delay(code, Some("90"), false), None);
        }
        assert_eq!(retry_delay(504, Some("2"), false), None);
        assert_eq!(retry_delay(504, None, true), Some(1));
    }

    #[tokio::test]
    async fn astra_retries_a_failed_connection_once() {
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let calls = std::cell::Cell::new(0);
        let result = send(
            || {
                calls.set(calls.get() + 1);
                Ok(client.post(format!("http://{addr}/responses")))
            },
            false,
        )
        .await;
        assert!(result.is_err());
        assert_eq!(calls.get(), 2);
    }

    #[tokio::test]
    async fn astra_keeps_paid_result_when_cleanup_retry_fails() {
        fixture(true).await;
    }

    async fn fixture(complete: bool) {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = Api {
            client: Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap(),
            base: format!("http://{}", server.local_addr().unwrap()),
            key: "fixture".into(),
        };
        let worker = tokio::spawn(async move {
            let mut replies = vec![("POST /files ", 200, json!({"id":"file-test"}))];
            if complete {
                replies.push(("POST /responses ", 503, json!({})));
            }
            replies.push(("POST /responses ",200,json!({
                "status":if complete {"completed"}else{"incomplete"},
                "output":[{"type":"message","content":[{"type":"output_text","text":"transcript"}]}],
                "usage":{"input_tokens":100,"output_tokens":10}})));
            for _ in 0..if complete { 2 } else { 1 } {
                replies.push((
                    "DELETE /files/file-test ",
                    if complete { 503 } else { 200 },
                    json!({"id":"file-test","deleted":true}),
                ));
            }
            for (method, status, response) in replies {
                let mut stream = BufReader::new(server.accept().await.unwrap().0);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                assert!(line.starts_with(method));
                let mut size = 0;
                loop {
                    line.clear();
                    assert!(stream.read_line(&mut line).await.unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(len) = line.to_lowercase().strip_prefix("content-length: ") {
                        size = len.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0u8; size];
                stream.read_exact(&mut body).await.unwrap();
                if method == "POST /files " {
                    assert!(body.windows(6).any(|s| s == b"RIFF\x00\xff"));
                    let form = String::from_utf8_lossy(&body);
                    for field in ["audio/wav", "user_data", "expires_after[seconds]", "3600"] {
                        assert!(form.contains(field));
                    }
                } else if method == "POST /responses " {
                    let request: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(
                        request["input"][0]["content"][0],
                        json!({"type":"input_audio","file_id":"file-test"})
                    );
                    assert_eq!(request["store"], false);
                    assert_eq!(request["model"], MODEL);
                }
                let json = response.to_string();
                let reply = format!(
                    "HTTP/1.1 {status} Result\r\nContent-Type: application/json\r\nContent-Length: {}\r\nRetry-After: 1\r\nConnection: close\r\n\r\n{json}",
                    json.len()
                );
                stream.get_mut().write_all(reply.as_bytes()).await.unwrap();
            }
        });
        let mut charges = vec![];
        let mut warning = false;
        let result = api
            .transcribe(
                b"RIFF\x00\xff".to_vec(),
                &[[1, 0, 1000]],
                &[],
                &[],
                &mut |c| {
                    charges.push(c);
                    Ok(())
                },
                &mut warning,
            )
            .await;
        tokio::time::timeout(Duration::from_secs(8), worker)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(warning, complete);
        if complete {
            assert_eq!(result.unwrap(), "transcript");
        } else {
            assert!(result.is_err());
        }
        assert_eq!(charges.len(), 1);
        assert_eq!((charges[0].input, charges[0].output), (100, 10));
    }
}
