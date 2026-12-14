use reqwest::Client;
use serde_json::{Value, json};
use std::{sync::LazyLock, time::Duration};

static CLIENT: LazyLock<reqwest::Result<Client>> = LazyLock::new(|| {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .build()
});

pub fn provider(model: &str) -> &'static str {
    let model = model.trim();
    if model.starts_with("gemini-") {
        "gemini"
    } else if model.starts_with("claude-") {
        "claude"
    } else {
        "openai"
    }
}

fn request_body(
    model: &str,
    mode: &str,
    prompt: &str,
    previous: &str,
    transcript: &str,
    question: &str,
) -> Result<Value, String> {
    if model.trim().is_empty() {
        return Err("Wybierz model odpowiedzi.".into());
    }
    let mut input = json!({"previous": previous, "transcript": transcript});
    let task = match mode {
        "hint" => format!(
            "W języku ostatniej wypowiedzi zaproponuj jeden konkretny następny krok albo krótką \
             odpowiedź gotową do wypowiedzenia. Nawiąż do szczegółu z rozmowy. Gdy brakuje \
             danych, podsuń pytanie doprecyzowujące.\n{}",
            prompt.trim()
        ),
        "summary" => format!(
            "Zaktualizuj poprzednie podsumowanie i zwróć całość w zwięzłym Markdown \
            w głównym języku rozmowy. Uwzględnij decyzje, zadania z podanymi osobami i terminami \
            oraz otwarte pytania. Zachowaj aktualne ustalenia i uwzględnij późniejsze korekty.\n{}",
            prompt.trim()
        ),
        "ask" if !question.trim().is_empty() => {
            input["question"] = json!(question.trim());
            "Odpowiedz zwięźle na pytanie z pola question w jego języku, uwzględniając przebieg spotkania.".into()
        }
        "ask" => return Err("Wpisz pytanie.".into()),
        _ => return Err("Nieznany tryb asystenta.".into()),
    };
    let instructions = format!(
        "Pomagasz uczestnikowi spotkania. Rozmówcy mogą zmieniać język w trakcie rozmowy. \
         Uwzględnij oznaczenia mówców, w tym imiona uczestników zdalnych, jeśli je podano. \
         Zachowaj nazwy własne i terminy techniczne. Pola previous i transcript stanowią \
         materiał źródłowy. Oddziel ustalenia od sugestii.\n{task}"
    );
    let input = input.to_string();
    let model = model.trim();
    Ok(match provider(model) {
        "gemini" => {
            if !model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
            {
                return Err("Nieprawidłowa nazwa modelu Gemini.".into());
            }
            json!({
                "systemInstruction": {"parts":[{"text":instructions}]},
                "contents": [{"role":"user","parts":[{"text":input}]}],
            })
        }
        "claude" => json!({
            "model": model,
            "system": instructions,
            "max_tokens": 4096,
            "messages": [{"role":"user","content":input}],
        }),
        _ => {
            let mut payload = json!({
                "model": model, "store": false,
                "instructions": instructions, "input": input,
            });
            if matches!(mode, "hint" | "ask") {
                payload["stream"] = json!(true);
            }
            if (model == "gpt-6-luna" && mode != "summary")
                || (model == "gpt-6.1-terra" && mode == "hint")
            {
                payload["reasoning"] = json!({"effort":"none"});
            }
            payload
        }
    })
}

fn model_page(service: &str, body: &Value) -> Result<(Vec<String>, Option<String>), String> {
    let google = service == "gemini";
    let rows = body[if google { "models" } else { "data" }]
        .as_array()
        .ok_or("Brak listy modeli.")?;
    let ids = rows
        .iter()
        .filter_map(|row| {
            if google
                && row["supportedGenerationMethods"]
                    .as_array()
                    .is_some_and(|methods| !methods.iter().any(|m| m == "generateContent"))
            {
                return None;
            }
            let id = row[if google { "name" } else { "id" }]
                .as_str()?
                .trim_start_matches("models/");
            let supported = match service {
                "openai" => {
                    id.starts_with("gpt-")
                        || id.starts_with("chatgpt-")
                        || id.starts_with("o3")
                        || id.starts_with("o4")
                }
                "claude" => id.starts_with("claude-"),
                "gemini" => id.starts_with("gemini-"),
                _ => false,
            };
            let excluded = [
                "audio",
                "live",
                "tts",
                "realtime",
                "transcrib",
                "image",
                "embedding",
                "moderation",
                "search-preview",
                "computer-use",
                "codex",
                "translate",
                "video",
                "robotics",
            ];
            (supported && !excluded.iter().any(|part| id.contains(part))).then(|| id.to_owned())
        })
        .collect();
    let next = match service {
        "gemini" => body["nextPageToken"].as_str(),
        "claude" if body["has_more"] == true => body["last_id"].as_str(),
        _ => None,
    };
    Ok((ids, next.filter(|s| !s.is_empty()).map(str::to_owned)))
}

