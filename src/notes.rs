use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::Client;
use serde_json::{Value, json};
use std::{sync::LazyLock, time::Duration};

static CLIENT: LazyLock<reqwest::Result<Client>> = LazyLock::new(|| {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(240))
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

#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub struct Extra {
    pub image: Option<String>,
    pub last_qa: Option<String>,
    pub recent_hints: Vec<String>,
    pub goal: String,
    pub topics: Vec<crate::store::Topic>,
    pub requirements: Vec<String>,
    #[serde(skip)]
    pub thread: Vec<Value>,
}

const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_QA_CHARS: usize = 1500;

fn validate_jpeg(data: &str) -> Result<(), String> {
    let size_error = crate::i18n::tr(
        "Image exceeds the 4 MiB limit.",
        "Obraz przekracza limit 4 MiB.",
    );
    if data.len() > MAX_IMAGE_BYTES.div_ceil(3) * 4 {
        return Err(size_error.into());
    }
    let bytes = STANDARD
        .decode(data)
        .map_err(|_| crate::i18n::tr("Invalid image data.", "Nieprawidłowe dane obrazu."))?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(size_error.into());
    }
    if !bytes.starts_with(&[0xff, 0xd8, 0xff]) || !bytes.ends_with(&[0xff, 0xd9]) {
        return Err(crate::i18n::tr("Expected a JPEG image.", "Oczekiwano obrazu JPEG.").into());
    }
    Ok(())
}

pub fn take_title(summary: &mut String) -> Option<String> {
    let (first, rest) = summary.trim_start().split_once('\n')?;
    let title = first.trim().strip_prefix("TITLE:")?.trim();
    if title.is_empty()
        || title.chars().any(char::is_control)
        || title.chars().count() > 100
        || rest.trim().is_empty()
    {
        return None;
    }
    let title = title.to_owned();
    *summary = rest.trim_start().to_owned();
    Some(title)
}

