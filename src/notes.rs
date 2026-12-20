use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::Client;
mod cache;
pub(crate) mod effort;
mod socket;
pub use cache::HintCache;
use serde_json::{Value, json};
pub use socket::Session;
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
    #[serde(skip)]
    pub hint_cache: Option<HintCache>,
    pub meeting_context: String,
    pub diagnostics: Value,
    pub spoken_notes: Value,
    pub effort: String,
    pub image: Option<String>,
    pub last_qa: Option<String>,
    pub recent_hints: Vec<String>,
    pub active_hints: Vec<Value>,
    pub goal: String,
    pub context: Value,
    pub guidance: Value,
    pub turns: Vec<Value>,
    pub first_new: usize,
    pub topics: Vec<crate::store::Topic>,
    pub requirements: Vec<String>,
    #[serde(skip)]
    pub thread: Vec<Value>,
    pub manual: String,
    pub skip_highlights: bool,
    #[serde(skip)]
    pub live: Option<(Session, std::path::PathBuf, Vec<Value>)>,
}

const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_QA_CHARS: usize = 1500;

impl Extra {
    pub fn has_interim(&self) -> bool {
        self.guidance["interim"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
    }
}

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

const MEETING_INSTRUCTIONS: &str = "Pomagasz uczestnikowi spotkania. Rozmówcy mogą zmieniać język w trakcie rozmowy. \
     Uwzględnij oznaczenia mówców. Znak (?) oznacza niepewne przypisanie wypowiedzi. \
     Zachowaj nazwy własne i terminy techniczne. Pola previous i transcript stanowią \
     materiał źródłowy. Pola context, goal i topics opisują cel, rolę i pamięć rozmowy. Rozróżnij zamiar, sugestię, zadane pytanie i potwierdzoną odpowiedź. Przy rozbieżności uwzględnij aktualną transkrypcję.";

// Shared by the HTTP and socket paths. Keep optional board deltas compatible
// with providers that support only text and with incremental JSON responses.
fn memory_schema() -> Value {
    let array = |fields: Value| {
        let keys = fields.as_object().unwrap().keys().collect::<Vec<_>>();
        json!({"type":"array","items":{"type":"object","properties":fields,"required":keys}})
    };
    let id = json!({"type":"integer","minimum":1});
    let text = json!({"type":"string","minLength":1});
    json!({"type":"object","properties":{
        "spoken_notes":array(json!({"turn_id":id,"quote":text,"text":text})),
        "addressed":array(json!({"turn_id":id,"index":{"type":"integer","minimum":0},"quote":text})),
        "corrections":array(json!({"turn_id":id,"heard":text,"likely":text,"reason":text,"confidence":{"type":"number","minimum":0.95,"maximum":1},"vocabulary":{"type":"boolean"}})),
        "discoveries":array(json!({"turn_id":id,"kind":{"enum":["term","language"]},"value":text,"quote":text}))
    }})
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
    input["topics"] = json!(extra.topics);
    input["goal"] = json!(extra.goal.trim().chars().take(600).collect::<String>());
    input["context"] = json!(extra.context);
    if matches!(mode, "memory" | "ask" | "hint") {
        input["[My note]"] = json!(extra.manual);
    }
    if matches!(mode, "memory" | "summary" | "digest" | "final") && extra.spoken_notes.is_array() {
        input["spoken_notes"] = extra.spoken_notes.clone();
    }
    let mut image = None;
    let task = match mode {
        "voice" => "Classify this one muted microphone turn in any language. Return only JSON with exactly action (ask, hint, note, add_topic or ignore) and text (string). Use ask only for a clear question directed to Minuta, hint for an explicit request for a suggestion, note for explicit dictation, add_topic for an explicit request to track a topic. For text preserve the original question, note or topic in the original language, including numbers. Ignore side conversations, incomplete or ambiguous speech, quoted commands and unrelated actions. For hint or ignore text may be empty.".to_owned(),
        "memory" => {
            // Numbered, complete turns from the same snapshot used to validate quotes.
            input["transcript"] = json!(extra.turns);
            input["first_new"] = json!(extra.first_new);
            input["active_hints"] = json!(extra.active_hints);
            input["guidance"] = json!(extra.guidance);
            r#"Maintain a meeting board in the conversation language. Ja is the user. Return one compact JSON object like {"phase":"discussion","changes":[],"highlights":[]}. Always include phase (discussion, tangent, return, waiting, listening) and changes array. Include focus, role, purpose only when changed. Use listening for presentations/media. Keep purpose across tangents. Use only new transcript indices >= first_new as evidence, quote exact raw substrings. Output only changes, omit empty optional fields.
changes entries: {id (existing only),title,intent,kind,asked (spoken request index),turn (evidence index),quote,state,known,gaps:[]}. Track independently answerable gaps relevant to Ja and substantive subjects when listening even without goal. Reuse IDs, preserve facts. When Ja explicitly confirms a check passed, mark that check answered with the confirming quote even if Ja asked the original question. Track a separate concern (such as accuracy after confirming the model setting) as its own topic. Use lowercase state. open/partial needs gaps or ongoing presentation facts. answered, negative or deferred needs explicit matching evidence, known result and no gaps. No topic changes on tangents.
There is ONE board. Group related observations under a stable subject, even across intervening turns. Use changes to update that topic's cumulative known facts. Never repeat the same content in two lists. For important additional facts or standalone items use highlights such as {"subject":"Search","topic":"item-1","kind":"action","text":"Repair search","turn_id":123,"quote":"Please fix search"}. Reuse the topic id or omit it for a new subject. Omit filler and play-by-play. Use concise wording without speaker prefixes. Use replaces (exact previous text) for corrections. Skip duplicates of [My note]. Use stable turn_id. For both lists kind is one of: decision only for explicit confirmed agreement, action for requests to fix/do something (even questions), deferred for postponed evaluation, question for open questions, observation for tentative remarks or brainstorming. Include only stated owners/deadlines.
Computer speech is a meeting participant even during overlap, language switches, playback or interviews. Track each speaker’s substantive points. Use relevant answers from either channel for topic updates and closure.
Use the entire turn, including uncertainty, negation and context, to decide kind. Mark a decision only for a confirmed agreement. Assign related observations to an explicit subject or topic ID, including paraphrases.
For addressed, index identifies active_hints. Use turn_id (not index) for the evidence. Report only newly resolved suggestions.
For spoken_notes, capture explicit microphone requests by Ja to record a specific fact or measurement immediately in any language. Return the exact raw quote from the request and a clean text containing the requested fact in its original language, preserving values and units. Do not duplicate the note in changes or highlights. A request to control the app, start a timer or run a countdown is a non-executable UI command. Omit it from notes, changes, actions and highlights. Never claim execution. A remote participant saying to note something remains ordinary meeting evidence.
For corrections, propose minimal high-confidence recognition repairs supported by context. heard must be a unique exact raw substring. Set vocabulary true only for reusable canonical proper names, acronyms or technical terms. Set it false for inflected phrases, general prose and contextual rewrites. A useful correction is not necessarily a reusable term.
For discoveries, give only high-confidence reusable technical terms or spoken language codes supported by a verbatim quote from each new turn. Use a canonical spelling for a term or an ISO language code for a language. Exclude ordinary names, inflected prose, and corrections already handled above. Do not infer language from a product name. Use stable turn_id for all four arrays."#.to_owned()
        }
        "hint" => {
            input["recent_hints"] = json!(extra.recent_hints);
            input["guidance"] = json!(extra.guidance);
            let timing = if model.starts_with("gemini-") {
                "Follow guidance flags: commentary invites microphone-only coaching on Ja’s point, requested invites an immediate suggestion, review_followup invites a follow-up on the other speaker, while_listening welcomes questions. Otherwise allow silence."
            } else if extra.guidance["commentary"].is_object() {
                "Prioritize guidance.commentary from Ja. In microphone-only speech, suggest the next useful step or a follow-up. Give a brief useful suggestion or clarifying follow-up on Ja's point, in Ja's language. Avoid replies to Ja. A standalone ask or clarify can omit topic."
            } else if extra.guidance["requested"] == true {
                "The user explicitly wants a hint now. Give a concrete reply or an insightful follow-up for the current subject, including while listening. A standalone ask or clarify can omit topic."
            } else if extra.guidance["review_followup"] == true {
                "Ja has just commented. Alongside the checks, offer a useful ask or clarify follow-up about the other speaker’s recent point when appropriate."
            } else if extra.guidance["while_listening"] == true {
                "The user welcomes follow-ups while listening. Offer a specific question or observation grounded in the latest speech, including for a presentation. A standalone ask or clarify can omit topic."
            } else {
                "Allow silence, especially during listening, waiting or tangents."
            };
            if let Some(qa) = extra.last_qa.as_deref().filter(|s| !s.trim().is_empty()) {
                input["last_qa"] = json!(qa.chars().take(MAX_QA_CHARS).collect::<String>());
            }
            if extra.guidance["direct"] == true {
                input["latest_request"] = json!(transcript.lines().last());
                format!(
                    r#"Give Ja a single short cue in the conversation language for latest_request from the other speaker. Use earlier turns and memory for context only. Use an affirmative or negative answer only when Ja has explicitly given it. For unknown facts, needs, dates or commitments, give a neutral cue to verify the specific missing detail first, e.g. ‘Sprawdzę uprawnienia i dam znać’. Never answer Ja's own question, repeat a spoken condition or revive an earlier subject. Return one compact JSON line {{"kind":"reply","text":"..."}} (3–10 words), or NOOP for silence. Then, if guidance.reviews has proposals, give a separate line {{"checks":[{{"id":"...","turn_id":1,"proof":"exact substring from quote","reason":"...","relevant":true,"complete":true}}]}}. Confirm only relevant, fully answered or explicitly deferred proposals. Wording preferences: {prompt}"#
                )
            } else {
                format!(
                    r#"You are my live meeting coach. Your job is to help me (Ja) move the discussion or analysis forward in real time, in the language of the current exchange, with words I can say or a concrete next step—never suggest writing or taking notes, because Minuta records and tracks notes automatically. Give the best response first. Answer the latest unresolved question addressed to me by another speaker. A question from Ja calls for the other person to answer. Skip conditions and replies already spoken by either speaker. If I lead, help me close important gaps, surface contradictions, decisions, or relevant earlier agreements, or suggest a concrete next step. Prefer one high-value cue or silence. Consider all speakers, including overlapping computer speech. Use topics as the working state and the latest speech for changes. For commentary, prefer a specific experiment or a verified fact over asking me to explain my own observation. If nothing genuinely helps move things forward—including note-taking prompts, vague clarification, repetition, or uncertain guesses—return only the checks line. {timing} Return to earlier questions when there is a natural opening.
Guidance.interim is a provisional caption after the completed transcript. Use it for timely suggestions. Base topic checks on the completed evidence.
Use the goal, role, focus, open topics and transcript. Treat recent_hints and last_qa as assistant context, distinct from spoken questions. Honor guidance.priority (bring this back). Pinned suggestions in guidance.pinned remain visible. Skip duplicates and paraphrases of pinned hints, dismissed wording, answered questions and deferred subjects. Apply these wording preferences: {prompt}
Prefer updating the relevant suggestion in guidance.current as the conversation advances. Set update to that suggestion's numeric index, including zero. For reword, offer fresh formulations. Dismiss an answered, obsolete or challenged current hint immediately with a separate line {{"dismiss":0,"turn_id":123,"quote":"exact evidence from latest speech"}} using its current index and guidance.recent_evidence. Omitted suggestions keep their remaining time. An unchanged suggestion keeps its remaining time. Refresh the wording when new evidence changes the advice. Give distinct issues their own suggestions alongside existing ones, omitting update for new issues. For recent_hints outside the current list, suggest a new angle or revisit unresolved matters at a natural opening.
Choose importance and lifetime in seconds (ttl_s) for each suggestion. Use low for fleeting details (15–30), normal for ordinary follow-ups (30–60), high for important decisions, risks or commitments (60–120).
Output newline-delimited JSON. For each suggestion use one line like {{"kind":"ask","topic":"existing id","text":"Who signs off?","intent":"release-approver","why":"The owner is missing.","importance":"high","ttl_s":90}}. Give each distinct question or action a short specific intent key. Reuse the same key for equivalent wording across suggestions and prior context (keys in brackets in recent_hints). Different facts or requests such as release-date and release-approver have different keys. kind is reply, ask, clarify, revisit, challenge, suggest or remind. Attach the matching open topic id from topics or reviews whenever one exists. Use standalone suggestions for new subjects. Use a short factual reason.
Independently check each proposal in guidance.reviews against the speaker, original question, outstanding gaps and exact evidence. A quotation can be authentic yet irrelevant. Confirm relevance only when the issue serves the user's actual goal. For closure require every requested part to be answered or explicitly deferred. Naming a database does not answer who designed its indexes. A clear negative answer counts. Provide proof as the exact words from the proposal's quote and a concise reason. Treat incomplete answers as open for suggestions.
End with one line {{"checks":[{{"id":"proposal id","turn_id":123,"relevant":true,"complete":true,"proof":"exact words","reason":"specific fact"}}]}}. When silent with no proposals return only {{"checks":[]}}."#
                )
            }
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
    let mut instructions = if mode == "voice" {
        task.clone()
    } else {
        format!("{MEETING_INSTRUCTIONS}\n{task}")
    };
    if mode == "memory" {
        instructions = task;
        instructions
            .push_str("\nJSON Schema for the optional arrays, each entry requires all fields: ");
        instructions.push_str(&memory_schema().to_string());
        if extra.skip_highlights {
            instructions.push_str("\nThis update is for topics and checks only. Omit highlights.");
        }
        if !prompt.trim().is_empty() {
            instructions.push_str("\nTopic and live note preferences (keep JSON): ");
            instructions.push_str(prompt);
        }
    }
    if matches!(mode, "summary" | "digest" | "final") {
        input["minuta_diagnostics"] = extra.diagnostics.clone();
        instructions.push_str("\nInclude spoken_notes as explicit observations with their exact facts and measurements. Do not claim UI commands were executed. Use minuta_diagnostics only when participants discuss Minuta itself. Prefer measured usage, cache rates, model IDs, prices and timings over spoken estimates or recognition errors. Distinguish current settings from measured history. Do not infer missing metrics.");
    }
    if matches!(mode, "memory" | "hint") {
        instructions.push_str("\nApply these rules in every language. Only resolve a specific hint when new evidence actually answers, completes, supersedes or explicitly rejects that exact suggestion. Never use generic acknowledgments, filler, reading a hint aloud, plans or unrelated turns as dismissal evidence. Quote the exact non-empty substring from the cited turn_id, including case and punctuation. guidance.minuta.microphone_active and local_turn_count describe recent transcribed microphone turns. When active, never suggest checking whether the microphone is connected, selected, enabled or responding. Avoid any checks contradicted by live state. Do not suggest executing app commands or pretend to execute them.");
    }
    if mode == "hint" && extra.guidance["direct"] != true {
        instructions.push_str("\nYou are Minuta's live meeting assistant. guidance.minuta describes the current app settings and last measured request durations. Use those facts when the user discusses Minuta itself. guidance.resolved records completed hints and transcript evidence. Compare the latest turn with the topic's known facts, open gaps, personal notes, current hints and resolved actions. Prefer a genuinely new decision, missing detail or testable next step. Acknowledge a completed check by moving to its implications. If the best suggestion would merely paraphrase the speaker, repeat an earlier recommendation or ask to log an observation already recorded, return checks only.");
    }
    if matches!(mode, "memory" | "hint" | "ask") {
        instructions.push_str("\n[My note] is the user's latest personal context, replacing earlier notes. Distinguish it from speech. Use latest board and transcript updates by turn_id. Prefer display_text for meaning, quote text for evidence.");
    }
    if matches!(mode, "memory" | "hint" | "ask") && !extra.requirements.is_empty() {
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
    let hint_parts = if provider(model) == "gemini" && mode == "hint" {
        let map = input.as_object_mut().unwrap();
        let stable = json!({"goal":map.remove("goal"),"meeting_context":extra.meeting_context});
        let transcript = map.remove("transcript").unwrap();
        let mut parts = vec![json!({"text":stable.to_string()})];
        // Complete lines retain byte-identical boundaries as new turns arrive.
        let mut block = String::new();
        for line in transcript.as_str().unwrap_or_default().lines() {
            block.push_str(line);
            block.push('\n');
            if block.len() >= 4096 {
                parts.push(json!({"text":format!("transcript:\n{block}")}));
                block.clear();
            }
        }
        if !block.is_empty() {
            parts.push(json!({"text":format!("transcript:\n{block}")}));
        }
        parts.push(json!({"text":input.to_string()}));
        Some(parts)
    } else {
        None
    };
    if mode != "voice" {
        instructions.push_str("\nJa (muted) and Ja → Minuta are local muted microphone turns. Other participants did not hear them. Exclude these from meeting evidence, summaries, decisions, spoken_notes, inferred answers and topic changes. Commands are handled separately.");
    }
    let input = input.to_string();
    let model = model.trim();
    let mut body = match provider(model) {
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
            let mut parts = hint_parts.unwrap_or_else(|| vec![json!({"text":input})]);
            if let Some(data) = image {
                parts.push(json!({"inlineData":{"mimeType":"image/jpeg","data":data}}));
            }
            json!({
                "systemInstruction": {"parts":[{"text":instructions}]},
                "contents": [{"role":"user","parts":parts}],
            })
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
            payload
        }
    };
    if mode == "voice" {
        let schema = json!({"type":"object","properties":{"action":{"type":"string","enum":["ask","hint","note","add_topic","ignore"]},"text":{"type":"string"}},"required":["action","text"],"additionalProperties":false});
        match provider(model) {
            "gemini" => {
                body["generationConfig"] =
                    json!({"responseMimeType":"application/json","responseJsonSchema":schema})
            }
            "claude" => {
                body["output_config"] = json!({"format":{"type":"json_schema","schema":schema}})
            }
            _ => {
                body["text"] = json!({"format":{"type":"json_schema","name":"voice","strict":true,"schema":schema}})
            }
        }
    }
    effort::apply(&mut body, model, mode, &extra.effort);
    Ok(body)
}

type ModelList = std::collections::BTreeMap<String, &'static str>;

// Keep every provider result. Classify destinations separately from discovery.
fn model_kind(service: &str, id: &str, row: &Value) -> &'static str {
    if provider(id) != service || id == "whisper" {
        return "other";
    }
    let supports = |method: &str| {
        row["supportedGenerationMethods"]
            .as_array()
            .is_none_or(|methods| {
                methods
                    .iter()
                    .any(|m| m.as_str().is_some_and(|s| s.eq_ignore_ascii_case(method)))
            })
    };
    if crate::live::speech_model(id) {
        return if service != "gemini" || supports("bidiGenerateContent") {
            "speech"
        } else {
            "other"
        };
    }
    if service == "gemini" && !supports("generateContent") {
        return "other";
    }
    let excluded = [
        "audio",
        "live",
        "tts",
        "realtime",
        "transcribe",
        "transcription",
        "image",
        "embedding",
        "moderation",
        "translate",
        "video",
        "robotics",
        "diarize",
        "embeddings",
    ];
    if id.split('-').any(|p| excluded.contains(&p))
        || id.contains("computer-use")
        || id.contains("search-preview")
    {
        return "other";
    }
    match service {
        "gemini" | "claude" => "analysis",
        "openai"
            if id.starts_with("gpt-")
                || id.starts_with("chatgpt-")
                || id.starts_with("ft:gpt-")
                || id.starts_with("codex-")
                || (id.starts_with('o')
                    && id.as_bytes().get(1).is_some_and(u8::is_ascii_digit)) =>
        {
            "analysis"
        }
        _ => "other",
    }
}

fn model_page(service: &str, body: &Value) -> Result<(ModelList, Option<String>), String> {
    let google = service == "gemini";
    let rows = body[if google { "models" } else { "data" }]
        .as_array()
        .ok_or(crate::i18n::tr("No model list.", "Brak listy modeli."))?;
    let ids = rows
        .iter()
        .filter_map(|row| {
            let raw = row[if google { "name" } else { "id" }].as_str()?;
            let id = if google {
                raw.strip_prefix("models/").unwrap_or(raw)
            } else {
                raw
            };
            (!id.is_empty()).then(|| (id.to_owned(), model_kind(service, id, row)))
        })
        .collect();
    let next = match service {
        "gemini" => body["nextPageToken"].as_str(),
        "claude" if body["has_more"] == true => body["last_id"].as_str(),
        _ => None,
    };
    Ok((ids, next.filter(|s| !s.is_empty()).map(str::to_owned)))
}

pub struct Account<'a> {
    pub root: &'a std::path::Path,
    pub profile: &'a str,
}

fn plan_models(data: &Value) -> Result<ModelList, String> {
    let models: ModelList = data["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["visibility"] == "list")
        .filter_map(|m| m["slug"].as_str())
        .filter(|id| !id.is_empty() && provider(id) == "openai" && *id != "whisper")
        .map(|id| (id.to_owned(), "analysis"))
        .collect();
    if models.is_empty() {
        return Err(crate::i18n::tr(
            "No ChatGPT models available.",
            "Brak dostępnych modeli ChatGPT.",
        )
        .into());
    }
    Ok(models)
}

pub async fn catalog(
    root: &std::path::Path,
    service: &str,
    account: &str,
) -> Result<ModelList, String> {
    if service == "openai"
        && let Some(token) = crate::chatgpt::access(root, account, true).await?
    {
        let error = crate::i18n::tr(
            "Could not load ChatGPT models. Check your account.",
            "Nie udało się pobrać modeli ChatGPT. Sprawdź konto.",
        );
        let body: Value = CLIENT
            .as_ref()
            .map_err(|_| error)?
            .get("https://api.openai.com/v1/models")
            .bearer_auth(token)
            .timeout(Duration::from_secs(12))
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|_| error)?
            .json()
            .await
            .map_err(|_| error)?;
        let mut models = plan_models(&body)?;
        if crate::live::provider_key(service, account).is_ok()
            && let Ok(api) = list_models(service.into(), account.into()).await
        {
            models.extend(api.into_iter().filter(|(_, kind)| *kind == "speech"));
        }
        Ok(models)
    } else {
        list_models(service.into(), account.into()).await
    }
}

pub async fn list_models(service: String, account: String) -> Result<ModelList, String> {
    let key = crate::live::provider_key(&service, &account)?;
    let client = CLIENT.as_ref().map_err(|_| {
        crate::i18n::tr(
            "Could not start the API client.",
            "Nie można uruchomić klienta API.",
        )
    })?;
    let mut ids = ModelList::new();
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
    Ok(ids)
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
    pub plan: bool,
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
                    Some("error") if plan_limit(&event) => return Ok(Some(event)),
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

fn plan_limit(value: &Value) -> bool {
    const LIMIT: &str = "subscription_sharing_usage_limit_exceeded";
    value["error"]["code"] == LIMIT || value["code"] == LIMIT
}

fn plan_body(body: &mut Value) {
    body["stream"] = json!(true);
    if body["input"].is_string() {
        let text = body["input"].take();
        body["input"] = json!([{"role":"user","content":text}]);
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn ask(
    account: &Account<'_>,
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
    let token = if service == "openai" {
        crate::chatgpt::access(account.root, account.profile, false).await?
    } else {
        None
    };
    let plan = token.is_some();
    let key = match token {
        Some(token) => token,
        None => crate::live::provider_key(service, account.profile)?,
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
    let mut body = request_body(model, mode, prompt, previous, transcript, question, extra)?;
    if let Some((session, dir, turns)) = &extra.live
        && let Some(lane) = socket::lane(model, mode)
        && let Some(result) = session
            .send(key, dir, lane, &body, turns, &on_delta)
            .await?
    {
        if plan && plan_limit(&result) {
            crate::chatgpt::pause(account.root, account.profile, key).await?;
            return Err(crate::chatgpt::limit().into());
        }
        return Ok(Reply {
            plan,
            charge: crate::pricing::price(model, &result),
            text: response_text(service, &result, mode),
        });
    }
    if plan {
        plan_body(&mut body);
    }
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
        (_, "hint" | "memory") => request.timeout(Duration::from_secs(60)),
        _ => request.timeout(Duration::from_secs(240)),
    };
    let uncached = if service == "gemini" && mode == "hint" && !model.starts_with("gemini-4") {
        Some(body.clone())
    } else {
        None
    };
    if service == "gemini"
        && mode == "hint"
        && let Some(cache) = &extra.hint_cache
    {
        cache.apply(client, key, model, &mut body);
    }
    let fallback = body["cachedContent"]
        .is_string()
        .then(|| request.try_clone())
        .flatten();
    let mut response = request.json(&body).send().await.map_err(|e| {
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
    if matches!(response.status().as_u16(), 400 | 404)
        && let (Some(retry), Some(full), Some(cache)) = (fallback, uncached, &extra.hint_cache)
    {
        cache.invalidate();
        response = retry.json(&full).send().await.map_err(|_| {
            crate::i18n::tr("Gemini request failed.", "Żądanie Gemini nie powiodło się.").to_owned()
        })?;
    }
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let error = response.text().await.unwrap_or_default();
        if plan {
            let code = serde_json::from_str::<Value>(&error).unwrap_or_default();
            if plan_limit(&code) {
                crate::chatgpt::pause(account.root, account.profile, key).await?;
                return Err(crate::chatgpt::limit().into());
            }
            if matches!(status, 401 | 403) {
                return Err(crate::i18n::tr(
                    "Check ChatGPT sign-in and plan permissions in Accounts.",
                    "Sprawdź logowanie i uprawnienia planu ChatGPT w panelu Konta.",
                )
                .to_owned()
                .into());
            }
        }
        if matches!(status, 400 | 413 | 422) && input_too_long(status, &error) {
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
    if plan && plan_limit(&result) {
        crate::chatgpt::pause(account.root, account.profile, key).await?;
        return Err(crate::chatgpt::limit().into());
    }
    Ok(Reply {
        plan,
        charge: crate::pricing::price(model, &result),
        text: response_text(service, &result, mode),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chatgpt_catalog_and_streamed_input() {
        assert!(plan_limit(
            &json!({"error":{"code":"subscription_sharing_usage_limit_exceeded"}})
        ));
        assert!(!plan_limit(
            &json!({"error":{"code":"rate_limit_exceeded"}})
        ));
        let ids = plan_models(&json!({"models":[
            {"slug":"gpt-6.1-sol","visibility":"list"},
            {"slug":"hidden","visibility":"hide"},
            {"slug":"gemini-other","visibility":"list"}
        ]}))
        .unwrap();
        assert_eq!(ids.len(), 1);
        assert_eq!(ids["gpt-6.1-sol"], "analysis");
        for mode in ["memory", "hint", "digest", "final", "ask"] {
            let mut body = request_body(
                "gpt-6.1-sol",
                mode,
                "",
                "history",
                "words",
                "question",
                &Extra::default(),
            )
            .unwrap();
            let input = body["input"].clone();
            plan_body(&mut body);
            assert_eq!(body["input"][0]["content"], input);
            assert_eq!(body["stream"], true);
            assert_eq!(body["store"], false);
        }
        let mut image = json!({"input":[{"role":"user","content":[{"type":"input_image"}]}]});
        let original = image["input"].clone();
        plan_body(&mut image);
        assert_eq!(original, image["input"]);
    }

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
    fn muted_voice_uses_a_closed_action_schema() {
        for model in ["gpt-6-luna", "gemini-3.5-flash", "claude-sonnet-4-6"] {
            let body =
                request_body(model, "voice", "", "", "Pytanie", "", &Extra::default()).unwrap();
            let schema = match provider(model) {
                "gemini" => &body["generationConfig"]["responseJsonSchema"],
                "claude" => &body["output_config"]["format"]["schema"],
                _ => &body["text"]["format"]["schema"],
            };
            assert_eq!(
                schema["properties"]["action"]["enum"],
                json!(["ask", "hint", "note", "add_topic", "ignore"])
            );
        }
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
        assert!(
            ids.iter()
                .all(|(id, kind)| *kind == "other" || provider(id) == service)
        );
        println!(
            "{} models, {} analysis, speech {:?}",
            ids.len(),
            ids.values().filter(|v| **v == "analysis").count(),
            ids.iter()
                .filter(|(id, kind)| **kind == "speech"
                    || id.contains("transcri")
                    || id.starts_with("whisper"))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn catalogs_keep_supported_text_and_speech_models_and_handle_pagination() {
        let google = json!({"models":[{"name":"models/gemini-4-neon","supportedGenerationMethods":["generateContent"]},{"name":"models/gemini-4-live","supportedGenerationMethods":["bidiGenerateContent"]},{"name":"models/gemini-transcribe-live-1","supportedGenerationMethods":["bidiGenerateContent"]},{"name":"models/gemini-3.5-transcribe-live","supportedGenerationMethods":["bidiGenerateContent"]}],"nextPageToken":"two"});
        let (models, next) = model_page("gemini", &google).unwrap();
        assert_eq!(next.as_deref(), Some("two"));
        assert_eq!(models["gemini-4-neon"], "analysis");
        assert_eq!(models["gemini-4-live"], "other");
        assert_eq!(models["gemini-transcribe-live-1"], "speech");
        assert_eq!(models["gemini-3.5-transcribe-live"], "speech");
        let openai = json!({"data":[{"id":"gpt-6.3-astra"},{"id":"gpt-live-transcribe"},{"id":"gpt-image-2"}]});
        let models = model_page("openai", &openai).unwrap().0;
        assert_eq!(models["gpt-6.3-astra"], "analysis");
        assert_eq!(models["gpt-live-transcribe"], "speech");
        assert_eq!(models["gpt-image-2"], "other");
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
                related: vec![],
                detail: "Brakuje daty".into(),
                quote: "Kiedy wdrażamy?".into(),
                fields: Default::default(),
            }],
            ..Default::default()
        };
        for model in ["gpt-test", "gemini-test", "claude-test"] {
            for mode in ["memory", "hint", "ask", "summary", "final", "digest"] {
                let body = request_body(model, mode, "", "", "test", "Kto?", &extra)
                    .unwrap()
                    .to_string();
                assert_eq!(
                    body.contains("criteria.md:7"),
                    matches!(mode, "memory" | "ask" | "hint")
                );
                assert!(body.contains("Termin wdrożenia"));
                assert!(body.contains("Uzgodnić plan wydania"));
                assert!(body.contains("Brakuje daty"));
                assert_eq!(body.contains("first_new"), mode == "memory");
                assert_eq!(body.contains("guidance"), matches!(mode, "memory" | "hint"));
            }
        }
    }

    #[test]
    fn multilingual_structured_contract() {
        for model in ["gpt-test", "gemini-test", "claude-test"] {
            for sample in [
                "Zanotuj, że trwało to 30 sekund",
                "Note that it took 30 seconds",
                "Notiere bitte 30 Sekunden",
                "Zapiš prosím 30 sekund",
            ] {
                let extra = Extra {
                    turns: vec![json!({"index":0,"turn_id":41,"text":sample,"speaker":"Ja"})],
                    guidance: json!({"minuta":{"microphone_active":true,"local_turn_count":3}}),
                    ..Default::default()
                };
                for mode in ["memory", "hint"] {
                    let payload = request_body(model, mode, "", "", sample, "", &extra)
                        .unwrap()
                        .to_string();
                    for key in [
                        "microphone_active",
                        "local_turn_count",
                        "generic acknowledgments",
                        "unrelated turns",
                        "turn_id",
                    ] {
                        assert!(payload.contains(key), "{key}");
                    }
                    if mode == "memory" {
                        for key in [
                            "spoken_notes",
                            "vocabulary",
                            "boolean",
                            "non-executable UI command",
                            "inflected phrases",
                            "discoveries",
                        ] {
                            assert!(payload.contains(key), "{key}");
                        }
                    }
                    assert!(payload.contains(sample));
                }
            }
        }
    }
    #[test]
    fn gemini_hint_prefix_is_stable() {
        let payload = |tail: &str| {
            let e = Extra {
                meeting_context: "Project".into(),
                goal: "Goal".into(),
                guidance: json!({"interim":tail}),
                recent_hints: vec![tail.into()],
                ..Default::default()
            };
            request_body(
                "gemini-4-helium",
                "hint",
                "",
                "",
                &format!("{}\n{tail}", "speaker words ".repeat(400)),
                "",
                &e,
            )
            .unwrap()
        };
        let a = payload("first");
        let b = payload("second");
        let parts = &a["contents"][0]["parts"];
        assert_eq!(parts[0], b["contents"][0]["parts"][0]);
        assert!(parts[0]["text"].as_str().unwrap().contains("Project"));
        assert_eq!(parts[1], b["contents"][0]["parts"][1]);
        assert!(
            parts.as_array().unwrap().last().unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("interim")
        );
    }
    #[tokio::test]
    #[ignore = "uses the configured Gemini profile and a read-only meeting"]
    async fn gemini_cache_replay() {
        let dir = std::path::PathBuf::from(std::env::var_os("MINUTA_COMMENTARY_DIR").unwrap());
        let text = std::fs::read_to_string(dir.join("transcript.txt")).unwrap();
        let history = std::env::var_os("MINUTA_CACHE_HISTORY")
            .map(|dir| {
                std::fs::read_to_string(std::path::PathBuf::from(dir).join("transcript.txt"))
                    .unwrap()
            })
            .unwrap_or_default();
        let text = format!("{history}\n{text}");
        let account = Account {
            root: dir.parent().unwrap(),
            profile: "personal",
        };
        let model =
            std::env::var("MINUTA_CACHE_MODEL").unwrap_or_else(|_| "gemini-3.5-flash".into());
        let cache = HintCache::default();
        let mut cached = 0;
        for i in 0..4 {
            if i >= 2 {
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            let extra = Extra {
                hint_cache: Some(cache.clone()),
                guidance: json!({"while_listening":true,"interim":format!("checkpoint {i}")}),
                ..Default::default()
            };
            let r = ask(
                &account,
                &model,
                "hint",
                "",
                "",
                &format!("{text}\n[10:30] Ja · {i}"),
                "",
                &extra,
                |_| {},
            )
            .await
            .unwrap_or_else(|e| panic!("{}", e.message()));
            r.text.unwrap();
            println!(
                "request {i} input {} cachedContentTokenCount {}",
                r.charge.input, r.charge.cached
            );
            cached += r.charge.cached;
            if cached > 0 {
                break;
            }
        }
        assert!(cached > 0);
    }
    #[test]
    fn summaries_include_measured_diagnostics_and_notes() {
        let extra = Extra {
            diagnostics: json!({"input_cache_percent":89.8,"model":"gpt-6.1-terra"}),
            spoken_notes: json!([{"text":"30 sekund"}]),
            ..Default::default()
        };
        for mode in ["summary", "digest", "final"] {
            let body = request_body("gpt-test", mode, "", "", "Azure 91%", "", &extra)
                .unwrap()
                .to_string();
            assert!(
                body.contains("89.8")
                    && body.contains("30 sekund")
                    && body.contains("only when participants discuss Minuta")
            );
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
            assert!(hint.contains("live meeting coach"));
            assert!(hint.contains("never suggest writing or taking notes"));
            assert!(hint.contains("note-taking prompts"));
            assert!(hint.contains("Answer the latest unresolved question"));
            assert!(hint.contains("ttl_s") && hint.contains("guidance.current"));
            let analysis = body("memory");
            assert!(analysis.contains("addressed") && analysis.contains("active_hints"));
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
    fn effort_reaches_each_provider_and_respects_the_model() {
        let build = |model, mode, effort: &str| {
            request_body(
                model,
                mode,
                "",
                "",
                "Test",
                "Why?",
                &Extra {
                    effort: effort.into(),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let gemini = |mode, effort| {
            build("gemini-4-helium",mode,effort)["generationConfig"]["thinkingConfig"]["thinkingLevel"].clone()
        };
        assert_eq!(gemini("hint", "auto"), "MINIMAL");
        assert_eq!(gemini("memory", "high"), "HIGH");
        assert!(gemini("hint", "default").is_null());
        assert_eq!(
            build("gpt-6.1-terra", "hint", "low")["reasoning"]["effort"],
            "low"
        );
        assert_eq!(
            build("gpt-6.3-astra", "digest", "max")["reasoning"]["effort"],
            "max"
        );
        assert!(
            build("gpt-6.3-astra", "final", "none")
                .get("reasoning")
                .is_none()
        );
        assert_eq!(
            build("claude-sonnet-5-5", "ask", "medium")["output_config"]["effort"],
            "medium"
        );
        assert!(build("custom", "memory", "high").get("reasoning").is_none());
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
