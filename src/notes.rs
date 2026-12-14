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
        _ => json!({
            "model": model,
            "store": false,
            "instructions": instructions,
            "input": input,
        }),
    })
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

pub async fn ask(
    key: &str,
    model: &str,
    mode: &str,
    prompt: &str,
    previous: &str,
    transcript: &str,
    question: &str,
) -> Result<String, String> {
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
    let result = response
        .json()
        .await
        .map_err(|_| format!("Nieprawidłowa odpowiedź {name}."))?;
    response_text(service, &result)
}

#[cfg(test)]
mod tests {
    use super::*;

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