fn request_body(
    model: &str,
    mode: &str,
    prompt: &str,
    previous: &str,
    transcript: &str,
    question: &str,
    extra: &Extra,
) -> Result<Value, String> {
    if model.trim().eq_ignore_ascii_case("whisper") {
        return Err(crate::i18n::tr(
            "Whisper is for transcription only.",
            "Whisper służy wyłącznie do transkrypcji.",
        )
        .into());
    }
    if model.trim().is_empty() {
        return Err(crate::i18n::tr("Select an answer model.", "Wybierz model odpowiedzi.").into());
    }
    let mut input = json!({"previous": previous, "transcript": transcript});
    let mut image = None;
    let task = match mode {
        "hint" => {
            input["topics"] = json!(extra.topics);
            input["goal"] = json!(extra.goal.trim());
            input["recent_hints"] = json!(extra.recent_hints);
            let mut hint = if prompt.trim().is_empty() {
                crate::i18n::tr(
                    "Give me one sentence I can say directly.",
                    "Podaj jedno zdanie, które mogę powiedzieć wprost.",
                )
                .to_owned()
            } else {
                prompt.trim().to_owned()
            };
            if let Some(qa) = extra
                .last_qa
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                input["last_qa"] = json!(qa.chars().take(MAX_QA_CHARS).collect::<String>());
                hint.push_str("\nPole last_qa to pomocniczy kontekst z ostatniego pytania do asystenta i jego odpowiedzi.");
            }
            format!(
                "Pomóż mi (Ja) osiągnąć mój cel (goal). Gdy go nie wpisałem, wywnioskuj moją rolę i zamiar \
                z moich wypowiedzi i otwartych tematów. Uwzględnij aktualny moment rozmowy i wcześniejsze ustalenia.\n\
                Odpowiedz na ostatnie otwarte pytanie skierowane do mnie. Gdy prowadzę rozmowę, wybierz najważniejszą \
                lukę, sprzeczność lub decyzję i zaproponuj konkretne dopytanie albo następny krok. \
                Mów w moim imieniu w języku rozmowy, opierając się na znanych faktach. \
                recent_hints i last_qa to pomoc asystenta. Odróżnij je od słów uczestników. \
                Podpowiedź powinna wnosić coś nowego względem tych propozycji i pytań, które już padły. \
                Jeśli warto teraz zabrać głos, zastosuj instrukcję: {hint}\n\
                Gdy słucham relacji, nagrania, dialogu innych osób, czekam na odpowiedź lub brakuje użytecznego \
                kroku, pomiń podpowiedź i zwróć sam wiersz TOPICS. Wątki opowieści należą do streszczenia.\n\
                topics to pamięć spraw do załatwienia. Aktualizuj istniejący tytuł dokładnie, łącz powiązane szczegóły. \
                Status open oznacza, że wciąż brakuje istotnej części odpowiedzi. Sama wzmianka nie wystarcza. \
                Zmień open na covered po konkretnej odpowiedzi, na deferred po wyraźnym odłożeniu. \
                Sprawy covered i deferred są zamknięte dla podpowiedzi. \
                Dodaj najwyżej jedną nową sprawę open, gdy z rozmowy wynika konkretna luka istotna dla celu. \
                Przy pustym goal podstawą dodania jest moja własna wypowiedź (Ja). \
                Każda zmiana zawiera krótki dosłowny cytat quote z jednej wypowiedzi w transcript \
                i detail opisujący co wiadomo i czego brakuje lub jak rozstrzygnięto sprawę.\n\
                Zakończ osobnym wierszem TOPICS: i tablicą JSON samych zmian. Przykład:\n\
                TOPICS: [{{\"title\":\"Decyzja o wydaniu\",\"status\":\"open\",\"detail\":\"Testy kończą się w czwartek. Brakuje osoby zatwierdzającej.\",\"quote\":\"Kto zatwierdzi wydanie po czwartkowych testach?\"}}]\n\
                Gdy brak zmian, podaj TOPICS: []."
            )
        }
        "final" | "digest" => {
            let stage = if mode == "final" {
                "Przygotuj kompletną notatkę ze spotkania w Markdown. Przed nią wypisz jeden wiersz TITLE: i po spacji konkretny tytuł (3–8 słów), potem zacznij notatkę."
            } else {
                "Opracowujesz fragment długiego spotkania. Zaktualizuj roboczy skrót previous, zachowując kluczowe szczegóły wszystkich części, mówców, czasy, liczby i korekty potrzebne do wykonania instrukcji końcowej. Zwróć sam skrót do dalszej syntezy."
            };
            format!(
                "{stage}\nPole transcript zawiera materiały ze spotkania lub ich dalszy ciąg. \
                Uwzględnij też wcześniejsze części z previous. Rozróżnij wypowiedzi uczestników, \
                notatki użytkownika i wybrane odpowiedzi AI. Rozstrzygaj rozbieżności na podstawie \
                transkrypcji i późniejszych korekt. Ręczne notatki i wybrane wpisy są też w osobnych \
                sekcjach eksportu, więc wykorzystaj je jako kontekst.\nInstrukcja końcowa:\n{}",
                prompt.trim()
            )
        }
        "summary" => format!(
            "Zaktualizuj poprzednie podsumowanie i zwróć całość w zwięzłym Markdown \
            w języku wskazanym w instrukcji użytkownika lub, jeśli go nie wskazano, w głównym języku rozmowy. Uwzględnij decyzje, zadania z podanymi osobami i terminami \
            oraz otwarte pytania. Zachowaj aktualne ustalenia i uwzględnij późniejsze korekty.\n{}\n\
            Przed podsumowaniem wypisz jeden wiersz TITLE: i po spacji konkretny tytuł spotkania \
            w języku podsumowania (3–8 słów, zwykły tekst). W następnym wierszu zacznij podsumowanie.",
            prompt.trim()
        ),
        "ask" if !question.trim().is_empty() => {
            input["question"] = json!(question.trim());
            if !extra.thread.is_empty() {
                input["qa_history"] = json!(&extra.thread);
            }
            image = extra.image.as_deref();
            if let Some(data) = image {
                validate_jpeg(data)?;
                "Odpowiedz zwięźle na pytanie z pola question w jego języku, uwzględniając załączony obraz i przebieg spotkania.".into()
            } else {
                "Odpowiedz zwięźle na pytanie z pola question w jego języku, uwzględniając przebieg spotkania.".into()
            }
        }
        "ask" => return Err(crate::i18n::tr("Enter a question.", "Wpisz pytanie.").into()),
        _ => {
            return Err(
                crate::i18n::tr("Unknown assistant mode.", "Nieznany tryb asystenta.").into(),
            );
        }
    };
    let mut instructions = format!(
        "Pomagasz uczestnikowi spotkania. Rozmówcy mogą zmieniać język w trakcie rozmowy. \
         Uwzględnij oznaczenia mówców. Znak (?) oznacza niepewne przypisanie wypowiedzi. \
         Zachowaj nazwy własne i terminy techniczne. Pola previous i transcript stanowią \
         materiał źródłowy. Oddziel ustalenia od sugestii.\n{task}"
    );
    if matches!(mode, "hint" | "ask") && !extra.requirements.is_empty() {
        input["requirements"] = json!(extra.requirements);
        instructions.push_str("\nPole requirements zawiera materiały pomocnicze z nazwą pliku i numerem wiersza. Uwzględnij fragmenty istotne dla rozmowy. Odróżniaj oczekiwania z dokumentów od faktów potwierdzonych w rozmowie.");
    }
    if mode == "ask" && !prompt.trim().is_empty() {
        instructions.push('\n');
        instructions.push_str(prompt.trim());
    }
    if mode == "ask" && !extra.thread.is_empty() {
        instructions.push_str("\nPole qa_history zawiera wcześniejsze pytania i odpowiedzi, od najstarszej do najnowszej. Dopytanie dotyczy ostatniej z nich. Odróżniaj odpowiedzi asystenta od wypowiedzi uczestników.");
    }
    let input = input.to_string();
    let model = model.trim();
    Ok(match provider(model) {
        "gemini" => {
            if !model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
            {
                return Err(crate::i18n::tr(
                    "Invalid Gemini model name.",
                    "Nieprawidłowa nazwa modelu Gemini.",
                )
                .into());
            }
            let mut parts = vec![json!({"text":input})];
            if let Some(data) = image {
                parts.push(json!({"inlineData":{"mimeType":"image/jpeg","data":data}}));
            }
            let mut payload = json!({
                "systemInstruction": {"parts":[{"text":instructions}]},
                "contents": [{"role":"user","parts":parts}],
            });
            if model == "gemini-4-neon" && mode == "hint" {
                payload["generationConfig"] = json!({"thinkingConfig":{"thinkingLevel":"LOW"}});
            }
            payload
        }
        "claude" => {
            let content = match image {
                Some(data) => json!([
                    {"type":"image","source":{"type":"base64","media_type":"image/jpeg","data":data}},
                    {"type":"text","text":input}
                ]),
                None => Value::String(input),
            };
            json!({
                "model": model,
                "system": instructions,
                "max_tokens": if matches!(mode, "final" | "digest")
                    && model.split('-').find_map(|part| part.parse::<u32>().ok()).is_some_and(|generation| (4..100).contains(&generation)) { 16384 } else { 4096 },
                "messages": [{"role":"user","content":content}],
            })
        }
        _ => {
            let input = match image {
                Some(data) => json!([{"role":"user","content":[
                    {"type":"input_text","text":input},
                    {"type":"input_image","image_url":format!("data:image/jpeg;base64,{data}")}
                ]}]),
                None => Value::String(input),
            };
            let mut payload = json!({
                "model": model, "store": false,
                "instructions": instructions, "input": input,
            });
            if matches!(mode, "hint" | "ask") {
                payload["stream"] = json!(true);
            }
            if (model == "gpt-6-luna" && matches!(mode, "hint" | "ask"))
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
        .ok_or(crate::i18n::tr("No model list.", "Brak listy modeli."))?;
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
    let client = CLIENT.as_ref().map_err(|_| {
        crate::i18n::tr(
            "Could not start the API client.",
            "Nie można uruchomić klienta API.",
        )
    })?;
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
            _ => return Err(crate::i18n::tr("Unknown provider.", "Nieznany dostawca.").into()),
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
            .map_err(|_| {
                crate::i18n::tr(
                    "Could not connect to the model catalog.",
                    "Błąd połączenia z katalogiem modeli.",
                )
            })?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status()));
        }
        let body: Value = response.json().await.map_err(|_| {
            crate::i18n::tr(
                "Invalid response from the model catalog.",
                "Błędna odpowiedź katalogu.",
            )
        })?;
        let (page, next) = model_page(&service, &body)?;
        ids.extend(page);
        if next.is_none() {
            break;
        }
        if next == cursor {
            return Err(
                crate::i18n::tr("Duplicate catalog page.", "Powtórzona strona katalogu.").into(),
            );
        }
        cursor = next;
    }
    Ok(ids.into_iter().collect())
}