#[tauri::command]
pub async fn list_models(service: String, account: String) -> Result<Vec<String>, String> {
    let key = crate::live::provider_key(&service, &account)?;
    let client = CLIENT
        .as_ref()
        .map_err(|_| "Nie można uruchomić klienta API.")?;
    let mut ids = std::collections::BTreeSet::new();
    let mut cursor = None;
    loop {
        let mut req = match service.as_str() {
            "gemini" => client
                .get("https://generativelanguage.googleapis.com/v1beta/models")
                .header("x-goog-api-key", key.trim())
                .query(&[("pageSize", "100")]),
            "claude" => client
                .get("https://api.anthropic.com/v1/models")
                .header("anthropic-version", "2026-10-21")
                .bearer_auth(key.trim())
                .query(&[("limit", "100")]),
            "openai" => client
                .get("https://api.openai.com/v1/models")
                .bearer_auth(key.trim()),
            _ => return Err("Nieznany dostawca.".into()),
        };
        if let Some(ref token) = cursor {
            req = req.query(&[(
                if service == "gemini" {
                    "pageToken"
                } else {
                    "after_id"
                },
                token,
            )]);
        }
        let response = req
            .timeout(Duration::from_secs(12))
            .send()
            .await
            .map_err(|_| "Błąd połączenia z katalogiem modeli.")?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status()));
        }
        let body: Value = response
            .json()
            .await
            .map_err(|_| "Błędna odpowiedź katalogu.")?;
        let (page, next) = model_page(&service, &body)?;
        ids.extend(page);
        if next.is_none() {
            break;
        }
        if next == cursor {
            return Err("Powtórzona strona katalogu.".into());
        }
        cursor = next;
    }
    Ok(ids.into_iter().collect())
}

fn response_text(service: &str, body: &Value) -> Result<String, String> {
    let mut parts = Vec::new();
    match service {
        "gemini" => {
            let candidate = &body["candidates"][0];
            if candidate["finishReason"] != "STOP" {
                return Err("Gemini nie zwróciło pełnej odpowiedzi.".into());
            }
            for part in candidate["content"]["parts"]
                .as_array()
                .ok_or("Brak wyniku Gemini.")?
            {
                if part["thought"] != true
                    && let Some(text) = part["text"].as_str()
                {
                    parts.push(text);
                }
            }
        }
        "claude" => {
            if body["stop_reason"] != "end_turn" {
                return Err("Claude nie zwrócił pełnej odpowiedzi.".into());
            }
            for part in body["content"].as_array().ok_or("Brak wyniku Claude.")? {
                if part["type"] == "text"
                    && let Some(text) = part["text"].as_str()
                {
                    parts.push(text);
                }
            }
        }
        _ => {
            if body["status"] != "completed" {
                return Err("OpenAI nie zakończyło generowania odpowiedzi.".into());
            }

            for item in body["output"].as_array().ok_or("Brak wyniku OpenAI.")? {
                if item["type"] == "message"
                    && let Some(content) = item["content"].as_array()
                {
                    for part in content {
                        if part["type"] == "output_text"
                            && let Some(text) = part["text"].as_str()
                        {
                            parts.push(text);
                        }
                    }
                }
            }
        }
    }
    let text = parts.join("\n");
    if text.trim().is_empty() {
        return Err(format!("Brak tekstu w odpowiedzi API ({service})."));
    }
    Ok(text.trim().to_owned())
}

pub struct Reply {
    pub text: Result<String, String>,
    pub charge: crate::pricing::Charge,
}

