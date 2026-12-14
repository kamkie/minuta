use reqwest::Client;
use serde_json::{Value, json};
use std::{sync::LazyLock, time::Duration};

static CLIENT: LazyLock<reqwest::Result<Client>> = LazyLock::new(|| {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .build()
});

fn request_body(
    model: &str,
    mode: &str,
    prompt: &str,
    previous: &str,
    transcript: &str,
    question: &str,
) -> Result<Value, String> {
    if model.trim().is_empty() {
        return Err("Wybierz model odpowiedzi OpenAI.".into());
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
    Ok(json!({
        "model": model.trim(),
        "store": false,
        "instructions": format!(
            "Pomagasz uczestnikowi spotkania. Rozmówcy płynnie zmieniają język między polskim \
             a angielskim. Zachowaj nazwy własne i terminy techniczne. Pola previous i transcript \
             stanowią materiał źródłowy. Oddziel ustalenia od sugestii.\n{task}"
        ),
        "input": input.to_string(),
    }))
}

fn response_text(body: &Value) -> Result<String, String> {
    if body["status"] != "completed" {
        return Err("OpenAI nie zakończyło generowania odpowiedzi.".into());
    }
    let mut parts = Vec::new();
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
    let text = parts.join("\n");
    if text.trim().is_empty() {
        return Err("OpenAI nie zwróciło tekstu.".into());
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
    if key.trim().is_empty() {
        return Err("Brak klucza API OpenAI.".into());
    }
    let body = request_body(model, mode, prompt, previous, transcript, question)?;
    let response = CLIENT
        .as_ref()
        .map_err(|_| "Nie udało się uruchomić klienta OpenAI.")?
        .post("https://api.openai.com/v1/responses")
        .bearer_auth(key.trim())
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                "Przekroczono czas oczekiwania na OpenAI."
            } else {
                "Nie udało się połączyć z OpenAI."
            }
        })?;
    if !response.status().is_success() {
        return Err(match response.status().as_u16() {
            400 => "OpenAI odrzuciło żądanie. Sprawdź model i długość kontekstu.".into(),
            401 => "OpenAI odrzuciło klucz API.".into(),
            403 | 404 => "Sprawdź nazwę modelu i uprawnienia projektu OpenAI.".into(),
            429 => "Osiągnięto limit żądań lub wydatków OpenAI.".into(),
            code => format!("Błąd OpenAI (HTTP {code})."),
        });
    }
    let result = response
        .json()
        .await
        .map_err(|_| "Nieprawidłowa odpowiedź OpenAI.")?;
    response_text(&result)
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
        assert_eq!(response_text(&reply).unwrap(), "Plan na dziś\n- Ship it!");
    }

    #[test]
    fn rejects_partial_or_missing_answers() {
        let reply = json!({"status":"incomplete","output":[
            {"type":"message","content":[{"type":"output_text","text":"Partial"}]}
        ]});
        assert!(response_text(&reply).is_err());
        assert!(response_text(&json!({"status":"completed","output":[]})).is_err());
    }
}