fn response_text(service: &str, body: &Value, mode: &str) -> Result<String, String> {
    let mut parts = Vec::new();
    // Keep an explicitly marked partial final note. An incomplete digest
    // must never silently become the input to the next part of the meeting.
    let truncated = mode == "final"
        && match service {
            "gemini" => body["candidates"][0]["finishReason"] == "MAX_TOKENS",
            "claude" => body["stop_reason"] == "max_tokens",
            _ => false,
        };
    match service {
        "gemini" => {
            let candidate = &body["candidates"][0];
            if candidate["finishReason"] != "STOP" && !truncated {
                return Err(crate::i18n::tr(
                    "Gemini returned an incomplete response.",
                    "Gemini nie zwróciło pełnej odpowiedzi.",
                )
                .into());
            }
            for part in candidate["content"]["parts"]
                .as_array()
                .ok_or(crate::i18n::tr(
                    "No result from Gemini.",
                    "Brak wyniku Gemini.",
                ))?
            {
                if part["thought"] != true
                    && let Some(text) = part["text"].as_str()
                {
                    parts.push(text);
                }
            }
        }
        "claude" => {
            if body["stop_reason"] != "end_turn" && !truncated {
                return Err(crate::i18n::tr(
                    "Claude returned an incomplete response.",
                    "Claude nie zwrócił pełnej odpowiedzi.",
                )
                .into());
            }
            for part in body["content"].as_array().ok_or(crate::i18n::tr(
                "No result from Claude.",
                "Brak wyniku Claude.",
            ))? {
                if part["type"] == "text"
                    && let Some(text) = part["text"].as_str()
                {
                    parts.push(text);
                }
            }
        }
        _ => {
            if body["status"] != "completed" {
                return Err(crate::i18n::tr(
                    "OpenAI did not finish generating the response.",
                    "OpenAI nie zakończyło generowania odpowiedzi.",
                )
                .into());
            }

            for item in body["output"].as_array().ok_or(crate::i18n::tr(
                "No result from OpenAI.",
                "Brak wyniku OpenAI.",
            ))? {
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
        return Err(localized_format!(
            crate::i18n::current(),
            "No text in the API response ({service}).",
            "Brak tekstu w odpowiedzi API ({service})."
        ));
    }
    let mut text = text.trim().to_owned();
    if truncated {
        let title = take_title(&mut text)
            .map(|t| format!("TITLE: {t}\n"))
            .unwrap_or_default();
        text = localized_format!(
            crate::i18n::current(),
            "{title}**Incomplete notes. The model reached its response length limit.**\n\n{text}",
            "{title}**Notatka niepełna. Model osiągnął limit długości odpowiedzi.**\n\n{text}"
        );
    }
    Ok(text)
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
                let mut event: Value = serde_json::from_slice(&self.data).map_err(|_| {
                    crate::i18n::tr("Invalid OpenAI event.", "Nieprawidłowe zdarzenie OpenAI.")
                })?;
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
                        return Err(crate::i18n::tr(
                            "No final response from OpenAI.",
                            "Brak końcowej odpowiedzi OpenAI.",
                        )
                        .into());
                    }
                    Some("error") => {
                        return Err(crate::i18n::tr(
                            "OpenAI stream error.",
                            "Błąd strumienia OpenAI.",
                        )
                        .into());
                    }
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
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(60), response.chunk())
        .await
        .map_err(|_| {
            crate::i18n::tr(
                "OpenAI stopped sending the response.",
                "OpenAI nie przesyła dalszej części odpowiedzi.",
            )
        })?
        .map_err(|_| {
            crate::i18n::tr(
                "Lost the connection to OpenAI.",
                "Przerwano połączenie z OpenAI.",
            )
        })?
    {
        if let Some(result) = events.push(&chunk, &on_delta)? {
            return Ok(result);
        }
    }
    Err(crate::i18n::tr(
        "The OpenAI stream ended without a complete response.",
        "Strumień OpenAI zakończył się bez pełnej odpowiedzi.",
    )
    .into())
}

