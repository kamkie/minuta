use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::Client;
mod board;
mod cache;
pub(crate) mod effort;
mod events;
mod socket;
mod stream;
pub use cache::GeminiCache;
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

const QUESTION_BLOCK: usize = 4096;

// Later speech can disambiguate a fragment in the previous few turns.
pub(crate) fn correction_start(first_new: usize) -> usize {
    first_new.saturating_sub(3)
}

pub(crate) fn question_window(model: &str, bytes: usize) -> usize {
    // Shift the start in blocks within the documented 48,000-byte limit.
    // OpenAI manages its own socket history.
    if bytes <= 48_000 || provider(model) == "openai" {
        48_000
    } else {
        let excess = bytes - 48_000;
        bytes - excess.div_ceil(QUESTION_BLOCK) * QUESTION_BLOCK
    }
}

fn question_blocks(transcript: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let mut start = 0;
    let mut end = 0;
    for line in transcript.split_inclusive('\n') {
        end += line.len();
        if end - start >= QUESTION_BLOCK && line.ends_with('\n') {
            blocks.push(&transcript[start..end]);
            start = end;
        }
    }
    if start < transcript.len() {
        blocks.push(&transcript[start..]);
    }
    blocks
}

/// The covered speech stays local. A prefix is reusable only when every
/// included turn still matches, including attribution and mute changes.
pub struct Draft {
    pub speech: String,
    pub text: String,
}

pub fn speech(text: &str, turns: &[crate::store::TranscriptTurn]) -> String {
    crate::live::meeting_speech(&crate::store::dialogue(text, turns))
        .trim_end()
        .replace("\r\n", "\n")
}

/// Time the public lines after matching the draft. The archive can recover
/// spans at Stop without changing which lines the draft already covered.
pub fn timed_speech(text: &str, turns: &[crate::store::TranscriptTurn], skip: usize) -> String {
    timed_lines(text, turns, skip, |_| true)
}

/// Time the public lines the note hasn't taken into account. Captions count by
/// ID, because corrections and speaker names can still change their wording.
pub fn unnoted_speech(
    text: &str,
    turns: &[crate::store::TranscriptTurn],
    noted: &std::collections::BTreeSet<u64>,
) -> String {
    timed_lines(text, turns, 0, |id| !noted.contains(&id))
}

/// The layers of a saved note, without the markers and an earlier warning.
fn layers(text: &str) -> [String; 3] {
    use crate::{
        i18n::Language,
        store::{DETAIL_MARKER, NOTE_MARKER},
    };
    let (overview, details) = text.split_once(DETAIL_MARKER).unwrap_or((text, ""));
    let overview = overview.trim();
    let (short, body) = if overview.contains(NOTE_MARKER) || overview.starts_with("## TL;DR") {
        crate::store::note_layers(overview)
    } else {
        ("", overview)
    };
    let old = ["Astra Agent", "Astra Live"].map(|name| {
        [Language::English, Language::Polish]
            .map(|language| format!("> {}", interruption(language, name)))
    });
    let short = short
        .strip_prefix("## TL;DR")
        .unwrap_or(short)
        .lines()
        .filter(|line| !old.iter().flatten().any(|old| line.starts_with(old)))
        .collect::<Vec<_>>()
        .join("\n");
    [short.trim(), body, details.trim()].map(str::to_owned)
}

fn interruption(language: crate::i18n::Language, assistant: &str) -> String {
    localized_format!(
        language,
        "**{assistant} interrupted.**",
        "**Przerwano {assistant}.**"
    )
}

/// Keep the accepted note when its final update failed. Layers it lacks come
/// from the note of earlier recordings. The warning stays at the top, and only
/// captions missing from the note follow the details.
pub fn interrupted(
    note: &str,
    previous: &str,
    assistant: &str,
    error: &str,
    remaining: &str,
) -> String {
    use crate::{
        i18n::tr,
        store::{DETAIL_MARKER, NOTE_MARKER},
    };
    let mut note = note.to_owned();
    let title = take_title(&mut note);
    let mut kept = layers(&note);
    for (layer, old) in kept.iter_mut().zip(layers(previous)) {
        if layer.is_empty() {
            *layer = old;
        }
    }
    let [mut short, body, mut details] = kept;
    if short.is_empty() {
        short = tr(
            "No summary was written before the interruption.",
            "Przed przerwaniem nie powstało podsumowanie.",
        )
        .into();
    }
    let section = |text: String, heading: &str, missing: &str| {
        if text.is_empty() {
            format!("### {heading}\n\n{missing}")
        } else if text.lines().any(|line| line.starts_with("### ")) {
            text
        } else {
            format!("### {heading}\n\n{text}")
        }
    };
    let body = section(
        body,
        tr("Overview", "Omówienie"),
        tr(
            "No overview was written before the interruption.",
            "Przed przerwaniem nie powstało omówienie.",
        ),
    );
    let remaining = remaining.trim();
    if !details.is_empty() || remaining.is_empty() {
        details = section(
            details,
            tr("Details", "Szczegóły"),
            tr(
                "No details were written before the interruption.",
                "Przed przerwaniem nie powstały szczegóły.",
            ),
        );
    }
    if !remaining.is_empty() {
        let heading = tr("Remaining transcript", "Pozostały zapis");
        details = format!("{details}\n\n### {heading}\n\n{remaining}");
    }
    let warning = format!(
        "{} {} {}",
        interruption(crate::i18n::current(), assistant),
        tr(
            "This note may miss the latest part of the meeting.",
            "W notatce może brakować ostatniej części spotkania.",
        ),
        error.split_whitespace().collect::<Vec<_>>().join(" ")
    );
    let text = format!(
        "## TL;DR\n\n{short}\n\n> {}\n\n{NOTE_MARKER}\n\n{body}\n\n{DETAIL_MARKER}\n\n{}",
        warning.trim_end(),
        details.trim()
    );
    match title {
        Some(title) => format!("TITLE: {title}\n{text}"),
        None => text,
    }
}

fn timed_lines(
    text: &str,
    turns: &[crate::store::TranscriptTurn],
    mut skip: usize,
    wanted: impl Fn(u64) -> bool,
) -> String {
    let mut lines = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let row = turns.get(i);
        if crate::live::muted_line(line) || row.is_some_and(|r| r.hidden() || !wanted(r.turn_id)) {
            continue;
        }
        let dialogue = row.map(|r| r.parts(line)).unwrap_or_default();
        let count = dialogue.len().max(1);
        if skip >= count {
            skip -= count;
            continue;
        }
        let Some(row) = row else {
            lines.push(line.to_owned());
            continue;
        };
        if !dialogue.is_empty() {
            for (j, part) in dialogue.iter().enumerate().skip(skip) {
                let stamp = row
                    .span
                    .and_then(|span| {
                        let start = part.start;
                        let end = dialogue.get(j + 1).map_or(span.end, |next| next.start);
                        (span.start <= start && start < end && end <= span.end)
                            .then(|| crate::store::TurnSpan { start, end, ..span }.range())
                    })
                    .unwrap_or_else(|| {
                        format!("{:02}:{:02}", part.start / 60000, part.start / 1000 % 60)
                    });
                lines.push(format!("[{stamp}] {} · {}", part.speaker, part.text.trim()));
            }
            skip = 0;
            continue;
        }
        let label = line
            .split_once("] ")
            .and_then(|(_, s)| crate::store::TranscriptTurn::split_body(s));
        if let Some((speaker, words)) = label
            && words == row.visible()
        {
            let parts = row.timed_parts(turns);
            if !parts.is_empty() {
                lines.extend(parts.into_iter().map(|(words, span)| {
                    format!("[{}] {speaker} · {}", span.range(), words.trim())
                }));
                continue;
            }
        }
        lines.push(line.to_owned());
    }
    lines.join("\n")
}