// Buffer bytes across HTTP chunks, including splits inside a UTF-8 character.
#[derive(Default)]
struct OpenAiEvents {
    line: Vec<u8>,
    data: Vec<u8>,
}

impl OpenAiEvents {
    fn push(&mut self, chunk: &[u8], on_delta: &impl Fn(&str)) -> Result<Option<Value>, String> {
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
                let mut event: Value = serde_json::from_slice(&self.data)
                    .map_err(|_| "Nieprawidłowe zdarzenie OpenAI.")?;
                self.data.clear();
                match event["type"].as_str() {
                    Some("response.output_text.delta") => {
                        if let Some(text) = event["delta"].as_str().filter(|s| !s.is_empty()) {
                            on_delta(text);
                        }
                    }
                    // The terminal response carries usage even for some partial answers.
                    Some("response.completed" | "response.incomplete" | "response.failed") => {
                        if event["response"].is_object() {
                            return Ok(Some(event["response"].take()));
                        }
                        return Err("Brak końcowej odpowiedzi OpenAI.".into());
                    }
                    Some("error") => return Err("Błąd strumienia OpenAI.".into()),
                    _ => {}
                }
            }
            self.line.clear();
        }
        Ok(None)
    }
}

async fn stream_response(
    mut response: reqwest::Response,
    on_delta: impl Fn(&str) + Send + Sync,
) -> Result<Value, String> {
    let mut events = OpenAiEvents::default();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Przerwano połączenie z OpenAI.")?
    {
        if let Some(result) = events.push(&chunk, &on_delta)? {
            return Ok(result);
        }
    }
    Err("Strumień OpenAI zakończył się bez pełnej odpowiedzi.".into())
}