#[derive(Debug)]
pub enum Failure {
    TooLong,
    Other(String),
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl Failure {
    pub fn message(self) -> String {
        match self {
            Self::TooLong => crate::i18n::tr("Context limit exceeded. Shorten the instructions or select a model with a larger context window.", "Przekroczono limit kontekstu. Skróć instrukcję lub wybierz model z większym kontekstem.").into(),
            Self::Other(message) => message,
        }
    }
}

fn input_too_long(status: u16, body: &str) -> bool {
    if status == 413 {
        return true;
    }
    let body = body.to_ascii_lowercase();
    matches!(status, 400 | 422)
        && ([
            "context_length_exceeded",
            "maximum context length",
            "exceeds the context window",
            "prompt is too long",
            "input is too long",
            "input exceeds the context window",
            "request_too_large",
            "too many input tokens",
        ]
        .iter()
        .any(|marker| body.contains(marker))
            || (body.contains("input token count") && body.contains("exceed")))
}

// Try the entire meeting first. Only a size rejection triggers smaller, ordered
// requests. Each accepted part is billed and its digest carried to the next one.
pub async fn compose<F: Future<Output = Result<String, Failure>>>(
    material: &str,
    mut send: impl FnMut(&'static str, String, String) -> F,
) -> Result<String, String> {
    let mut rest = material;
    let mut previous = String::new();
    let mut limit = rest.len();
    loop {
        let end = if rest.len() <= limit {
            rest.len()
        } else {
            let boundary = rest.floor_char_boundary(limit);
            rest[..boundary]
                .rfind('\n')
                .map(|i| i + 1)
                .filter(|&i| i >= boundary / 2)
                .unwrap_or(boundary)
        };
        let (part, tail) = rest.split_at(end);
        let mode = if tail.is_empty() { "final" } else { "digest" };
        match send(mode, previous.clone(), part.to_owned()).await {
            Ok(text) if tail.is_empty() => return Ok(text),
            Ok(text) => {
                previous = text;
                rest = tail;
            }
            Err(Failure::TooLong) if end > 1024 => limit = end / 2,
            Err(error) => return Err(error.message()),
        }
    }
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
    extra: &Extra,
    on_delta: impl Fn(&str) + Send + Sync,
) -> Result<Reply, Failure> {
    let model = model.trim();
    let service = provider(model);
    let name = match service {
        "gemini" => "Gemini",
        "claude" => "Claude",
        _ => "OpenAI",
    };
    let key = key.trim();
    if key.is_empty() {
        return Err(localized_format!(
            crate::i18n::current(),
            "Missing API key for {name}.",
            "Brak klucza API {name}."
        )
        .into());
    }
    let body = request_body(model, mode, prompt, previous, transcript, question, extra)?;
    let client = CLIENT.as_ref().map_err(|_| {
        localized_format!(
            crate::i18n::current(),
            "Could not start the {name} client.",
            "Nie udało się uruchomić klienta {name}."
        )
    })?;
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
    // Streaming requests use an idle timeout per chunk, so progress resets the clock.
    let request = match (body["stream"].as_bool(), mode) {
        (Some(true), _) => request,
        (_, "hint") => request.timeout(Duration::from_secs(60)),
        _ => request.timeout(Duration::from_secs(240)),
    };
    let response = request.json(&body).send().await.map_err(|e| {
        if e.is_timeout() {
            localized_format!(
                crate::i18n::current(),
                "{name} timed out.",
                "Przekroczono czas oczekiwania na {name}."
            )
        } else {
            localized_format!(
                crate::i18n::current(),
                "Could not connect to {name}.",
                "Nie udało się połączyć z {name}."
            )
        }
    })?;
    if !response.status().is_success() {
        let status = response.status().as_u16();
        if matches!(status, 400 | 413 | 422)
            && input_too_long(status, &response.text().await.unwrap_or_default())
        {
            return Err(Failure::TooLong);
        }
        return Err(match status {
            400 => localized_format!(
                crate::i18n::current(),
                "Check the {name} API key, model and context length.",
                "Sprawdź klucz API, model i długość kontekstu w {name}."
            ),
            401 => localized_format!(
                crate::i18n::current(),
                "{name} rejected the API key.",
                "Odrzucono klucz API {name}."
            ),
            403 | 404 => localized_format!(
                crate::i18n::current(),
                "Check the model name and {name} project permissions.",
                "Sprawdź nazwę modelu i uprawnienia projektu {name}."
            ),
            429 => localized_format!(
                crate::i18n::current(),
                "{name} request or spending limit reached.",
                "Osiągnięto limit żądań lub wydatków w {name}."
            ),
            code => localized_format!(
                crate::i18n::current(),
                "{name} error (HTTP {code}).",
                "Błąd {name} (HTTP {code})."
            ),
        }
        .into());
    }
    let result = if body["stream"] == true {
        stream_response(response, on_delta).await?
    } else {
        response.json().await.map_err(|_| {
            localized_format!(
                crate::i18n::current(),
                "Invalid response from {name}.",
                "Nieprawidłowa odpowiedź {name}."
            )
        })?
    };
    Ok(Reply {
        charge: crate::pricing::price(model, &result),
        text: response_text(service, &result, mode),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn whole_meeting_first_then_ordered_parts_on_size_errors_only() {
        use std::future::ready;
        let material = format!(
            "{}{}\nKorekta: wtorek",
            "Łukasz · test\n".repeat(2200),
            "🚀".repeat(900)
        );
        let mut calls = 0;
        let full = compose(&material, |mode, previous, part| {
            calls += 1;
            assert_eq!(mode, "final");
            assert!(previous.is_empty());
            assert_eq!(part, material);
            ready(Ok("gotowe".into()))
        })
        .await
        .unwrap();
        assert_eq!(full, "gotowe");
        assert_eq!(calls, 1);
        let mut accepted = String::new();
        let mut count = 0;
        let full = compose(&material, |mode, previous, part| {
            if part.len() > 3500 {
                return ready(Err(Failure::TooLong));
            }
            if count > 0 {
                assert_eq!(previous, format!("skrót {count}"));
            }
            count += 1;
            accepted.push_str(&part);
            if mode == "final" {
                assert!(part.ends_with("wtorek"));
                return ready(Ok("wtorek".into()));
            }
            ready(Ok(format!("skrót {count}")))
        })
        .await
        .unwrap();
        assert_eq!(accepted, material);
        assert_eq!(full, "wtorek");
        assert!(count > 1);
        let err = compose(&material, |_, _, _| {
            calls += 1;
            ready(Err(Failure::Other("Brak dostępu".into())))
        })
        .await
        .unwrap_err();
        assert_eq!(err, "Brak dostępu");
        assert_eq!(calls, 2);
    }

    #[test]
    fn identifies_size_errors_without_retrying_quota_or_bad_model() {
        assert!(input_too_long(413, ""));
        assert!(input_too_long(400, "context_length_exceeded"));
        assert!(input_too_long(400, "prompt is too long"));
        assert!(input_too_long(
            400,
            "The input token count exceeds the maximum number of tokens allowed"
        ));
        assert!(!input_too_long(429, "Too many input tokens"));
        assert!(!input_too_long(400, "invalid model"));
    }

    #[test]
    fn summary_title_is_separate_from_notes_and_question_instructions() {
        let mut summary = "\nTITLE: Wdrożenie iOS w piątek\r\n\r\n## Plan\n- Testy".to_string();
        assert_eq!(
            take_title(&mut summary).as_deref(),
            Some("Wdrożenie iOS w piątek")
        );
        assert_eq!(summary, "## Plan\n- Testy");
        for raw in ["## Plan\n- Test", "TITLE: Sam tytuł\n", "TITLE: \n- Test"] {
            let mut plain = raw.to_owned();
            assert!(take_title(&mut plain).is_none());
            assert_eq!(plain, raw);
        }
        for model in ["gpt-test", "gemini-test", "claude-test"] {
            let request = |mode, prompt| {
                request_body(model, mode, prompt, "", "Test", "Kiedy?", &Extra::default())
                    .unwrap()
                    .to_string()
            };
            let ask = request("ask", "Użyj tabeli");
            assert!(ask.contains("Użyj tabeli") && !ask.contains("TITLE:"));
            assert!(request("summary", "").contains("TITLE:"));
            let full = request("final", "Notatka szczegółowa");
            assert!(full.contains("TITLE:") && full.contains("Notatka szczegółowa"));
            assert!(!full.contains("Zaktualizuj poprzednie podsumowanie"));
            assert!(!request("digest", "").contains("TITLE:"));
        }
    }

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
        let req = request_body(
            "gpt-6-luna",
            "ask",
            "",
            "",
            "s",
            "Which?",
            &Extra::default(),
        )
        .unwrap();
        assert_eq!(req["reasoning"]["effort"], "none");
        assert!(
            request_body("gpt-6-luna", "summary", "", "", "s", "", &Extra::default())
                .unwrap()
                .get("reasoning")
                .is_none()
        );
    }

    #[test]
    fn meeting_sources_and_topic_memory_are_scoped_to_the_right_requests() {
        let extra = Extra {
            requirements: vec!["criteria.md:7 Testy integracyjne".into()],
            goal: "Uzgodnić plan wydania".into(),
            topics: vec![crate::store::Topic {
                title: "Termin wdrożenia".into(),
                status: crate::store::TopicStatus::Open,
                detail: "Brakuje daty".into(),
                quote: "Kiedy wdrażamy?".into(),
            }],
            ..Default::default()
        };
        for model in ["gpt-test", "gemini-test", "claude-test"] {
            for mode in ["hint", "ask", "summary", "final", "digest"] {
                let body = request_body(model, mode, "", "", "test", "Kto?", &extra)
                    .unwrap()
                    .to_string();
                assert_eq!(
                    body.contains("criteria.md:7"),
                    matches!(mode, "ask" | "hint")
                );
                assert_eq!(body.contains("Termin wdrożenia"), mode == "hint");
                assert_eq!(body.contains("Uzgodnić plan wydania"), mode == "hint");
                assert_eq!(body.contains("Brakuje daty"), mode == "hint");
                assert_eq!(body.contains("TOPICS:"), mode == "hint");
            }
        }
    }

    #[test]
    fn hints_ground_answers_in_the_conversation_and_distinguish_prior_suggestions() {
        let extra = Extra {
            recent_hints: vec!["Poprzednia propozycja".into()],
            ..Default::default()
        };
        for model in ["gpt-test", "gemini-test", "claude-test"] {
            let body = |mode| {
                request_body(
                    model,
                    mode,
                    "Krótko",
                    "Plan",
                    "Ewa · Kiedy?",
                    "Kto?",
                    &extra,
                )
                .unwrap()
                .to_string()
            };
            let hint = body("hint");
            assert!(hint.contains("Odpowiedz na ostatnie otwarte pytanie"));
            assert!(hint.contains("Krótko") && hint.contains("Poprzednia propozycja"));
            for mode in ["summary", "ask"] {
                assert!(!body(mode).contains("Poprzednia propozycja"));
            }
        }
    }

    #[test]
    fn streams_interactive_openai_requests_and_speeds_up_terra_hints() {
        let body = |model, mode| {
            request_body(model, mode, "", "", "Treść", "Kiedy?", &Extra::default()).unwrap()
        };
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
        assert_eq!(
            response_text("openai", &body, "ask").unwrap(),
            "Zażółć gęślą"
        );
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
        assert!(response_text("openai", &body, "ask").is_err());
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
                &Extra::default(),
            )
            .unwrap();
            assert_eq!(body["model"], "model-x");
            assert_eq!(body["store"], false);
            let instructions = body["instructions"].as_str().unwrap();
            assert!(instructions.contains("Dopytaj o CI"));
            assert!(!instructions.contains("Move to B."));
            let input: Value = serde_json::from_str(body["input"].as_str().unwrap()).unwrap();
            assert_eq!(input["previous"], "Plan A");
            assert!(!input.to_string().contains("Dopytaj o CI"));
            assert_eq!(input["transcript"], "Move to B.");
            assert_eq!(input["question"] == "Kiedy?", mode == "ask");
        }
        assert!(request_body("x", "ask", "", "", "", " ", &Extra::default()).is_err());
        assert!(request_body("x", "other", "", "", "", "", &Extra::default()).is_err());
        assert!(
            request_body(
                " Whisper ",
                "ask",
                "",
                "",
                "Test",
                "Kto?",
                &Extra::default()
            )
            .is_err()
        );
    }

    #[test]
    fn combines_message_text_and_skips_reasoning() {
        let reply = json!({"status":"completed","output":[
            {"type":"reasoning","summary":[]},
            {"type":"message","content":[{"type":"output_text","text":"Plan na dziś"}]},
            {"type":"message","content":[{"type":"output_text","text":"- Ship it!"}]}
        ]});
        assert_eq!(
            response_text("openai", &reply, "ask").unwrap(),
            "Plan na dziś\n- Ship it!"
        );
    }

    #[test]
    fn rejects_partial_or_missing_answers() {
        let reply = json!({"status":"incomplete","output":[
            {"type":"message","content":[{"type":"output_text","text":"Partial"}]}
        ]});
        assert!(response_text("openai", &reply, "ask").is_err());
        assert!(
            response_text("openai", &json!({"status":"completed","output":[]}), "ask").is_err()
        );
    }

    #[test]
    fn routes_models_and_formats_provider_requests() {
        assert_eq!(provider("gpt-example"), "openai");
        assert_eq!(provider(" gemini-example "), "gemini");
        assert_eq!(provider("claude-test"), "claude");
        let body = |model| {
            request_body(
                model,
                "ask",
                "",
                "",
                "Ana: Hola",
                "¿Qué dijo?",
                &Extra::default(),
            )
        };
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
    fn neon_low_thinking_is_specific_to_hints() {
        let body = |model, mode| {
            request_body(model, mode, "", "", "Treść", "Kiedy?", &Extra::default()).unwrap()
        };
        let hint = body("gemini-4-neon", "hint");
        assert_eq!(
            hint["generationConfig"]["thinkingConfig"]["thinkingLevel"],
            "LOW"
        );
        for mode in ["ask", "summary"] {
            assert!(
                body("gemini-4-neon", mode)
                    .get("generationConfig")
                    .is_none()
            );
        }
        assert!(
            body("gemini-4-hydrogen", "hint")
                .get("generationConfig")
                .is_none()
        );
    }

    #[test]
    fn sends_question_image_in_each_provider_format_without_last_qa() {
        let jpeg = STANDARD.encode([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x02, 0xff, 0xd9]);
        let extra = Extra {
            image: Some(jpeg.clone()),
            last_qa: Some("Old answer".into()),
            ..Default::default()
        };
        let body = |model| request_body(model, "ask", "", "", "", "Co widać?", &extra).unwrap();
        let openai = body("gpt-6.1-terra");
        let google = body("gemini-4-neon");
        let claude = body("claude-test");
        let content = &openai["input"][0]["content"];
        assert_eq!(content[1]["type"], "input_image");
        assert_eq!(
            content[1]["image_url"],
            format!("data:image/jpeg;base64,{jpeg}")
        );
        assert_eq!(openai["stream"], true);
        assert_eq!(
            google["contents"][0]["parts"][1]["inlineData"],
            json!({"mimeType":"image/jpeg","data":jpeg})
        );
        assert_eq!(
            claude["messages"][0]["content"][0]["source"],
            json!({"type":"base64","media_type":"image/jpeg","data":jpeg})
        );
        for payload in [&openai, &google, &claude] {
            let text = payload.to_string();
            assert!(text.contains("Co widać?"));
            assert!(!text.contains("Old answer"));
        }
    }

    #[test]
    fn prior_questions_only_enter_manual_asks() {
        let extra = Extra {
            thread: vec![json!({"question":"When?","answer":"Next Friday"})],
            ..Default::default()
        };
        for model in ["claude-test", "gemini-test", "gpt-test"] {
            for mode in ["ask", "hint", "summary"] {
                let payload =
                    request_body(model, mode, "", "", "Transcript", "Who?", &extra).unwrap();
                assert_eq!(payload.to_string().contains("Next Friday"), mode == "ask");
            }
        }
    }
    #[test]
    fn last_qa_only_in_hints_as_bounded_context() {
        let extra: Extra =
            serde_json::from_value(json!({"last_qa":"Ł".repeat(MAX_QA_CHARS+1),"image":"invalid"}))
                .unwrap();
        let body = |mode| {
            request_body(
                "gpt-test",
                mode,
                "Własna instrukcja",
                "",
                "Tekst",
                "Pytanie",
                &extra,
            )
        };
        let hint = body("hint").unwrap();
        let input: Value = serde_json::from_str(hint["input"].as_str().unwrap()).unwrap();
        assert_eq!(input["last_qa"], "Ł".repeat(MAX_QA_CHARS));
        let prompt = hint["instructions"].as_str().unwrap();
        assert!(prompt.contains("Własna instrukcja"));
        assert!(!prompt.contains("ŁŁ"));
        assert!(!hint.to_string().contains("invalid"));
        assert!(!body("summary").unwrap().to_string().contains("last_qa"));
        assert!(body("ask").is_err());
    }

    #[test]
    fn validates_jpeg_signature_and_exact_decoded_limit() {
        assert!(validate_jpeg(&STANDARD.encode(b"\x89PNG")).is_err());
        assert!(validate_jpeg(&STANDARD.encode(b"\xff\xd8\xff\xe0")).is_err());
        let mut bytes = vec![0; MAX_IMAGE_BYTES];
        bytes[..3].copy_from_slice(b"\xff\xd8\xff");
        bytes[MAX_IMAGE_BYTES - 2..].copy_from_slice(b"\xff\xd9");
        validate_jpeg(&STANDARD.encode(&bytes)).unwrap();
        bytes.extend_from_slice(b"\xff\xd9");
        assert!(validate_jpeg(&STANDARD.encode(&bytes)).is_err());
    }

    #[test]
    fn reads_complete_gemini_and_claude_text_only() {
        let mut gemini = json!({"candidates":[{"finishReason":"STOP","content":{"parts":[
            {"thought":true,"text":"Skip"},{"text":"Hola"}
        ]}}]});
        let mut claude = json!({"stop_reason":"end_turn","content":[
            {"type":"thinking","thinking":"Skip"},{"type":"text","text":"Hola"}
        ]});
        assert_eq!(response_text("gemini", &gemini, "ask").unwrap(), "Hola");
        assert_eq!(response_text("claude", &claude, "ask").unwrap(), "Hola");
        gemini["candidates"][0]["finishReason"] = json!("MAX_TOKENS");
        claude["stop_reason"] = json!("max_tokens");
        for (service, result) in [("gemini", gemini), ("claude", claude)] {
            assert!(response_text(service, &result, "digest").is_err());
            assert!(response_text(service, &result, "ask").is_err());
            let note = response_text(service, &result, "final").unwrap();
            assert!(note.starts_with("**Incomplete notes") && note.ends_with("Hola"));
        }
        let body = |mode| {
            request_body(
                "claude-sonnet-5-5",
                mode,
                "",
                "",
                "Test",
                "",
                &Extra::default(),
            )
            .unwrap()
        };
        assert_eq!(body("final")["max_tokens"], 16384);
        assert_eq!(body("digest")["max_tokens"], 16384);
        assert_eq!(body("hint")["max_tokens"], 4096);
    }
}