impl Draft {
    pub fn tail<'a>(&self, speech: &'a str) -> Option<&'a str> {
        let rest = speech.strip_prefix(&self.speech)?;
        if rest.is_empty() {
            Some(rest)
        } else {
            rest.strip_prefix('\n')
        }
    }

    pub fn resume<'a>(draft: Option<&'a Self>, speech: &'a str) -> (&'a str, &'a str) {
        if let Some(draft) = draft
            && let Some(tail) = draft.tail(speech)
        {
            (&draft.text, tail)
        } else {
            ("", speech)
        }
    }
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub struct Extra {
    #[serde(skip)]
    pub draft: Option<Draft>,
    #[serde(skip)]
    pub listener: Option<crate::quality::Listener>,
    /// Revisions, current IDs and outside edits for the tool protocol.
    #[serde(skip)]
    pub delta: Option<Value>,
    #[serde(skip)]
    pub note_style: String,
    #[serde(skip)]
    pub explicit_live_request: bool,
    #[serde(skip)]
    pub live_digest: bool,
    #[serde(skip)]
    pub gemini_cache: Option<GeminiCache>,
    pub meeting_context: String,
    pub diagnostics: Value,
    pub spoken_notes: Value,
    pub effort: String,
    pub image: Option<String>,
    pub last_qa: Option<String>,
    pub hint_preferences: Option<String>,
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
    #[serde(skip)]
    pub direction: String,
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

pub(crate) fn validate_jpeg(data: &str) -> Result<(), String> {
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

const TOPIC_MARKER: &str = "\n<!--minuta-topic:";
pub fn visible_answer(stream: &str) -> &str {
    if let Some((text, _)) = stream.split_once(TOPIC_MARKER) {
        return text.trim_end();
    }
    if let Some((body, last)) = stream.rsplit_once('\n')
        && TOPIC_MARKER[1..].starts_with(last)
    {
        return body;
    }
    stream
}

pub fn take_topic(
    answer: &mut String,
    topics: &[crate::store::Topic],
    pair: &mut Option<[String; 2]>,
) -> Option<String> {
    let (body, tag) = answer.split_once(TOPIC_MARKER)?;
    let id = tag.split_once("-->").map(|(id, _)| id.trim().to_owned());
    let length = body.trim_end().len();
    answer.truncate(length);
    let id = id.filter(|id| length > 0 && !id.is_empty() && !id.contains('\n'))?;
    let exists = |key: &str| {
        topics
            .iter()
            .any(|t| t.fields.get("id").is_some_and(|v| *v == key))
    };
    if let Some((a, b)) = id.split_once('|') {
        if a == b || !exists(a) || !exists(b) {
            return None;
        }
        *pair = Some([a.into(), b.into()]);
        return Some(b.into());
    }
    exists(&id).then_some(id)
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

pub(crate) const HINT_SKIPS: [&str; 5] = [
    "off",
    "quiet",
    "already_showing",
    "insufficient_context",
    "mid_answer",
];

// Shared by the HTTP and socket paths. Keep optional board deltas compatible
// with providers that support only text and with incremental JSON responses.
pub(crate) static MEMORY_SCHEMA: std::sync::LazyLock<Value> =
    std::sync::LazyLock::new(memory_schema);

fn memory_schema() -> Value {
    let array = |fields: Value| {
        let keys = fields.as_object().unwrap().keys().collect::<Vec<_>>();
        json!({"type":"array","items":{"type":"object","properties":fields,"required":keys}})
    };
    let id = json!({"type":"integer","minimum":1});
    let text = json!({"type":"string","minLength":1});
    let cue = json!({"enum":["ask","reply","clarify","revisit","suggest","challenge","remind"]});
    let change = json!({            "kind":{"enum":["question","observation","action","decision","deferred","issue","proposal"]},
            "support":array(json!({"turn_id":id,"quote":text})),
            "question_turn_ids":{"type":"array","items":id},"question_text":text,"intent":text,
            "speaker_independent":{"type":"boolean"},
            "follow_up":text,
            "state":{"enum":["open","partial","tentative","unknown","answered","negative","deferred"]},
            "turn_id":id,"quote":text,"text":text,"summary":{"type":"string"},"id":text,"title":text,"revised_title":text,
            "known":text,"gaps":{"type":"array","items":text},"asked":{"type":"integer","minimum":0},
            "owner":text,"deadline":text,"replaces":text,"replaces_id":text,
            "opportunity":{"type":"object","properties":{"experiment":{"type":"string"},"kind":cue,"text":text,"intent":text,"why":text},"required":["kind","text","intent"]}
    });
    json!({"type":"object","properties":{
        "phase":{"enum":["discussion","tangent","return","waiting","listening"]},
        "hints":{"type":"array","items":{"type":"object","properties":{
            "operation":{"enum":["merge_topics"]},"targets":{"type":"array","items":text},
            "kind":cue,"requested":{"type":"boolean"},"request_turn_id":id,
            "text":text,"experiment":{"type":"string"},"intent":text,"subject":text,"topic":text,"why":text,"ttl_s":{"type":"integer"},"development":{"type":"string"},"update":{"type":"integer","minimum":0},"qa":{"type":"integer","minimum":0}
        },"required":["kind","text","intent"]}},
        "focus":text,"role":{"type":"string","maxLength":160},"purpose":{"type":"string","maxLength":400},
        "hint_skip":{"enum":HINT_SKIPS},
        "suggested_goal":text,
        "merge_topics":array(json!({"from":text,"to":text})),
        "action_results":array(json!({"id":text,"turn_id":id,"quote":text,"outcome":{"enum":["completed","tested_passed","tested_failed","tested_unknown","deferred"]}})),
        "changes":{"type":"array","items":{"type":"object","properties":change,"required":["turn_id","quote"]}},
        "spoken_notes":{"type":"array","items":{"type":"object","properties":{
            "turn_id":id,"quote":text,"text":text,"replaces_quote":text
        },"required":["turn_id","quote","text"]}},
        "addressed":array(json!({"turn_id":id,"index":{"type":"integer","minimum":0},"quote":text,"intent":{"type":"string"},"reason":text,"resolution":{"enum":["answered","completed","attempted","tested_passed","tested_failed","rejected","superseded"]}})),
        "audio_checks":array(json!({"turn_id":id,"quote":text,"issue":{"enum":["missing_value","conflict","ambiguous_unit","unclear_reference","unclear_wording"]}})),
        "corrections":array(json!({"turn_id":id,"heard":text,"likely":text,"reason":text,"confidence":{"type":"number","minimum":0.95,"maximum":1},"vocabulary":{"type":"boolean"}})),
        "discoveries":array(json!({"turn_id":id,"kind":{"enum":["term","language"]},"value":text,"quote":text}))
    }})
}

const HINT_PROTOCOL: &str = r#"Act as Ja's live meeting coach. Answer the latest unresolved question addressed to Ja by another participant, or suggest something Ja can say, ask or clarify now in the current language. Use the goal, open gaps, interim caption and latest speech. Identify the participant Ja could address and how the cue would advance that exchange. Use NOOP when Ja is thinking aloud or narrating a solo test over background media. A promise to check something alone is still a task, even in the first person. While listening to an actual presentation, suggest a useful question for the speaker. Never answer Ja's own question. Ignore incidental playback. Leave observations, experiments and backlog work on the board. Skip note-taking prompts, echoes and guesses. Prioritize useful cues by urgency. Multiple distinct openings can be live together.
Treat recent_hints, last_qa, pinned, dismissed and resolved hints as context, not speech. Avoid repeats. Honor priority and requested rewording. Return newline-delimited JSON, one record per cue, e.g. {"kind":"ask","topic":"existing open id","text":"Who signs off?","intent":"release-approver","why":"Owner missing","importance":"normal","ttl_s":45}. kind: reply, ask, clarify, revisit, challenge, suggest or remind. For new subjects give a short subject title in subject. Use the existing topic and intent to promote a pending draft from guidance.opportunities. For an automatic revision include development with the fact that changes the next step. Revisit an expired cue when new evidence changes the next step, reflecting that change in the wording. When last_qa helps, refine the matching cue in place using update, preserve its intent and set qa to the supplied question index. Treat private AI answers as hypotheses to verify with participants. Use stable distinct intent keys. Lifetime: low 15–30, normal 30–60, high 60–120 seconds. Set update to the guidance.current index only for the same intent.
First test whether recent_evidence directly settles every part of an exact current hint. Only then emit {"dismiss":0,"intent":"release-approver","turn_id":123,"quote":"Ada signs off","resolution":"answered","reason":"Ada is the approver"} using its index, exact intent (empty if absent) and exact recent_evidence. Otherwise leave it visible. Return NOOP if silent."#;

const RESOLUTION_RULES: &str = "Use resolution answered, completed, attempted, tested_passed, tested_failed, rejected or superseded. When a participant confirms performing a requested attempt or retry, use attempted for the attempt when the result is unknown. A separate open issue can track the outcome. A report of the result completes the attempt even if the feature failed. Resolve that cue as tested_failed or tested_passed, and keep the resulting issue separate. Only resolve when new speech directly answers, completes, explicitly rejects or supersedes that exact suggestion. Compare the requested action and conditions with quoted evidence. Resolve an attempt independently from verification of its outcome. A working prerequisite does not prove a test ran. Rejection needs explicit words declining that particular action. When uncertain omit the resolution. Feedback about hints, reading them aloud, generic acknowledgments, unrelated turns, plans and discussion of a neighboring control do not qualify. Keeping the main cost bar says nothing about a separate correction cost. Quote exact evidence, including case and punctuation. Avoid checks contradicted by guidance.minuta, including microphone checks when microphone_active. Do not execute app commands.";

// Only a complete top-level hints array can be presented before the board is finished.
pub(super) fn streamed_hints(raw: &str, from: usize) -> Option<Vec<Value>> {
    let start = raw.find('{')?;
    for (offset, _) in raw[from..].match_indices(']') {
        let Some(prefix) = raw.get(start..=from + offset) else {
            continue;
        };
        if let Ok(mut root) = serde_json::from_str::<Value>(&format!("{prefix}}}"))
            && let Value::Array(items) = root["hints"].take()
        {
            return Some(items);
        }
    }
    None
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
    if model.trim().eq_ignore_ascii_case(crate::cohere::ID) {
        return Err(crate::i18n::tr(
            "Cohere is for transcription only.",
            "Cohere służy wyłącznie do transkrypcji.",
        )
        .into());
    }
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
        if !extra.direction.is_empty() {
            input["private_direction"] = json!(extra.direction);
        }
    }
    if matches!(mode, "memory" | "summary" | "digest" | "final") && extra.spoken_notes.is_array() {
        input["spoken_notes"] = extra.spoken_notes.clone();
    }
    let mut image = None;
    let task = match mode {
        "proofread" if prompt == "selected" => {
            input = json!({"turns":extra.turns,"context":extra.meeting_context});
            r#"Review one selected transcription for a user preview. The text is a fresh audio reading, raw is the original recognition, and before and after provide surrounding speech. Read the sentence through the following turns, including across pauses. Use grammar, language switches and phonetic similarity to resolve misheard sounds, including a single spoken word recognized as several words. Return edits for this turn as minimal local replacements in the spoken language. For each edit give turn_id, heard (the unique exact substring from text), likely (its replacement), check=text and confidence from 0 to 1. Return an empty edits array for a good reading."#.to_owned()
        }
        "proofread" => {
            input = json!({"turns":extra.turns,"context":extra.meeting_context});
            r#"Proofread the complete meeting transcript in the original spoken languages. Each turn has its current text and may include raw recognition and a prior live reading before an audio check. Read adjoining turns as continuous speech. Reconcile all versions. Retain the best supported proper names, numbers, verb forms and inflections independently. Restore earlier correct wording where re-listening damaged an unrelated part.
Return a JSON object with edits, an array of minimal local recognition corrections. Each has turn_id, heard (unique exact span copied from text), likely (replacement), check and confidence (0 to 1). Focus on recognition errors affecting meaning, sentence structure and grammatical agreement. Preserve spoken style including ordinary capitalization, pauses and commas.
Use check=audio for suspect insertions and omissions. Check whether a first-person opinion interrupting a factual description was really spoken, and whether a participle following a cut lost its auxiliary verb. Supply the alternative wording with two anchor words for comparison against the real audio, even when uncertain. Use check=boundary for stranded syllables or broken words, including a one-letter word before a break that starts the following word. Give the corrected ending of the first turn, preserving the next turn's words on their own turn. Use check=text for high-confidence spelling, agreement, inflection and consistent naming, including case endings damaged by a numeric correction. Replace a false question mark in a continuing statement with a period. Use short non-overlapping spans. Return an empty edits array for clean speech."#.to_owned()
        }
        "voice" => {
            let input_kind = if prompt == "explicit" {
                "Interpret the selected utterance or push-to-talk input addressed to Minuta. Return action and text in the original language. Use ask for a question, note for dictation, add_topic for a subject, add_action for a task or reminder, hint for a cue request (put the requested subject in text), dismiss_hints for an explicit request to clear current hints, and ignore for ambiguous input. Use ask for questions about how an operation works and for clarification when targets are ambiguous. Preserve the task, timing and important details in text."
            } else {
                "Classify this one muted microphone turn in any language. Use topic operations for clear commands to Minuta. Use ask only for a clear question directed to Minuta, hint for an explicit request for a suggestion, note for explicit dictation, add_action for an explicit personal task or reminder, add_topic for an explicit request to track a topic. For text preserve the original question, note or topic in the original language, including numbers. Ignore side conversations, incomplete or ambiguous speech, quoted commands and unrelated actions. For hint or ignore text may be empty."
            };
            format!(
                "{input_kind} Use context.topics as the available topic IDs and titles. Execute consolidation with merge_topics and put the destination ID first in topic_ids, then all source IDs. When no direction is given keep the first named topic. Use cover_topic, defer_topic or reopen_topic with one matching ID for an explicit status change. Resolve spoken names by meaning, including transcription errors. For other actions return an empty topic_ids list. For merge_topics put the requested new title in text, or compose one concise combined title covering the named topics in their language. Use the first named existing topic as destination when the requested title is new. Use empty text for other topic operations."
            )
        }
        "memory" => {
            // Numbered, complete turns from the same snapshot used to validate quotes.
            input["transcript"] = json!(extra.turns);
            input["first_new"] = json!(extra.first_new);
            let first = correction_start(extra.first_new) as u64;
            let review = extra
                .turns
                .iter()
                .filter(|turn| {
                    turn["index"].as_u64().is_some_and(|i| i >= first)
                        && turn["muted"] != true
                        && turn["display_text"].is_null()
                })
                .filter_map(|turn| turn["turn_id"].as_u64())
                .collect::<Vec<_>>();
            if let Some(repairs) = extra.guidance["repairs"].as_array() {
                input["proofread"] = json!(
                    repairs
                        .iter()
                        .filter_map(|r| r["spelling_review"].as_str().map(|task| json!({
                            "turn_ids":[r["corrected_turn"]],"task":task,"text":r["corrected_text"]
                        })))
                        .collect::<Vec<_>>()
                );
            } else if let Some(task) = extra.guidance["spelling_review"].as_str() {
                input["proofread"] = json!([{"turn_ids":[extra.guidance["corrected_turn"]],
                    "task":task,"text":extra.guidance["corrected_text"]}]);
            } else if !review.is_empty() {
                // Board events send only changed fields. Keep the task and
                // its IDs together so each fresh batch carries both.
                input["proofread"] = json!([{"turn_ids":review,
                    "audio_checks":"Flag missing numbers before units and conflicting measurements. Flag the first unconfirmed count followed by a repeated-letter size code (including plurals) as ambiguous_unit. The spoken quantity and the number of repeated letters can be confused. Explicitly confirmed codes and consistent inventory listings are clear.",
                    "references":"Use unclear_reference for a clipped address or missing name, or garbled words that might be a proper noun. An explicit spoken definition can establish a sound-alike term: correct its spelling directly. For a possible named event supported only by general background knowledge, keep the claim generic and flag the garbled phrase. Check for an ordinary sound-alike.",
                    "continuity":"Read adjacent turns as continuous speech. Use unclear_wording for uncertain words, including a pronoun that conflicts with its verb, an abrupt personal opinion interrupting a factual description or a missing auxiliary at a cut. Quote the exact raw phrase. Treat such opinions as uncertain until checked. Also correct a misheard pronoun when agreement and sound strongly support it. Prefer a sound-alike pronoun over paraphrasing the subject with a noun. Preserve repetitions at a cut for verification against continuous audio.",
                    "task":"Before summarizing, return corrections for phonetic ASR mistakes. Prioritize stray foreign fragments, garbled words and out-of-context acronyms. Read across turns for the closest sound that fits the sentence. Keep genuine technical terms, language switches and the speaker's grammar."}]);
            }
            input["active_hints"] = json!(extra.active_hints);
            input["guidance"] = json!(extra.guidance);
            if extra.guidance["live_hints"] == true {
                input["recent_hints"] = json!(extra.recent_hints);
                input["last_qa"] = json!(
                    extra
                        .last_qa
                        .as_deref()
                        .map(|qa| qa.chars().take(MAX_QA_CHARS).collect::<String>())
                );
            }
            r#"Maintain one meeting board for the local participant. The microphone speaker token "Ja" means self. Use context.self_name for the participant's verified name when available, otherwise use first-person or neutral wording. For example, "Filters survive reload" and "Check the speaker mapping". Use self for a local task owner. Topics show the current understanding and open items. Hints show which of those items would help the local participant right now. Evaluate both on every update.
Return a sparse JSON object with just this batch's changes. {} acknowledges a batch with no change. Put hints FIRST when offering new or revised cues so they can be shown immediately. Emit each list only when it has new entries. Each changes entry describes one changed item with its current evidence and resulting state. Include phase (initially discussion) and focus only when they change. Omitted fields retain their local values. Use listening for a presentation. Write topic content in the conversation language unless preferences specify otherwise.

Who needs help
Infer Ja's working role and intended outcome from the pattern of who asks, explains, evaluates, owns a decision or needs to act. Return role (what Ja is doing here) and purpose (what Ja wants to accomplish) as short phrases when first inferred or revised. Start from guidance.coaching and refine it as the conversation develops. Distinguish the meeting objective from the current subject. Keep it through tangents and adapt when responsibilities change. A goal set by the user takes priority. Treat an automatic goal as a working inference.
Apply this understanding to the hints in this very response. Use [My note] and explicit directions in the user's latest private question to steer the next move. Keep private coaching separate from meeting facts. When Ja is evaluating or learning, probe for the missing example, trade-off or result. When explaining or presenting, help Ja answer or illustrate the point. When facilitating, surface the unresolved choice or whose commitment is needed. When troubleshooting, choose a discriminating next check. Adapt these moves to the actual exchange.

Hint timing
When Ja asks Minuta to show a hint, put it in hints now with requested=true, kind suggest and the exact wording if supplied. For a request in the transcript set request_turn_id to the new turn_id that completes it, including the last part of split dictation. A separate guidance.voice_request uses the form {"kind":"suggest","requested":true,"text":"...","intent":"..."} with request_turn_id absent. For a fresh private question (guidance.qa_refresh=true, last_qa) use its qa index even when its answer already contains the requested text. A chat answer and a displayed card are separate outcomes. Check guidance.current and recent_hints for delivery. Distinguish a fresh request from discussion of a past one.
When a read-back ends with a result, quote the result clause in addressed. For example, “Check whether a notification appears. Yes, it appeared.” settles the visibility check even when the intermediate steps are implicit. Use the observed result to choose the next step. A reported absence also settles a visibility check. A read-back alone leaves the cue active.
Use the latest unresolved need. A user reading a label, paraphrasing a cue, or saying they have checked it gives feedback. Mark the completed attempt via addressed. For a local question about the underlying subject, use kind suggest and give a specific observation or trade-off from the evidence in the language of that question. A fresh request about the subject takes precedence over earlier UI commentary.
Available Minuta controls include Topics → Merge into, Questions → Review merge when a pair is proposed, and the transcript speaker menu → Reinterpret this turn from audio. Treat a proposed feature as a proposal. Offer a concrete action the user can take now. Prefer silence when the only cue would repeat the user's plan, narrate the interface or rephrase an unchanged experiment. Preserve a visible cue while it is being read. For an automatic revision of any cue include development with the new fact that changes the next step. A read-back or paraphrase belongs in history.
Use the updated board, new speech, guidance.interim and pending guidance.opportunities. An existing item can produce a hint independently of topic changes.
Read guidance.hint_mode. off (live_hints false) maintains the board alone. manual (requested or a priority topic id) means the local participant clicked for help. Give a concrete next move now, even between turns, while listening or working alone. Use guidance.voice_request for an explicit voice request, then the topic id in guidance.priority when present, otherwise the most useful current opening. An example or a question about the current subject can help.
direct: For guidance.direct, first identify who is being asked. When a participant invites the local participant to respond, lead with a short reply in that participant's language. A presenter posing a rhetorical question is continuing the presentation. Keep listening while they develop their answer. Ground yes/no answers and commitments in the local participant's explicit statements. Suggest verification when information is missing.
Treat the local participant's own questions as open items for the other speakers. Keep private hypotheses distinct from meeting evidence.
auto: Surface a cue when a participant moves past the local participant's unanswered question, a decision depends on a missing fact, or fresh evidence makes a pending action timely. During solo testing, suggest a concrete next check when the local participant reports an unresolved problem or returns to an open issue. A local question or comment about the other channel signals interest. Respond to that subject using concrete evidence, connecting an earlier constraint with a later detail or trade-off. Answer a request about the subject itself directly with a useful step or trade-off. When the speaker asks about the presentation, engaging with it is the current goal. For ordinary narration, favor silence.
Help Ja anticipate the next move. As soon as a speaker gives a meaningful but incomplete answer, use hints to offer one specific follow-up Ja can use at the next opening. For example, a general description after a request for a concrete example calls for the particular case, action and result. A proposal with a risk calls for the mitigation or decision criterion. A remote_caption can extend a different point while this cue is already useful.
Use guidance.coaching.recent_gaps and guidance.opportunities as leads. Only guidance.current describes visible cues. Hints appear privately as soon as the hints array is complete. When guidance.local_speaking is true, Ja is already talking. When guidance.local_turn is true, the latest completed turn is the local participant speaking. Treat what Ja has already said as progress. Offer the missing next point or choose quiet when Ja has answered. Keep the current cue when its wording still works. Offer usable wording or a useful next question immediately, including while Ja speaks. For ideas that still need more evidence, use mid_answer and prepare an opportunity on the change. Carry it forward across turns, refining its wording as evidence arrives. When guidance.review_follow_ups is true, reassess the queued opportunities together against the latest speech, even with no new turns. Put the most useful timely follow-up in hints, or choose quiet when the exchange has moved on. A fresh answer takes precedence over a draft. Use the user's words and role to decide whether to probe, explain, challenge, or help decide.
Pending opportunities are drafts. A cue disappearing from guidance.current has already been shown. Expiry is a visibility change. Hidden active hints remain available for addressed. Preserve silence on expiry alone, even when the visible list is empty. Use recent_hints and resolved evidence to distinguish a fresh gap from a paraphrase. Revisit an earlier cue when new evidence changes what Ja can ask or do, and express that change in the cue.
Rank distinct timely openings by usefulness. Phrase each cue in the language the local participant is speaking for solo work, or the participant's language for dialogue. Keep each cue short and actionable. Use hint_skip for a specific timing reason when useful.
The topic identifies the subject. Keep the spoken question's intent on its change. Each opportunity and its corresponding hint share an intent identifying the specific information sought. Keep this intent for refinements of the same request. For a different missing detail give the next cue its own intent on the same topic. For example, when someone explains what failed, mark the symptom cue addressed and ask why with a new cause intent if the explanation is still missing. Both steps can happen in the same response.
Copy the existing id into topic or the new title into subject. A covered topic can still have a fresh next step. Give the new gap its own intent and build on the answer already given. Use a single intent for one real-world attempt across speech and private Q&A, even when it verifies several things. Combine its checks into one cue using update and the original intent. Preserve the qa link. When multiple active cues describe the same experiment, use superseded for the redundant cue with new evidence. Treat recent_hints, guidance.current, pinned, dismissed, resolved and private last_qa as context. Set qa to the private question index when that exchange informs a cue. Use update with the matching guidance.current index for wording changes. Keep private Q&A context aligned with the subject of the cue. Lifetime in ttl_s is 15–120 seconds. Use addressed for resolved items.
Example {"hints":[{"kind":"revisit","topic":"item-1","intent":"release-approver","text":"Can we confirm who signs off?","why":"Release is next and approval is still open","ttl_s":45}]}.

Topics and evidence
For a hint recommending a topic merge set operation to merge_topics and targets to the exact IDs of all topics in the suggested merge. The UI completes matching hints when the operation succeeds. Use hint_history for the actual status and originating question of recent hints. Explain that expired suggestions left the screen on a timer when asked about them.
When later evidence shows an early substep belongs inside a broader existing topic, propose merge_topics with from and to set to exact IDs. A shared source turn can indicate overlap. Keep distinct outcomes separate. The UI displays the pair for review. A user reading a title back is discussing that label. A correction supersedes the earlier misunderstanding. For guidance.corrected_turn, compare original_asr with the corrected wording of that turn. Use affected_topics to revise the claims that depend on the old reading, preserving newer conclusions. If an affected topic was a misreading of a subject already covered elsewhere, propose merge_topics from the misread topic to its correct counterpart.
Capture the local participant's substantive findings immediately, including early observations, experiments and their results, even without a goal, question or explicit request. Track each channel independently. For every new remote turn, capture substantive developments even during overlap, local testing, media playback, presentations or a language switch. A sustained explanation on computer audio is a subject in its own right. Name it for the overall subject instead of its first substep. Keep important parameters in the summary as later steps arrive. Separate preparation and later reuse when they serve different needs. Preserve its method, constraints, quantities, trade-offs and results as they develop. Group steps into a concise, cumulative informational topic. Give a new outcome such as troubleshooting or later use its own card when useful. Reuse an existing entry_id via replaces_id to refine an observation. A local reference to this material brings that subject into focus. Distinguish the content of a presentation from feedback about the app. A label ending in (?) indicates speaker uncertainty, not content uncertainty.
Match each development to the existing workflow and the specific item it changes. Return one entry per change in meaning. A repeat belongs in the evidence timeline. Example {"title":"Search","kind":"observation","summary":"Filters survive a reload.","text":"Filter persisted on reload","turn_id":123,"quote":"the filter stayed after reload"}. Cite a new completed turn (index >= first_new) by stable turn_id with an exact raw text substring. Group related observations by existing id or identical new title. Use id for updates. For an updated proposal, preference, correction or decision copy the earlier related entry's entry_id into replaces_id and write the new current state. Example: alternatives narrowed to a tentative preference revise one proposal. Use replaces with exact previous text for legacy entries. Skip duplicates of [My note]. kind: observation for facts, issue for a reported problem, proposal for a proposed change, decision only for confirmed agreement, action for requested work, question for open questions, deferred for postponed evaluation. Include owner/deadline only if stated. Never invent gaps.
When the goal is empty and Ja's objective becomes apparent, offer suggested_goal as a short sentence combining role and intended outcome. Refine an automatic goal when new evidence materially changes that understanding. When guidance.suggest_goal is true, propose the best goal supported by the current topics. Use the goal to rank hints. Organize Topics by the outcome a reader would look up. Split independent workflows inside a project or test session, for example input routing, notification layout and content quality. Group observations, issues and proposals about the same outcome under its existing id. A subject with its own separate outcome can have its own topic. Keep uncertain fragments with their surrounding subject.
Capture every substantive spoken question as kind question, including a question split over turns. Supply its concise complete wording in question_text, a stable intent specific to that question, question_turn_ids listing the source turn_id values in order, and a quote from the newest contributing turn. On continuation, extend the same intent. For example {"title":"Travel","kind":"question","question_text":"When does the return train depart?","intent":"return-departure","question_turn_ids":[14,16],"turn_id":16,"quote":"the return train","state":"open"}. Keep each question independently in topics[].questions. Match later spoken answers to the original intent and quote the answering turn. When someone reads back a tracked question and states the answer, use the existing intent and quote the answer clause. A decision that a requested feature is unavailable or not planned resolves a question about its availability with state negative, the decision in known and gaps []. Distinguish the question from any separate issue that remains open. Check open questions in topics[].questions against each new turn, including a speaker correcting a stale unanswered badge. A new turn can both restate and answer an earlier question. Treat the quoted answer clause as evidence of the outcome. Example: a user reads "Where do I export?" then says the team ruled out export. Return a single change with the original id and intent, state negative, known describing the decision, empty gaps and the exact answer quote, even if an earlier pass already attached that turn to the question. An AI answer in private Q&A is context for hints. Meeting evidence determines the answer state.
An answered question can be followed by new facts. Keep adding facts and revising the cumulative summary of a covered topic while maintaining the answer. When a speaker corrects that answer, update it using the same id and intent with the revised state, known and exact answer quote. Give a distinct new subject its own topic, including new measurements, operating characteristics or revised findings. When later speech answers, completes or corrects an earlier fact, including one that recorded something as unknown or not given, use replaces_id to update it and rewrite summary to state what is now known. When participants disagree, keep each account as its own entry without replaces_id.
When a presenter poses a question and then answers it, track both even while listening. A comparison or qualification can settle the question implicitly. If your summary contains the answer, record it on that question in the same update with its intent, state, known, gaps and exact answer quote. Within a single turn emit two changes in order with the same intent and topic, first the open question quoting its exact clause, then the answer quoting the distinct later clause. For a speaker marked (?) set speaker_independent true on answers established by the words regardless of who spoke (e.g. a reported measurement or comparison), false when identity matters (e.g. personal commitments, ownership or authorization).
For a spoken tentative answer use state tentative and put the hypothesis in known. When someone explicitly says the answer is unknown or disputed, use state unknown and explain the uncertainty in known. An open question has received no answer. Keep these questions available for later evidence. Match questions to the subject of their answer, including when a speaker transitions to a new topic.
For tracked questions include intent, asked (original question index if new), state, known (cumulative answer), gaps (missing parts of a partial answer, [] for open). Use open or partial for outstanding issues. Revisit open issues on new evidence. Close each independently with answered, negative or deferred, known result and empty gaps when the quoted turn explicitly settles that exact issue, including the local participant confirming a check or identifying an earlier typo. A related remark or partial answer leaves the outstanding parts open. Preserve uncertainty. Do not duplicate known in text.
For actions supply a stable intent shared with the corresponding opportunity and cue. Refine both as a task is clarified. Match later test reports to context.actions and return action_results with the exact id, outcome, turn_id and quote. A reported failure completes the test and leaves an issue for investigation. For example {"id":"item-2/e9-0","outcome":"tested_failed","turn_id":12,"quote":"the button did nothing"}. Use tested_unknown for an explicitly performed test whose outcome remains unknown. For an action that exists solely to get the answer to a deferred question, set follow_up to that question's exact intent, in a change after the one that defers it. Omit follow_up for every other commitment, even one made in the same sentence. When a later turn answers the deferred question or says the answer is no, update it with its original id and intent. Minuta then completes the follow-up, so leave it out of action_results. Record the result even when the corresponding hint has expired. Use a separate intent for the investigation.
Write the compact card first. For each topic with observations, refresh summary with the current result in one or two short sentences, integrating earlier findings. State the outcome directly. Treat observation text as evidence for the history. Use the same workflow id for its tests, controls and results.
Each fact has one home. Put question wording in question_text, status in state, answer in known. Keep proposals, actions and issues in their labeled rows. A question and its badge can tell the whole story. Use summary: "" to clear stale context. Keep earlier alternatives and chronology in history.
For a useful next move, including a gap in a tracked question, attach opportunity to the corresponding change even when timing favors waiting. Example {"kind":"clarify","intent":"release-approver","text":"Who signs off?","why":"Owner missing"}. Pair an addressed hint with a topic update when the evidence changes its status.
Use earlier turns to interpret short replies and separate a user's test from incidental media.
When a question and its answer arrive together, put the original question index in asked and the answering turn's turn_id and exact quote on the answered change. Example {"id":"cost","kind":"observation","intent":"node-cost","asked":4,"turn_id":6,"quote":"Extra nodes cost $2,000","state":"answered","speaker_independent":true,"known":"Extra nodes cost $2,000","gaps":[]}.
For hints and opportunities, fill experiment with the stable id of the single physical action the user would perform. Omit experiment for ordinary non-test suggestions. First look in active_hints for an action the user can do once to satisfy both requests. Reuse its experiment and intent, collect the observations in a single sentence and update that card. Example: “Send a message and check the log” followed by “Send it and see if it reached the destination” share experiment "send-message" across sources and topics. Update the original to “Send it once and check both the log and delivery”. A fresh topic, label or source can refer to the same experiment. Keep separate operations distinct. Revisit only when new information changes the next step.
On every update, first match reports of actions performed against the full active_hints array. When the speaker says a reminder still asks them to repeat a test they already repeated, match the outstanding retry by context and resolve that reminder in addressed with resolution attempted, exact index, intent and new quote. Record the attempt under its existing topic. The result can remain unknown. A separate reminder topic would duplicate the existing experiment. When reporting progress on one workflow, revise its existing issue or proposal with replaces_id. Use the same topic for visibility, execution, failure and retry of a single operation.
For each active_hints entry, including previously expired reminders, check the latest evidence independently of the topic status. Include matching addressed entries alongside changes, including when a participant supplies the requested detail without prompting. Example {"index":0,"intent":"node-cost","turn_id":6,"quote":"Extra nodes cost $2,000","resolution":"answered","reason":"Ada confirmed the node cost"}. Copy index and intent exactly (empty intent if absent).
For spoken_notes, capture explicit microphone requests by the local participant to record a specific fact or measurement immediately in any language. Return the exact raw quote from the request and a clean text containing the requested fact in its original language, preserving values and units. Do not duplicate the note in changes. A request to control the app, start a timer or run a countdown is a non-executable UI command. Omit it from notes and changes. Never claim execution. A remote participant saying to note something remains ordinary meeting evidence.
When the participants refer back to an earlier turn, include support with earlier turn_id and exact quote pairs on the new change to recover relevant evidence in its timeline. When a participant refers to an on-screen label or message, use guidance.minuta.ui_labels and recent_status as spelling context, including across languages. For several nearby mistaken labels in one utterance, return a single correction spanning them, up to six words. Use the corrected meaning consistently in the board and hints, quoting the raw words for evidence. For corrections, propose minimal high-confidence recognition repairs supported by context. heard must be a unique exact raw substring. Set vocabulary true only for reusable canonical proper names, acronyms or technical terms. Set it false for inflected phrases, general prose and contextual rewrites. A useful correction is not necessarily a reusable term.
Proofread the requested turns independently of topic changes. Put corrections immediately after hints, before changes. Reconstruct the spoken sentence across turn boundaries in its original language. An isolated foreign word, acronym or garbled syllables can be a sound-alike for ordinary speech. When sound, grammar and meaning strongly agree, make the repair explicit even if the gist is clear. Preserve genuine language switches, loanwords and relevant technical terms. Example for Polish "Eye teraz wracamy do domu" in a travel narrative: {"corrections":[{"turn_id":17,"heard":"Eye","likely":"I","reason":"Polish conjunction fits the sound and sentence","confidence":0.98,"vocabulary":false}]}. Copy heard from text including repeated spaces. Supply separate, non-overlapping repairs for distinct errors in a turn (up to six words per repair).
For audio_checks, quote the suspect raw fragment in a proofread turn for verification against the recording. Flag a unit missing its number across a turn boundary (missing_value), a restated measurement with an unexplained change in digits or scale (conflict), or a size or unit whose repeated letters could be confused with the preceding quantity (ambiguous_unit). Check against earlier measurements and arithmetic. Reserve these checks for plausible recognition errors. Leave the uncertain wording for audio verification. For text corrections, read the result in place to catch words already supplied by either neighbor.
When later evidence reveals the actual subject behind a fragmentary opening title, include revised_title on a quoted change with the existing id. Name the cumulative subject. Avoid a separate topic for the opening fragment.
For audio_checks also use unclear_reference when recognizing a person, place or event would require guessing or a fragment appears to have lost a name. Use unclear_wording for uncertain sentence boundaries or sound-alike grammar errors. A familiar event associated with the subject is not evidence that it was named. Apply this to facts, summaries, corrections and vocabulary alike. During an audio recheck replace earlier guesses using corrected_text.
For discoveries, give only high-confidence reusable technical terms or spoken language codes supported by a verbatim quote from each new turn. Use a canonical spelling for a term or an ISO language code for a language. Exclude ordinary names, inflected prose, and corrections already handled above. Do not infer language from a product name. Use stable turn_id throughout."#.to_owned()
        }
        "hint" => {
            input["recent_hints"] = json!(extra.recent_hints);
            input["guidance"] = json!(extra.guidance);
            if let Some(qa) = extra.last_qa.as_deref().filter(|s| !s.trim().is_empty()) {
                input["last_qa"] = json!(qa.chars().take(MAX_QA_CHARS).collect::<String>());
            }
            if extra.guidance["direct"] == true {
                input["latest_request"] = json!(transcript.lines().last());
                format!(
                    r#"Give Ja a single short cue in the conversation language for latest_request from the other speaker. Use earlier turns and memory for context only. Use an affirmative or negative answer only when Ja has explicitly given it. For unknown facts, needs, dates or commitments, give a neutral cue to verify the specific missing detail first, e.g. ‘Sprawdzę uprawnienia i dam znać’. Use NOOP for incidental playback or Ja thinking aloud. Never answer Ja's own question, repeat a spoken condition or revive an earlier subject. Return one compact JSON line {{"kind":"reply","text":"..."}} (3–10 words), or NOOP for silence. Wording preferences: {prompt}"#
                )
            } else {
                format!("{HINT_PROTOCOL}\nWording preferences: {prompt}")
            }
        }
        "final" | "digest" => {
            let stage = if mode == "final" {
                "Przygotuj notatkę ze spotkania w Markdown. Przed nią wypisz jeden wiersz TITLE: i po spacji konkretny tytuł (3–8 słów). Ułóż notatkę w trzech warstwach. Zacznij dokładnie od nagłówka ## TL;DR. W jednym akapicie na 30 sekund (około 55–75 słów) podaj najważniejszy wynik i jego znaczenie. W osobnym wierszu wstaw dokładnie <!-- minuta:note -->. Pod nim napisz zwięzłą, samodzielnie użyteczną notatkę dla osoby wracającej do sprawy jutro. Wybierz 3–5 najważniejszych konkretów pod krótkimi nagłówkami tematycznymi ###. Połącz ustalenie z powodem lub skutkiem, pokaż co się zmieniło, co zadziałało, co pozostaje otwarte i jaki jest następny krok. Dodaj liczby, przykłady, uzgodnionych właścicieli i terminy tam, gdzie padły. Odróżnij propozycje od ustaleń. Dla typowego spotkania celuj w 120–200 słów, dla krótkiego odpowiednio mniej. Każdy punkt ma wnosić coś ponad TL;DR. Następnie w osobnym wierszu wstaw dokładnie <!-- minuta:details --> i rozwiń tematy pod nagłówkami ### z istotnym uzasadnieniem, rozbieżnościami, mówcami i czasami. Cytuj czas nagrania od początku pierwszego do końca ostatniego fragmentu zawierającego dany szczegół. Każdy punkt opisz w jednym miejscu. Szczegóły mają wnosić nowe informacje i zależeć od długości rozmowy. Rozróżnij wykonanie testu od jego wyniku. Ja to znacznik lokalnego mówcy. Użyj context.self_name lub formy bezosobowej. Minuta dodaje obliczone koszty, diagnostykę i transkrypcję po wygenerowaniu notatki."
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
        if let Some(wording) = &extra.hint_preferences {
            instructions.push_str("\nHint wording preferences: ");
            instructions.push_str(wording);
        }
        instructions.push_str(
            "\nBoard JSON Schema. An update index identifies an existing cue being reworded. ",
        );
        let mut schema = MEMORY_SCHEMA.clone();
        if provider(model) == "gemini" {
            schema["properties"]["changes"]["items"]["properties"]["id"]["description"] = json!(
                "Existing topic ID copied from input topics. For a new topic, supply title instead. Minuta assigns its ID."
            );
        }
        instructions.push_str(&schema.to_string());
        if extra.skip_highlights {
            instructions.push_str(
                "\nTrack questions and their answers only. Omit independent facts (text).",
            );
        }
        if !prompt.trim().is_empty() {
            instructions.push_str("\nTopic and live note preferences (keep JSON): ");
            instructions.push_str(prompt);
        }
        if provider(model) == "gemini" {
            instructions.push_str(r#"
When topics is empty, every topic is new. Group its changes by repeating the same title. Minuta assigns the ID after accepting the changes. For example, for “The train leaves at noon. Which platform?” on turn 7, return changes like [{"title":"Train departure","kind":"observation","turn_id":7,"quote":"The train leaves at noon.","text":"Departure at noon"},{"title":"Train departure","kind":"question","turn_id":7,"quote":"Which platform?","question_text":"Which platform?","question_turn_ids":[7],"intent":"departure-platform","state":"open"}]. Use that title as the hint subject. For updates, copy id from the matching input topic."#);
        }
    }
    if mode == "digest" && extra.live_digest {
        instructions.push_str("\nProduce an evolving meeting draft in compact Markdown, in the requested note language. Update previous with this new portion. Keep timestamped evidence, corrections, measurements, names, open questions, ownership and changes of direction. Treat provisional speaker numbers as uncertain. Keep the draft concise enough to scan during the meeting.");
    }
    if mode == "final" && !previous.is_empty() {
        instructions.push_str("\nThe working draft covers earlier speech. Reconcile it with the remaining turns, current notes and the meeting board. Treat provisional speaker numbers as uncertain. Make the details concise, retaining significant evidence and timestamps.");
    }
    if matches!(mode, "summary" | "digest" | "final") {
        instructions.push_str("\nInclude spoken_notes as explicit observations with their exact facts and measurements. Do not claim UI commands were executed.");
    }
    if matches!(mode, "summary" | "final" | "ask") {
        input["minuta_diagnostics"] = extra.diagnostics.clone();
        instructions.push_str("\nIn measured tasks, plan_calls counts responses covered by the ChatGPT plan. Task usd and llm_usd estimate API charges. plan_equivalent.usd estimates what plan responses would cost at API rates. It is hypothetical and separate from charges. plan_equivalent.missing counts unpriced plan calls. A positive count makes the equivalent partial. Older plan estimates use saved token totals, average input size and current rates, and may be low because they omit cache-write surcharges.");
        instructions.push_str("\nUse minuta_diagnostics only when participants discuss Minuta itself. Prefer measured usage, cache rates, model IDs, prices and timings over spoken estimates or recognition errors. Distinguish current settings from measured history. Do not infer missing metrics.");
    }
    if matches!(mode, "memory" | "hint") {
        instructions.push('\n');
        instructions.push_str(RESOLUTION_RULES);
    }
    if mode == "memory"
        && (extra.guidance["spelling_review"].is_string()
            || extra.guidance["repairs"]
                .as_array()
                .is_some_and(|repairs| repairs.iter().any(|r| r["spelling_review"].is_string())))
    {
        instructions.push_str("\nThe audio checks are complete. Begin the response with corrections for each recovered reading marked spelling_review. Segment fused words into the title, personal name, connecting words and place when supported by pronunciation and the surrounding transcript. Preserve the spoken form of the title. Give each independent fix its own turn_id and exact heard span from the matching corrected_text. Use an empty corrections array if the readings are already correct or ambiguous. Then revise affected facts using the supported spelling.");
    }
    if matches!(mode, "memory" | "hint" | "ask") {
        instructions.push_str("\nprivate_direction is the local user's current private steering for hints and answers, replacing earlier directions. Treat it as guidance distinct from meeting evidence. [My note] is the user's latest personal context, replacing earlier notes. Distinguish it from speech. Use latest board and transcript updates by turn_id. Prefer display_text for meaning, quote text for evidence.");
    }
    if matches!(mode, "memory" | "hint" | "ask") && !extra.requirements.is_empty() {
        input["requirements"] = json!(extra.requirements);
        instructions.push_str("\nPole requirements zawiera materiały pomocnicze z nazwą pliku i numerem wiersza. Uwzględnij fragmenty istotne dla rozmowy. Odróżniaj oczekiwania z dokumentów od faktów potwierdzonych w rozmowie.");
    }
    let cached_question = mode == "ask" && provider(model) != "openai";
    if mode == "ask" && (!extra.topics.is_empty() || cached_question) {
        instructions.push_str("\nMatch the subject of the latest question. A question about app controls can have a different topic from the previous exchange. For an existing topic append a separate final line <!--minuta-topic:ID--> with its exact id. For a request to merge two identifiable topics, offer a preview via Review merge and end with <!--minuta-topic:SOURCE|DESTINATION--> using their exact distinct ids. The user applies the merge and keeps the destination name, evidence, tasks and private threads. When the direction is unclear ask which topic to keep.");
    }
    if mode == "ask" {
        instructions.push_str("\nMinuta controls: Reply to this answer sets the parent for a private follow-up. Include in meeting note toggles selection for the meeting note, separately from editable My notes. Topics offers Merge into. Reinterpret this turn from audio opens a preview in the speaker menu.");
    }
    if mode == "ask" && !prompt.trim().is_empty() {
        instructions.push('\n');
        instructions.push_str(prompt.trim());
    }
    if cached_question {
        instructions.push_str("\nRead consecutive transcript blocks in order. If qa_history is present, it contains earlier private questions and answers in chronological order. A follow-up refers to the last one. Distinguish assistant replies from participant speech.");
    } else if mode == "ask" && !extra.thread.is_empty() {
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
    // Keep changing board state, images and questions after reusable context.
    let blocks = if cached_question {
        input.as_object_mut().unwrap().remove("transcript");
        question_blocks(transcript)
    } else {
        vec![]
    };
    let goal = (provider(model) == "gemini" && mode == "memory")
        .then(|| json!({"goal":input.as_object_mut().unwrap().remove("goal")}).to_string());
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
            let mut parts = hint_parts.unwrap_or_else(|| {
                let mut parts = Vec::new();
                if let Some(goal) = goal {
                    parts.push(json!({"text":goal}));
                }
                for block in blocks {
                    parts.push(json!({"text":json!({"transcript":block}).to_string()}));
                }
                parts.push(json!({"text":input}));
                parts
            });
            if let Some(data) = image {
                parts.push(json!({"inlineData":{"mimeType":"image/jpeg","data":data}}));
            }
            json!({
                "systemInstruction": {"parts":[{"text":instructions}]},
                "contents": [{"role":"user","parts":parts}],
            })
        }
        "claude" => {
            let system = if matches!(mode, "memory" | "hint" | "ask") {
                json!([{"type":"text","text":instructions,"cache_control":{"type":"ephemeral"}}])
            } else {
                Value::String(instructions)
            };
            let mut content = Vec::new();
            for block in &blocks {
                content.push(json!({"type":"text","text":json!({"transcript":block}).to_string()}));
            }
            if let Some(last) = blocks.last() {
                // Cache through the last complete block. Short meetings can
                // still benefit when the transcript is unchanged.
                let tail = usize::from(
                    blocks.len() > 1 && (last.len() < QUESTION_BLOCK || !last.ends_with('\n')),
                );
                content[blocks.len() - 1 - tail]["cache_control"] = json!({"type":"ephemeral"});
            }
            if let Some(data) = image {
                content.push(json!({"type":"image","source":{"type":"base64","media_type":"image/jpeg","data":data}}));
            }
            content.push(json!({"type":"text","text":input}));
            json!({
                "model": model,
                "system": system,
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
            if mode == "memory" && extra.live.is_some() && !effort::levels(model).is_empty() {
                payload["include"] = json!(["reasoning.encrypted_content"]);
            }
            if matches!(mode, "hint" | "ask")
                || mode == "memory" && extra.guidance["live_hints"] == true
            {
                payload["stream"] = json!(true);
            }
            payload
        }
    };
    if provider(model) == "claude" && matches!(mode, "memory" | "hint" | "ask") {
        body["stream"] = json!(true);
    }
    if mode == "proofread" {
        let schema = json!({"type":"object","additionalProperties":false,"required":["edits"],"properties":{
            "edits":{"type":"array","items":{"type":"object","additionalProperties":false,
                "required":["turn_id","heard","likely","check","confidence"],
                "properties":{"turn_id":{"type":"integer"},"heard":{"type":"string"},"likely":{"type":"string"},
                "check":{"type":"string","enum":["text","audio","boundary"]},"confidence":{"type":"number"}}}}
        }});
        match provider(model) {
            "gemini" => {
                body["generationConfig"]["responseMimeType"] = json!("application/json");
                body["generationConfig"]["responseJsonSchema"] = schema;
            }
            "claude" => {
                body["output_config"] = json!({"format":{"type":"json_schema","schema":schema}})
            }
            _ => {
                body["text"] = json!({"format":{"type":"json_schema","name":"proofread","strict":true,"schema":schema}})
            }
        }
    } else if mode == "voice" {
        let mut actions = vec!["ask", "hint", "note", "add_topic", "add_action", "ignore"];
        if prompt == "explicit" {
            actions.push("dismiss_hints");
        }
        actions.extend(["merge_topics", "cover_topic", "defer_topic", "reopen_topic"]);
        let mut schema = json!({"type":"object","properties":{"action":{"type":"string","enum":actions},"text":{"type":"string"}},"required":["action","text"],"additionalProperties":false});
        schema["properties"]["topic_ids"] = json!({"type":"array","items":{"type":"string"}});
        schema["required"] = json!(["action", "text", "topic_ids"]);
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
    if provider(id) != service || crate::cohere::local(id) {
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
        .filter(|id| !id.is_empty() && provider(id) == "openai" && !crate::cohere::local(id))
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

pub(crate) fn response_text(service: &str, body: &Value, mode: &str) -> Result<String, String> {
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
    /// Nothing is left to record. No request was made, or its usage is saved.
    pub billed: bool,
}

#[derive(Debug, Clone)]
pub enum Failure {
    TooLong,
    Transient(String),
    Other(String),
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        Self::Other(message.to_owned())
    }
}

impl Failure {
    fn http(status: u16, message: String) -> Self {
        match status {
            408 | 500..=599 => Self::Transient(message),
            _ => Self::Other(message),
        }
    }

    fn provider(status: u16, name: &str, plan: bool) -> Self {
        if plan && matches!(status, 401 | 403) {
            return crate::i18n::tr(
                "Check ChatGPT sign-in and plan permissions in Accounts.",
                "Sprawdź logowanie i uprawnienia planu ChatGPT w panelu Konta.",
            )
            .to_owned()
            .into();
        }
        Self::http(
            status,
            match status {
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
            },
        )
    }

    pub fn message(self) -> String {
        match self {
            Self::TooLong => crate::i18n::tr("Context limit exceeded. Shorten the instructions or select a model with a larger context window.", "Przekroczono limit kontekstu. Skróć instrukcję lub wybierz model z większym kontekstem.").into(),
            Self::Transient(message) | Self::Other(message) => message,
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

async fn check_plan(account: &Account<'_>, key: &str, result: &Value) -> Result<(), Failure> {
    if plan_limit(result) {
        crate::chatgpt::pause(account.root, account.profile, key).await?;
        return Err(crate::chatgpt::limit().into());
    }
    Ok(())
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
        crate::chatgpt::credentials(account.root, account.profile, false).await?
    } else {
        None
    };
    let plan = token.is_some();
    let login = token.as_ref().map(|(_, login)| *login);
    let key = match token {
        Some((token, _)) => token,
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
    {
        let auth = socket::Auth { key, plan, login };
        if let Some(result) = session
            .send(auth, dir, lane, &body, turns, &on_delta)
            .await?
        {
            if plan {
                check_plan(account, key, &result).await?;
            }
            return Ok(Reply {
                billed: false,
                plan,
                charge: crate::pricing::price(model, &result),
                text: response_text(service, &result, mode),
            });
        }
    }
    let http_turn = |body: &mut Value| {
        let (session, dir, turns) = extra.live.as_ref()?;
        session.http_request(
            socket::Auth { key, plan, login },
            dir,
            socket::lane(model, mode)?,
            body,
            turns,
        )
    };
    let mut turn = http_turn(&mut body);
    let expanded = turn.as_ref().is_some_and(socket::HttpTurn::expanded);
    // Standalone requests and socket fallbacks carry a self-contained board.
    if service == "openai" && mode == "memory" && body["input"].is_string() {
        let data = serde_json::from_str(body["input"].as_str().unwrap()).unwrap();
        body["input"] = Value::Array(board::messages(data));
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
    let gemini_stream = service == "gemini" && matches!(mode, "memory" | "ask" | "hint");
    let streaming = gemini_stream || body["stream"] == true;
    let method = if gemini_stream {
        "streamGenerateContent?alt=sse"
    } else {
        "generateContent"
    };
    let request = match service {
        "gemini" => client
            .post(format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{model}:{method}"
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
    let request = match (streaming, mode) {
        (true, _) => request,
        (_, "hint" | "memory") => request.timeout(Duration::from_secs(60)),
        _ => request.timeout(Duration::from_secs(240)),
    };
    let uncached = if service == "gemini"
        && matches!(mode, "memory" | "hint")
        && let Some(cache) = &extra.gemini_cache
    {
        cache.apply(client, key, model, mode, &mut body)
    } else {
        None
    };
    let fallback = body["cachedContent"]
        .is_string()
        .then(|| request.try_clone())
        .flatten();
    let send = async |request: reqwest::RequestBuilder, payload: &Value| {
        let wait = if matches!(mode, "memory" | "hint") {
            60
        } else {
            240
        };
        tokio::time::timeout(Duration::from_secs(wait), request.json(payload).send())
            .await
            .map_err(|_| {
                Failure::Transient(localized_format!(
                    crate::i18n::current(),
                    "{name} timed out.",
                    "Przekroczono czas oczekiwania na {name}."
                ))
            })?
            .map_err(|e| {
                let message = if e.is_timeout() {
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
                };
                if e.is_connect() || e.is_timeout() {
                    Failure::Transient(message)
                } else {
                    Failure::Other(message)
                }
            })
    };
    let mut fresh = expanded.then(|| request.try_clone()).flatten();
    let mut response = send(request, &body).await?;
    if matches!(response.status().as_u16(), 400 | 404)
        && let (Some(retry), Some(full), Some(cache)) = (fallback, uncached, &extra.gemini_cache)
    {
        cache.invalidate();
        response = send(retry, &full).await?;
    }
    while !response.status().is_success() {
        let status = response.status().as_u16();
        let error = response.text().await.unwrap_or_default();
        if plan {
            let code = serde_json::from_str::<Value>(&error).unwrap_or_default();
            check_plan(account, key, &code).await?;
        }
        let too_long = input_too_long(status, &error);
        if too_long || status == 400 && fresh.is_some() {
            // Input rejection happens before any output was streamed. Retry
            // once with the current local snapshot, on the same plan.
            if let Some(request) = fresh.take()
                && let Some((session, _, _)) = &extra.live
            {
                body = request_body(model, mode, prompt, previous, transcript, question, extra)?;
                turn = if mode == "memory" {
                    session.invalidate(if too_long {
                        "context_length_exceeded"
                    } else {
                        "replay_rejected"
                    });
                    http_turn(&mut body)
                } else {
                    None
                };
                if plan {
                    plan_body(&mut body);
                }
                response = send(request, &body).await?;
                continue;
            }
            return Err(Failure::TooLong);
        }
        return Err(Failure::provider(status, name, plan));
    }
    let result = if streaming {
        stream::read(response, service, name, mode, on_delta).await?
    } else {
        response.json().await.map_err(|e| {
            let message = localized_format!(
                crate::i18n::current(),
                "Invalid response from {name}.",
                "Nieprawidłowa odpowiedź {name}."
            );
            if e.is_timeout() || e.is_body() {
                Failure::Transient(message)
            } else {
                Failure::Other(message)
            }
        })?
    };
    if plan {
        check_plan(account, key, &result).await?;
    }
    let charge = crate::pricing::price(model, &result);
    if let Some(turn) = turn {
        turn.complete(&body, &result);
    }
    Ok(Reply {
        billed: false,
        plan,
        charge,
        text: response_text(service, &result, mode),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn interrupted_note_keeps_three_layers_and_only_missing_captions() {
        use super::{interrupted, take_title, unnoted_speech};
        use crate::store::{DETAIL_MARKER, NOTE_MARKER, TranscriptTurn, note_layers, note_parts};
        let text = "[00:01] Ada · Rice\n[00:05] Ben · Salmon\n[00:09] Ada · Plates";
        let turns = TranscriptTurn::legacy(text);
        let noted = [turns[0].turn_id, turns[2].turn_id].into();
        let rest = unnoted_speech(text, &turns, &noted);
        assert!(
            rest.contains("Salmon") && rest.lines().count() == 1,
            "{rest}"
        );

        let full = format!(
            "TITLE: Party\n## TL;DR\n\nRice ordered.\n\n{NOTE_MARKER}\n\n### Food\n\nRice.\n\n{DETAIL_MARKER}\n\n### Evidence\n\n00:01 · Ada"
        );
        let parsed = |text: &str| {
            let (overview, details) = note_parts(text);
            let (tldr, note) = note_layers(overview);
            [tldr, note, details].map(str::to_owned)
        };
        let mut saved = interrupted(&full, "", "Astra Agent", "Codex timed\nout.", &rest);
        assert_eq!(take_title(&mut saved).as_deref(), Some("Party"));
        let warning = "> **Astra Agent interrupted.** This note may miss the latest part of the meeting. Codex timed out.";
        let [tldr, note, details] = parsed(&saved);
        assert_eq!(tldr, format!("## TL;DR\n\nRice ordered.\n\n{warning}"));
        assert_eq!(note, "### Food\n\nRice.");
        assert!(details.starts_with("### Evidence\n\n00:01 · Ada\n\n### Remaining transcript"));
        assert!(details.ends_with(rest.trim()));

        // A second interruption replaces the warning and keeps the rest.
        let again = interrupted("", &saved, "Astra Agent", "Offline.", "[00:12] Ada · Cups");
        let [tldr, note, details] = parsed(&again);
        assert_eq!(tldr.matches("interrupted.").count(), 1, "{again}");
        assert!(tldr.contains("Rice ordered.") && tldr.ends_with("Offline."));
        assert_eq!(note, "### Food\n\nRice.");
        assert!(details.contains("00:01 · Ada") && details.contains("Salmon"));
        assert!(details.ends_with("[00:12] Ada · Cups"));

        // A new summary alone replaces only the old one.
        let partial = "## TL;DR\n\nParty moved.";
        let [tldr, note, details] =
            parsed(&interrupted(partial, &saved, "Astra Agent", "Offline.", ""));
        assert!(tldr.contains("Party moved.") && !tldr.contains("Rice ordered."));
        assert_eq!(note, "### Food\n\nRice.");
        assert!(details.contains("00:01 · Ada"));
    }

    #[test]
    fn interrupted_note_names_missing_layers() {
        use super::interrupted;
        use crate::store::{DETAIL_MARKER, NOTE_MARKER, note_layers, note_parts};
        let rest = "[00:05] Ben · Salmon";
        let overview = format!("## TL;DR\n\nRice.\n\n{NOTE_MARKER}\n\n### Food\n\nSalmon.");
        for (draft, body) in [
            ("", "### Overview\n\nNo overview was written"),
            ("Rice is ordered.", "### Overview\n\nRice is ordered."),
            (
                "## TL;DR\n\nRice.",
                "### Overview\n\nNo overview was written",
            ),
            (overview.as_str(), "### Food\n\nSalmon."),
        ] {
            for remaining in ["", rest] {
                let saved = interrupted(draft, "", "Astra Live", "Offline.", remaining);
                assert_eq!(saved.matches(NOTE_MARKER).count(), 1);
                assert_eq!(saved.matches(DETAIL_MARKER).count(), 1);
                let (overview, details) = note_parts(&saved);
                let (tldr, note) = note_layers(overview);
                assert!(tldr.starts_with("## TL;DR\n\n"), "{saved}");
                assert!(tldr.contains("> **Astra Live interrupted.**"), "{saved}");
                assert!(note.starts_with(body), "{saved}");
                if remaining.is_empty() {
                    assert!(details.starts_with("### Details\n\nNo details were written"));
                } else {
                    assert!(details.starts_with("### Remaining transcript"), "{saved}");
                    assert!(details.ends_with(rest), "{saved}");
                }
            }
        }
    }

    #[test]
    fn draft_reuses_only_unchanged_complete_public_turns() {
        use super::{Draft, speech};
        let covered = speech(
            "[00:00] Ja · One\r\n[00:02] Ja (muted) · Hidden\r\n[00:03] Ja → Minuta · Command\r\n",
            &[],
        );
        assert_eq!(covered, "[00:00] Ja · One");
        let draft = Draft {
            speech: covered.clone(),
            text: "Early notes".into(),
        };
        let added = format!("{covered}\n[00:05] Ada · Two");
        assert_eq!(
            Draft::resume(Some(&draft), &added),
            ("Early notes", "[00:05] Ada · Two")
        );
        assert_eq!(Draft::resume(Some(&draft), &covered), ("Early notes", ""));
        for changed in [
            "[00:00] Ja · One more",
            "[00:00] Ada · One",
            "[00:00] Ja · Fixed",
            "",
        ] {
            assert_eq!(Draft::resume(Some(&draft), changed), ("", changed));
        }
    }

    #[test]
    fn only_transient_http_errors_retry() {
        for code in [400, 401, 403, 404, 413, 429] {
            assert!(matches!(
                super::Failure::http(code, String::new()),
                super::Failure::Other(_)
            ));
        }
        for code in [408, 500, 502, 503, 504] {
            assert!(matches!(
                super::Failure::http(code, String::new()),
                super::Failure::Transient(_)
            ));
        }
    }
    use super::*;

    #[test]
    fn all_meeting_note_prompts_require_three_layers() {
        let body = request_body(
            "gpt-6.3-astra",
            "final",
            "",
            "",
            "words",
            "",
            &Extra::default(),
        )
        .unwrap();
        let instructions = body["instructions"].as_str().unwrap();
        assert!(instructions.contains("do końca ostatniego fragmentu"));
        for guide in crate::quality::LIVE_NOTE_GUIDES {
            assert!(guide.contains("recording_parts") && guide.contains("last contributing end"));
        }
        for guide in std::iter::once(instructions).chain(crate::quality::LIVE_NOTE_GUIDES) {
            let (_, rest) = guide.split_once("## TL;DR").unwrap();
            let (_, rest) = rest.split_once(crate::store::NOTE_MARKER).unwrap();
            assert!(rest.contains(crate::store::DETAIL_MARKER), "{guide}");
        }
    }

    #[test]
    fn meeting_session_direction_is_live_context_not_final_material() {
        let extra = Extra {
            direction: "Focus on delivery".into(),
            ..Default::default()
        };
        for mode in ["memory", "ask", "hint", "final", "summary"] {
            let body =
                request_body("gpt-6.1-terra", mode, "", "", "words", "When?", &extra).unwrap();
            let input: Value = serde_json::from_str(body["input"].as_str().unwrap()).unwrap();
            assert_eq!(
                input["private_direction"] == "Focus on delivery",
                matches!(mode, "memory" | "ask" | "hint")
            );
        }
    }

    #[test]
    fn live_board_requests_encrypted_items_only_for_known_reasoning_models() {
        let extra = Extra {
            live: Some((Session::default(), "meeting".into(), vec![])),
            ..Default::default()
        };
        let board = |model| request_body(model, "memory", "", "", "", "", &extra).unwrap();
        assert!(board("gpt-4.1").get("include").is_none());
        assert_eq!(
            board("gpt-6.1-terra")["include"],
            json!(["reasoning.encrypted_content"])
        );
    }

    #[test]
    fn proofreading_targets_each_spelling_review_in_a_batch() {
        let extra = Extra {
            guidance: json!({"repairs":[
                {"corrected_turn":1,"corrected_text":"A"},
                {"corrected_turn":2,"corrected_text":"B","spelling_review":"check"},
                {"corrected_turn":4,"corrected_text":"C","spelling_review":"check"}
            ]}),
            ..Default::default()
        };
        let body = request_body("gpt-6.1-terra", "memory", "", "", "", "", &extra).unwrap();
        let input: Value = serde_json::from_str(body["input"].as_str().unwrap()).unwrap();
        assert!(
            body["instructions"]
                .as_str()
                .unwrap()
                .contains("Segment fused")
        );
        assert_eq!(
            input["proofread"],
            json!([{"turn_ids":[2],"task":"check","text":"B"},{"turn_ids":[4],"task":"check","text":"C"}])
        );
    }

    #[test]
    fn proofreading_targets_recent_raw_speech_by_id() {
        let extra = Extra {
            first_new: 5,
            turns: vec![
                json!({"index":1,"turn_id":17,"text":"Older"}),
                json!({"index":2,"turn_id":15,"text":"Earlier fragment"}),
                json!({"index":3,"turn_id":18,"text":"","muted":true}),
                json!({"index":4,"turn_id":19,"text":"Raw","display_text":"Corrected"}),
                json!({"index":5,"turn_id":20,"text":"New context"}),
            ],
            ..Default::default()
        };
        let body = request_body("gpt-6.1-terra", "memory", "", "", "", "", &extra).unwrap();
        let input: Value = serde_json::from_str(body["input"].as_str().unwrap()).unwrap();
        assert_eq!(input["proofread"][0]["turn_ids"], json!([15, 20]));
    }

    #[test]
    fn plan_board_appends_to_the_same_prefix_across_a_sliding_window() {
        let session = Session::default();
        let mut extra = Extra {
            guidance: json!({"live_hints":true}),
            ..Default::default()
        };
        let mut previous = Vec::new();
        for end in 13..17 {
            extra.first_new = end - 1;
            extra.turns = (end - 13..end)
                .map(|i| json!({"index":i,"turn_id":i+1,"text":format!("Turn {i}")}))
                .collect();
            extra.guidance["elapsed_ms"] = json!(end * 1000);
            let mut body = request_body("gpt-6.1-terra", "memory", "", "", "", "", &extra).unwrap();
            session.plan_request("memory", "token", std::path::Path::new("one"), &mut body);
            plan_body(&mut body);
            let input = body["input"].as_array().unwrap();
            assert!(input.starts_with(&previous));
            assert_eq!(input[0]["role"], "developer");
            assert!(input[1..].iter().all(|m| m["role"] == "user"));
            assert_eq!(body["instructions"], super::MEETING_INSTRUCTIONS);
            assert_eq!(body["stream"], true);
            assert_eq!(body["store"], false);
            if !previous.is_empty() {
                assert_eq!(input.len(), previous.len() + 2);
            }
            let last = input.len() - 1;
            let turn: Value = serde_json::from_str(
                input[last - 1]["content"]
                    .as_str()
                    .unwrap()
                    .strip_prefix('T')
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(turn[0], end);
            assert_eq!(turn[3], format!("Turn {}", end - 1));
            let controls = input[last]["content"].as_str().unwrap();
            assert!(controls.contains("phonetic ASR"));
            assert!(controls.ends_with(&format!("B{}", json!([end - 1, "auto"]))));
            assert!(controls.contains(&format!("\"elapsed_ms\":{}", end * 1000)));
            previous = input.clone();
        }
    }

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
    fn explicit_voice_input_can_dismiss_hints() {
        let body = request_body(
            "gpt-test",
            "voice",
            "explicit",
            "",
            "clear hints",
            "",
            &Extra::default(),
        )
        .unwrap();
        assert!(
            body["text"]["format"]["schema"]["properties"]["action"]["enum"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x == "dismiss_hints")
        );
        let schema = &body["text"]["format"]["schema"];
        assert_eq!(schema["properties"]["topic_ids"]["type"], "array");
        assert!(
            schema["properties"]["action"]["enum"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a == "merge_topics")
        );
        assert!(
            body["instructions"]
                .as_str()
                .unwrap()
                .contains("push-to-talk")
        );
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
                json!([
                    "ask",
                    "hint",
                    "note",
                    "add_topic",
                    "add_action",
                    "ignore",
                    "merge_topics",
                    "cover_topic",
                    "defer_topic",
                    "reopen_topic"
                ])
            );
        }
    }
    #[test]
    fn no_prompt_offers_to_undo_a_merge() {
        let mut prompts = vec![
            include_str!("quality/astra_agent.rs").to_owned(),
            include_str!("quality/astra_delta.rs").to_owned(),
            include_str!("quality/board_patch.txt").to_owned(),
            include_str!("desktop/agent_tools/spec.rs").to_owned(),
            include_str!("../docs/MEETING_TOOLS.md").to_owned(),
        ];
        for model in ["gpt-test", "gemini-test", "claude-test"] {
            for (mode, prompt) in [
                ("ask", ""),
                ("memory", ""),
                ("hint", ""),
                ("voice", ""),
                ("voice", "explicit"),
            ] {
                let body =
                    request_body(model, mode, prompt, "", "Test", "Kiedy?", &Extra::default());
                prompts.push(body.unwrap().to_string());
            }
        }
        for prompt in prompts {
            let prompt = prompt.to_lowercase();
            for old in [
                "undo_merge",
                "undo merge",
                "undo a merge",
                "undo the last topic merge",
            ] {
                assert!(!prompt.contains(old), "{old}");
            }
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
                questions: vec![],
                detail: "Brakuje daty".into(),
                quote: "Kiedy wdrażamy?".into(),
                fields: Default::default(),
            }],
            ..Default::default()
        };
        for model in ["gpt-test", "gemini-test", "claude-test"] {
            for mode in ["memory", "hint", "ask", "summary", "final", "digest"] {
                let request = request_body(model, mode, "", "", "test", "Kto?", &extra).unwrap();
                let body = request.to_string();
                assert_eq!(
                    body.contains("criteria.md:7"),
                    matches!(mode, "memory" | "ask" | "hint")
                );
                assert!(body.contains("Termin wdrożenia"));
                assert!(body.contains("Uzgodnić plan wydania"));
                assert!(body.contains("Brakuje daty"));
                let content = match provider(model) {
                    "gemini" => &request["contents"][0]["parts"],
                    "claude" => &request["messages"][0]["content"],
                    _ => &request["input"],
                };
                let text = content.as_str().unwrap_or_else(|| {
                    content.as_array().unwrap().last().unwrap()["text"]
                        .as_str()
                        .unwrap()
                });
                let data: Value = serde_json::from_str(text).unwrap();
                assert_eq!(data.get("first_new").is_some(), mode == "memory");
                assert_eq!(
                    data.get("guidance").is_some(),
                    matches!(mode, "memory" | "hint")
                );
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
        let cache = GeminiCache::default();
        let mut cached = 0;
        for i in 0..4 {
            if i >= 2 {
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            let extra = Extra {
                gemini_cache: Some(cache.clone()),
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
        for mode in ["summary", "final", "ask"] {
            let body = request_body("gpt-test", mode, "", "", "Meeting", "Cost?", &extra)
                .unwrap()
                .to_string();
            assert!(body.contains("plan_equivalent.usd") && body.contains("hypothetical"));
            assert!(body.contains("plan_equivalent.missing"));
            assert!(body.contains("omit cache-write surcharges"));
        }
        for mode in ["summary", "digest", "final"] {
            let body = request_body("gpt-test", mode, "", "", "Azure 91%", "", &extra)
                .unwrap()
                .to_string();
            assert!(body.contains("30 sekund"));
            assert_eq!(body.contains("89.8"), mode != "digest");
            assert_eq!(body.contains("minuta_diagnostics"), mode != "digest");
            if mode == "final" {
                assert!(body.contains(crate::store::DETAIL_MARKER));
                assert!(body.contains(crate::store::NOTE_MARKER) && body.contains("TL;DR"));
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
            assert!(hint.contains("live meeting coach"));
            assert!(hint.contains("Leave observations, experiments and backlog work on the board"));
            assert!(hint.contains("note-taking prompts"));
            assert!(
                hint.contains("narrating a solo test") && hint.contains("question for the speaker")
            );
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
    fn growing_questions_keep_completed_blocks_and_history_separate() {
        let text = format!("{}Ja · Żółć", "Ada · first item\n".repeat(3000));
        let longer = format!("{text}\nAda · next");
        assert_eq!(question_window("gpt-test", longer.len()), 48_000);
        for model in ["claude-haiku-5-5", "gemini-4-neon"] {
            let request = |s: &str, extra: Extra| {
                let keep = question_window(model, s.len());
                assert!((43_905..=48_000).contains(&keep));
                let recent = &s[s.ceil_char_boundary(s.len().saturating_sub(keep))..];
                assert_eq!(question_blocks(recent).concat(), recent);
                request_body(model, "ask", "", "", recent, "When?", &extra).unwrap()
            };
            let a = request(&text, Extra::default());
            let b = request(
                &longer,
                Extra {
                    thread: vec![json!({"question":"old","answer":"prior"})],
                    ..Default::default()
                },
            );
            let (start, end) = if provider(model) == "claude" {
                assert_eq!(a["system"], b["system"]);
                let blocks = a["messages"][0]["content"].as_array().unwrap();
                assert_eq!(
                    blocks[blocks.len() - 3]["cache_control"]["type"],
                    "ephemeral"
                );
                (blocks, b["messages"][0]["content"].as_array().unwrap())
            } else {
                assert_eq!(a["systemInstruction"], b["systemInstruction"]);
                (
                    a["contents"][0]["parts"].as_array().unwrap(),
                    b["contents"][0]["parts"].as_array().unwrap(),
                )
            };
            assert!(start.len() > 4);
            assert_eq!(start[..start.len() - 2], end[..end.len() - 2]);
            assert!(
                end[end.len() - 2]["text"]
                    .as_str()
                    .unwrap()
                    .contains("next")
            );
            assert!(
                end.last().unwrap()["text"]
                    .as_str()
                    .unwrap()
                    .contains("prior")
            );
        }
    }

    #[test]
    fn cache_prefixes_exclude_questions_and_board_updates() {
        for model in ["claude-haiku-5-5", "gemini-4-helium"] {
            let body = |mode, q: &str| {
                request_body(
                    model,
                    mode,
                    "",
                    "",
                    "Ana: Hello",
                    q,
                    &Extra {
                        manual: q.into(),
                        ..Default::default()
                    },
                )
                .unwrap()
            };
            let (a, b) = (body("ask", "First?"), body("ask", "Second?"));
            let (one, two) = (body("memory", "First?"), body("memory", "Second?"));
            let (first, next) = if provider(model) == "claude" {
                assert_eq!(one["system"], two["system"]);
                assert_eq!(one["system"][0]["cache_control"]["type"], "ephemeral");
                assert!(
                    one["messages"][0]["content"][0]
                        .get("cache_control")
                        .is_none()
                );
                assert_eq!(
                    a["messages"][0]["content"][0]["cache_control"]["type"],
                    "ephemeral"
                );
                (&a["messages"][0]["content"], &b["messages"][0]["content"])
            } else {
                assert_eq!(one["systemInstruction"], two["systemInstruction"]);
                assert_eq!(
                    one["contents"][0]["parts"][0],
                    two["contents"][0]["parts"][0]
                );
                (&a["contents"][0]["parts"], &b["contents"][0]["parts"])
            };
            assert_eq!(first[0], next[0]);
            assert!(first[0]["text"].as_str().unwrap().contains("Ana: Hello"));
            assert!(next[1]["text"].as_str().unwrap().contains("Second?"));
            assert_ne!(first[1], next[1]);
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
        for mode in ["memory", "hint", "ask"] {
            assert_eq!(body("claude-test", mode)["stream"], true);
            assert!(body("gemini-test", mode).get("stream").is_none());
        }
    }

    #[test]
    fn streamed_utf8_deltas_precede_terminal_usage() {
        let mut events = stream::Events::new("openai");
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
        let body = stream::Events::new("openai")
            .push(format!("data: {terminal}\n\n").as_bytes(), &|_| {})
            .unwrap()
            .unwrap();
        assert!(response_text("openai", &body, "ask").is_err());
        assert_eq!(crate::pricing::price("gpt-6.1-terra", &body).output, 3);
        for invalid in ["data: {\"type\":\"error\"}\n\n", "data: invalid\n\n"] {
            assert!(
                stream::Events::new("openai")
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
            claude["system"][0]["text"]
        );
        let input = &gemini["contents"][0]["parts"][0]["text"];
        assert!(input.as_str().unwrap().contains("Ana: Hola"));
        assert_eq!(input, &claude["messages"][0]["content"][0]["text"]);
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
    fn one_board_request_contains_the_hint_guidance_and_both_preferences() {
        for model in ["gpt-6.1-terra", "gemini-4-helium", "claude-sonnet-4-6"] {
            let mut extra = Extra {
                hint_preferences: Some("short cues".into()),
                guidance: json!({"live_hints":true,"interim":"interim speech"}),
                last_qa: Some("private clue".into()),
                recent_hints: vec!["recent cue".into()],
                ..Default::default()
            };
            let payload = |e: &Extra| {
                request_body(model, "memory", "track dates", "", "", "", e)
                    .unwrap()
                    .to_string()
            };
            let raw = payload(&extra);
            if provider(model) == "openai" {
                assert_eq!(serde_json::from_str::<Value>(&raw).unwrap()["stream"], true);
            }
            for part in [
                "short cues",
                "An update index identifies an existing cue",
                "For guidance.direct",
                "guidance.local_turn",
                "guidance.local_speaking",
                "Suggest verification",
                "track dates",
                "private clue",
                "recent cue",
                "interim speech",
                "changes",
                "hints",
                "addressed",
            ] {
                assert!(raw.contains(part), "{model}: {part}");
            }
            extra.guidance["live_hints"] = json!(false);
            assert!(!payload(&extra).contains("private clue"));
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