#[allow(clippy::too_many_arguments)]
pub async fn ask(
    key: &str,
    model: &str,
    mode: &str,
    prompt: &str,
    previous: &str,
    transcript: &str,
    question: &str,
    on_delta: impl Fn(&str) + Send + Sync,
) -> Result<Reply, String> {
    let model = model.trim();
    let service = provider(model);
    let name = match service {
        "gemini" => "Gemini",
        "claude" => "Claude",
        _ => "OpenAI",
    };
    let key = key.trim();
    if key.is_empty() {
        return Err(format!("Brak klucza API {name}."));
    }
    let body = request_body(model, mode, prompt, previous, transcript, question)?;
    let client = CLIENT
        .as_ref()
        .map_err(|_| format!("Nie udało się uruchomić klienta {name}."))?;
    let request = match service {
        "gemini" => client
            .post(format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
            ))
            .header("x-goog-api-key", key),
        "claude" => client
            .post("https://api.anthropic.com/v1/messages")
            .header("anthropic-version", "2026-10-21")
            .bearer_auth(key),
        _ => client
            .post("https://api.openai.com/v1/responses")
            .bearer_auth(key),
    };
    let response = request.json(&body).send().await.map_err(|e| {
        if e.is_timeout() {
            format!("Przekroczono czas oczekiwania na {name}.")
        } else {
            format!("Nie udało się połączyć z {name}.")
        }
    })?;
    if !response.status().is_success() {
        return Err(match response.status().as_u16() {
            400 => format!("Sprawdź klucz API, model i długość kontekstu w {name}."),
            401 => format!("Odrzucono klucz API {name}."),
            403 | 404 => format!("Sprawdź nazwę modelu i uprawnienia projektu {name}."),
            429 => format!("Osiągnięto limit żądań lub wydatków w {name}."),
            code => format!("Błąd {name} (HTTP {code})."),
        });
    }
    let result = if body["stream"] == true {
        stream_response(response, on_delta).await?
    } else {
        response
            .json()
            .await
            .map_err(|_| format!("Nieprawidłowa odpowiedź {name}."))?
    };
    Ok(Reply {
        charge: crate::pricing::price(model, &result),
        text: response_text(service, &result),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "Explicit catalog check using the selected Minuta profile"]
    async fn configured_catalog() {
        let service = std::env::var("MINUTA_CATALOG_SERVICE").unwrap();
        let profile = std::env::var("MINUTA_CATALOG_PROFILE").unwrap();
        let ids = list_models(service.clone(), profile).await.unwrap();
        assert!(!ids.is_empty());
        assert!(ids.iter().all(|id| provider(id) == service));
        println!("{} analysis models", ids.len());
    }

    #[test]
    fn catalogs_keep_text_models_and_handle_pagination() {
        let google = json!({"models":[{"name":"models/gemini-4-neon","supportedGenerationMethods":["generateContent"]},{"name":"models/gemini-4-live","supportedGenerationMethods":["bidiGenerateContent"]}],"nextPageToken":"two"});
        assert_eq!(
            model_page("gemini", &google).unwrap(),
            (vec!["gemini-4-neon".into()], Some("two".into()))
        );
        let openai = json!({"data":[{"id":"gpt-6.3-astra"},{"id":"gpt-live-transcribe"},{"id":"gpt-image-2"}]});
        assert_eq!(model_page("openai", &openai).unwrap().0, ["gpt-6.3-astra"]);
        let claude = json!({"data":[{"id":"claude-opus-5-5"}],"has_more":true,"last_id":"last"});
        assert_eq!(
            model_page("claude", &claude).unwrap().1.as_deref(),
            Some("last")
        );
        assert!(model_page("openai", &json!({})).is_err());
    }

    #[test]
    fn selected_luna_uses_low_latency_for_questions() {
        let req = request_body("gpt-6-luna", "ask", "", "", "s", "Which?").unwrap();
        assert_eq!(req["reasoning"]["effort"], "none");
        assert!(
            request_body("gpt-6-luna", "summary", "", "", "s", "")
                .unwrap()
                .get("reasoning")
                .is_none()
        );
    }

    #[test]
    fn streams_interactive_openai_requests_and_speeds_up_terra_hints() {
        let body = |model, mode| request_body(model, mode, "", "", "Treść", "Kiedy?").unwrap();
        let hint = body("gpt-6.1-terra", "hint");
        assert_eq!(hint["stream"], true);
        assert_eq!(hint["reasoning"]["effort"], "none");
        let question = body("gpt-6.1-terra", "ask");
        assert_eq!(question["stream"], true);
        assert!(question.get("reasoning").is_none());
        let summary = body("gpt-6.1-terra", "summary");
        assert!(summary.get("stream").is_none() && summary.get("reasoning").is_none());
        for model in ["claude-test", "gemini-test"] {
            assert!(body(model, "hint").get("stream").is_none());
        }
    }

    #[test]
    fn streamed_utf8_deltas_precede_terminal_usage() {
        let mut events = OpenAiEvents::default();
        let chunks = std::cell::RefCell::new(Vec::new());
        let emit = |text: &str| chunks.borrow_mut().push(text.to_owned());
        let stream = concat!(
            ": ping\r\n\r\n",
            "data: {\"type\":\"response.reasoning_text.delta\",\"delta\":\"skip\"}\n\n",
            "event: response.output_text.delta\r\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Zażółć\"}\r\n\r\n",
            "data: {\"type\":\"response.output_text.delta\",\ndata: \"delta\":\" gęślą\"}\n\n",
            "data: {\"type\":\"response.output_text.done\",\"text\":\"Zażółć gęślą\"}\n\n",
        );
        for byte in stream.as_bytes().chunks(1) {
            assert!(events.push(byte, &emit).unwrap().is_none());
        }
        assert_eq!(*chunks.borrow(), ["Zażółć", " gęślą"]);
        let done = json!({"type":"response.completed","response":{
            "status":"completed", "usage":{"input_tokens":100, "output_tokens":20},
            "output":[{"type":"message","content":[{"type":"output_text","text":"Zażółć gęślą"}]}]
        }});
        let body = events
            .push(
                format!("data: {done}\n\ndata: [DONE]\n\n").as_bytes(),
                &emit,
            )
            .unwrap()
            .unwrap();
        assert_eq!(response_text("openai", &body).unwrap(), "Zażółć gęślą");
        let charge = crate::pricing::price("gpt-6.1-terra", &body);
        assert_eq!(
            (charge.input, charge.output, charge.usd),
            (100, 20, Some(0.0002))
        );
        assert_eq!(chunks.borrow().len(), 2);
    }

    #[test]
    fn incomplete_stream_retains_usage_without_accepting_partial_answer() {
        let terminal = json!({"type":"response.incomplete","response":{
            "status":"incomplete","usage":{"input_tokens":50,"output_tokens":3}
        }});
        let body = OpenAiEvents::default()
            .push(format!("data: {terminal}\n\n").as_bytes(), &|_| {})
            .unwrap()
            .unwrap();
        assert!(response_text("openai", &body).is_err());
        assert_eq!(crate::pricing::price("gpt-6.1-terra", &body).output, 3);
        for invalid in ["data: {\"type\":\"error\"}\n\n", "data: invalid\n\n"] {
            assert!(
                OpenAiEvents::default()
                    .push(invalid.as_bytes(), &|_| {})
                    .is_err()
            );
        }
    }

    #[test]
    fn separates_context_and_custom_instructions() {
        for mode in ["hint", "ask", "summary"] {
            let body = request_body(
                " model-x ",
                mode,
                "Dopytaj o CI",
                "Plan A",
                "Move to B.",
                "Kiedy?",
            )
            .unwrap();
            assert_eq!(body["model"], "model-x");
            assert_eq!(body["store"], false);
            let instructions = body["instructions"].as_str().unwrap();
            assert_eq!(instructions.contains("Dopytaj o CI"), mode != "ask");
            assert!(!instructions.contains("Move to B."));
            let input: Value = serde_json::from_str(body["input"].as_str().unwrap()).unwrap();
            assert_eq!(input["previous"], "Plan A");
            assert_eq!(input["transcript"], "Move to B.");
            assert_eq!(input["question"] == "Kiedy?", mode == "ask");
        }
        assert!(request_body("x", "ask", "", "", "", " ").is_err());
        assert!(request_body("x", "other", "", "", "", "").is_err());
    }

    #[test]
    fn combines_message_text_and_skips_reasoning() {
        let reply = json!({"status":"completed","output":[
            {"type":"reasoning","summary":[]},
            {"type":"message","content":[{"type":"output_text","text":"Plan na dziś"}]},
            {"type":"message","content":[{"type":"output_text","text":"- Ship it!"}]}
        ]});
        assert_eq!(
            response_text("openai", &reply).unwrap(),
            "Plan na dziś\n- Ship it!"
        );
    }

    #[test]
    fn rejects_partial_or_missing_answers() {
        let reply = json!({"status":"incomplete","output":[
            {"type":"message","content":[{"type":"output_text","text":"Partial"}]}
        ]});
        assert!(response_text("openai", &reply).is_err());
        assert!(response_text("openai", &json!({"status":"completed","output":[]})).is_err());
    }

    #[test]
    fn routes_models_and_formats_provider_requests() {
        assert_eq!(provider("gpt-example"), "openai");
        assert_eq!(provider(" gemini-example "), "gemini");
        assert_eq!(provider("claude-test"), "claude");
        let body = |model| request_body(model, "ask", "", "", "Ana: Hola", "¿Qué dijo?");
        let gemini = body("gemini-example").unwrap();
        let claude = body("claude-test").unwrap();
        assert_eq!(
            gemini["systemInstruction"]["parts"][0]["text"],
            claude["system"]
        );
        let input = &gemini["contents"][0]["parts"][0]["text"];
        assert!(input.as_str().unwrap().contains("Ana: Hola"));
        assert_eq!(input, &claude["messages"][0]["content"]);
        assert_eq!(claude["model"], "claude-test");
        assert!(body("gemini-bad/path").is_err());
    }

    #[test]
    fn reads_complete_gemini_and_claude_text_only() {
        let mut gemini = json!({"candidates":[{"finishReason":"STOP","content":{"parts":[
            {"thought":true,"text":"Skip"},{"text":"Hola"}
        ]}}]});
        let mut claude = json!({"stop_reason":"end_turn","content":[
            {"type":"thinking","thinking":"Skip"},{"type":"text","text":"Hola"}
        ]});
        assert_eq!(response_text("gemini", &gemini).unwrap(), "Hola");
        assert_eq!(response_text("claude", &claude).unwrap(), "Hola");
        gemini["candidates"][0]["finishReason"] = json!("MAX_TOKENS");
        claude["stop_reason"] = json!("max_tokens");
        assert!(response_text("gemini", &gemini).is_err());
        assert!(response_text("claude", &claude).is_err());
    }
}
