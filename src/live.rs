use crate::{
    audio::{Clock, Incoming, Packet},
    store::Result,
    teams::Reading,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt, future::BoxFuture};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::TcpStream,
    sync::mpsc,
    time::{Instant, timeout},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest, http::HeaderValue},
};

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub type Feed = Arc<Mutex<Captions>>;
/// Opens one provider session for a source.
pub type Dial =
    Arc<dyn Fn(Settings, usize) -> BoxFuture<'static, LaneResult<Socket>> + Send + Sync>;
pub enum Lane {
    Local,
    /// Connects while its audio already queues. Counts from the given moment.
    Remote(Dial, std::time::Instant),
}
pub type Lanes = Vec<(usize, Lane)>;
/// 90 seconds of 50 ms packets, about 4.3 MB for each source.
const LANE_PACKETS: usize = 1800;
const ENDPOINT: &str = "wss://api.openai.com/v1/realtime?intent=transcription";
pub const MUTED: &str = "Ja (muted)";
pub const COMMAND: &str = "Ja → Minuta";
pub fn muted_line(line: &str) -> bool {
    let body = line
        .strip_prefix('[')
        .and_then(|s| s.split_once("] "))
        .map_or(line, |(_, body)| body);
    body.split_once(" · ")
        .is_some_and(|(who, _)| matches!(who, MUTED | COMMAND))
}
pub fn meeting_speech(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains(MUTED) && !text.contains(COMMAND) {
        return text.into();
    }
    text.split_inclusive('\n')
        .filter(|line| !muted_line(line))
        .collect::<String>()
        .into()
}
pub fn local(name: &str) -> bool {
    matches!(name, "Ja" | MUTED | COMMAND)
}

#[derive(Default)]
pub struct MuteHistory {
    pub state: Option<bool>,
    /// Teams is being read. Audio without a reading is then of unknown origin.
    pub tracked: bool,
    read: Option<std::time::Instant>,
    // Samples describe the audio before this time. All ranges are half-open, so
    // without a sample not even the first packet is covered.
    sampled: u64,
    intervals: Vec<(u64, u64)>,
    // When the reading that found each mute began. The mute is only confirmed once
    // it has finished, but the saved audio is already excluded from here.
    found: BTreeMap<u64, u64>,
    labels: BTreeMap<u64, String>,
    pending: BTreeMap<u64, String>,
    doubts: BTreeMap<u64, Doubt>,
    // From the last muted sample until it was known that the mute had ended or
    // that the signal was lost. Also other audio that no sample ever covered.
    unclear: Vec<(u64, u64)>,
    // The signal was lost, and no reading has finished since.
    lost: bool,
}
/// All microphone audio that one caption may have come from, for a provider that
/// does not say which speech it answers.
#[derive(Default)]
pub struct Doubt {
    pub ranges: Vec<(u64, u64)>,
    // Muted and command as last published. Later evidence can change both.
    shown: (bool, bool),
}
impl From<Vec<(u64, u64)>> for Doubt {
    fn from(ranges: Vec<(u64, u64)>) -> Self {
        Self {
            ranges,
            ..Self::default()
        }
    }
}
impl MuteHistory {
    fn touches(&self, start: u64, end: u64) -> bool {
        let i = self.intervals.partition_point(|&(from, _)| from < end);
        i > 0 && self.intervals[i - 1].1 > start
            || self.unclear.iter().any(|&(a, b)| a < end && b > start)
    }
    // Audio captured between two muted samples.
    fn inside(&self, start: u64, end: u64) -> bool {
        let i = self.intervals.partition_point(|&(from, _)| from <= start);
        i > 0 && self.intervals[i - 1].1 >= end
    }
    // The microphone is muted, but no sample confirms it through the end yet.
    fn awaits(&self, start: u64, end: u64) -> bool {
        self.state == Some(true)
            && self
                .intervals
                .last()
                .is_some_and(|&(from, through)| start >= from && end > through)
    }
    // Muted audio may be behind this caption.
    fn exposed(&self, start: u64) -> bool {
        !self.labels.contains_key(&start)
            && self
                .doubts
                .get(&start)
                .is_some_and(|d| d.ranges.iter().any(|&(a, b)| self.touches(a, b)))
    }
    // Audio that was not muted may be behind this caption.
    fn open(&self, start: u64) -> bool {
        self.doubts
            .get(&start)
            .is_some_and(|d| !d.ranges.iter().all(|&(a, b)| self.inside(a, b)))
    }
    /// Whether samples describe all audio before this time, or none is expected.
    pub(crate) fn settled(&self, end: u64) -> bool {
        self.state.is_none() && !self.tracked || self.sampled >= end
    }
    /// Whether this audio should not share a Gemini session with the audio already
    /// sent. A later answer could not be told apart. Audio from the moment a mute
    /// began or ended may be either. It stays with the audio before it, unless speech
    /// there is still `owed` an answer.
    pub(crate) fn divides(&self, sent: &[(u64, u64)], start: u64, end: u64, owed: bool) -> bool {
        let muted = |a, b| self.inside(a, b) || self.awaits(a, b);
        let exposed = |a, b| self.touches(a, b) || self.awaits(a, b);
        if sent.is_empty() {
            false
        } else if muted(start, end) {
            !sent.iter().all(|&(a, b)| muted(a, b))
        } else if exposed(start, end) {
            owed && (sent.iter().all(|&(a, b)| muted(a, b))
                || !sent.iter().any(|&(a, b)| exposed(a, b)))
        } else {
            sent.iter().any(|&(a, b)| exposed(a, b))
        }
    }
    // Only extend the covered audio interval on a new UIA sample. Missing
    // samples, a paused clock or an unreadable control break continuity.
    #[cfg(test)]
    fn observe(&mut self, ms: u64, sample: Option<(std::time::Instant, bool)>) {
        // Without a sample this is the start of the last packet, and nothing is
        // known about the whole of it.
        let ms = if sample.is_some() { ms } else { ms + 50 };
        self.observe_until(ms, ms, sample);
    }
    // The value was seen at some point between `ms` and `done`. It holds for all
    // audio in between only if the readings on both sides agree.
    fn observe_until(&mut self, ms: u64, done: u64, sample: Option<(std::time::Instant, bool)>) {
        let Some((at, muted)) = sample else {
            self.lose(ms);
            if self.state == Some(false) || self.state.is_none() && self.tracked {
                self.unknown(ms);
            }
            self.forget(ms);
            self.lost = self.tracked;
            return;
        };
        if self.read == Some(at) {
            return;
        }
        // The audio clock can stall while UIA keeps polling. A later
        // observation must never shorten already confirmed coverage.
        let mut ms = ms.max(self.intervals.last().map_or(0, |p| p.1));
        let done = done.max(ms);
        if std::mem::take(&mut self.lost) {
            // A mute may have gone on until now.
            self.unknown(done);
        }
        if muted {
            // The mute began somewhere between the two readings.
            if self.state == Some(false) || self.state.is_none() && self.tracked {
                self.unknown(done);
            }
            if self.state == Some(true)
                && self.read.is_some_and(|prev| {
                    at.saturating_duration_since(prev) <= Duration::from_millis(2000)
                })
                && let Some((_, end)) = self.intervals.last_mut()
                && ms.saturating_sub(*end) <= 2000
            {
                *end = ms;
            } else {
                self.lose(done);
                self.intervals.push((done, done));
                // A pause can give two mutes the same place. The first began earlier.
                self.found.entry(done).or_insert(ms);
                ms = done;
            }
        }
        if !muted {
            self.lose(done);
        }
        self.state = Some(muted);
        self.read = Some(at);
        self.sampled = self.sampled.max(ms);
    }
    /// Teams was read, but it shows no mute button. Nothing is known from here on,
    /// so speech is ordinary again.
    fn unreadable(&mut self, ms: u64, done: u64) {
        self.lose(done);
        if self.state == Some(false) || std::mem::take(&mut self.lost) {
            self.unknown(done);
        }
        self.forget(ms);
    }
    fn forget(&mut self, ms: u64) {
        self.state = None;
        self.read = None;
        self.sampled = self.sampled.max(ms);
    }
    // No sample covers the audio since the last one.
    fn unknown(&mut self, end: u64) {
        let start = self.sampled;
        match self.unclear.last_mut() {
            _ if start >= end => {}
            Some(last) if last.1 >= start => last.1 = last.1.max(end),
            _ => self.unclear.push((start, end)),
        }
    }
    fn lose(&mut self, ms: u64) {
        if self.state == Some(true)
            && let Some(&(_, through)) = self.intervals.last()
        {
            self.unclear.push((through, ms.max(through)));
        }
    }
    fn covers(&self, start: u64, end: u64) -> bool {
        let i = self
            .intervals
            .partition_point(|&(a, _)| a.saturating_add(600) <= start);
        end > start && i > 0 && self.intervals[i - 1].1 >= end
    }

    // The saved audio index also includes gaps with no caption to label.
    pub(crate) fn exclusions(&self, start: u64, end: u64) -> Vec<(u64, u64)> {
        let explicit = self.labels.get(&start).is_some_and(|s| s == "Ja");
        let begin = start.saturating_sub(2000);
        let limit = end.saturating_add(2000);
        let first = self
            .intervals
            .partition_point(|&(_, b)| b.saturating_add(50) <= begin);
        let mut ranges = Vec::new();
        for &(a, b) in self.intervals[first..]
            .iter()
            .take_while(|&&(a, _)| self.found.get(&a).map_or(a, |&ms| ms) < limit)
        {
            let a = self.found.get(&a).map_or(a, |&ms| ms).max(begin);
            let b = b.saturating_add(50).min(limit);
            if explicit {
                if a < start {
                    ranges.push((a, b.min(start)));
                }
                if b > end {
                    ranges.push((a.max(end), b));
                }
            } else {
                ranges.push((a, b));
            }
        }
        ranges
    }
}
// Devices place their samples within a few milliseconds. A mute counts as this
// much longer.
const MUTE_MARGIN: Duration = Duration::from_millis(50);
const LABELS: [&str; 2] = ["Ja", "Rozmówcy"];

pub(crate) fn unattributed(name: &str) -> bool {
    name == LABELS[1] || name == "Others"
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoiseReduction {
    #[default]
    Off,
    NearField,
    FarField,
}

impl NoiseReduction {
    fn api_value(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::NearField => Some("near_field"),
            Self::FarField => Some("far_field"),
        }
    }
}

#[derive(Clone, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub private_meeting: bool,
    pub account: String,
    pub model: String,
    pub languages: Vec<String>,
    pub delay: String,
    pub keywords: Vec<String>,
    pub context: String,
    #[serde(default)]
    pub polish_context: bool,
    #[serde(default)]
    pub adaptive: bool,
    #[serde(default)]
    pub mic_boost: bool,
    #[serde(default)]
    pub noise_reduction: NoiseReduction,
    #[serde(default)]
    pub voices: bool,
}

pub fn key(account: &str) -> Result<String> {
    provider_key("openai", account)
}

pub fn provider_key(provider: &str, account: &str) -> Result<String> {
    let prefix = match provider {
        "gemini" => "GEMINI_API_KEY",
        "claude" => "ANTHROPIC_API_KEY",
        "openai" => "OPENAI_API_KEY",
        _ => return Err(crate::i18n::tr("Unknown provider.", "Nieznany dostawca.").into()),
    };
    let suffix = match account {
        "personal" => "PERSONAL",
        "work" => "WORK",
        _ => return Err(crate::i18n::tr("Select an API account.", "Wybierz konto API.").into()),
    };
    let name = format!("{prefix}_{suffix}");
    if let Some(value) = crate::credentials::load(provider, account)? {
        return Ok(value);
    }
    let read = |n: &str| std::env::var(n).ok().filter(|v| !v.trim().is_empty());
    read(&name)
        .or_else(|| {
            if account == "personal" && provider != "openai" {
                read(prefix)
            } else {
                None
            }
        })
        .ok_or_else(|| {
            localized_format!(
                crate::i18n::current(),
                "The Windows environment variable {name} is missing.",
                "Brak zmiennej {name} w Windows."
            )
        })
}

pub fn speech_model(id: &str) -> bool {
    let has = |word: &str| id.split('-').any(|s| s == word);
    if !has("transcribe") || has("diarize") || has("tts") {
        return false;
    }
    (id.starts_with("gemini-") && has("live")) || id.starts_with("gpt-")
}

fn session(s: &Settings, source: usize) -> Result<Value> {
    if !s.model.starts_with("gpt-") || !speech_model(&s.model) {
        return Err(
            crate::i18n::tr("Unsupported speech model.", "Nieobsługiwany model mowy.").into(),
        );
    }
    if s.keywords
        .iter()
        .any(|k| k.contains(['<', '>', '\r', '\n']))
    {
        return Err(crate::i18n::tr(
            "Remove angle brackets and line breaks from the vocabulary.",
            "Usuń nawiasy ostre i znaki nowej linii ze słownika.",
        )
        .into());
    }
    let mut t = json!({"model":s.model});
    if s.model.split('-').any(|s| s == "live") {
        t["delay"] = json!(s.delay)
    }
    let legacy = s.model.starts_with("gpt-4o-");
    if legacy && s.languages.len() == 1 {
        t["language"] = json!(s.languages[0]);
    } else if !legacy && !s.languages.is_empty() {
        t["languages"] = json!(s.languages)
    }
    if !legacy && !s.keywords.is_empty() {
        t["keywords"] = json!(s.keywords)
    }
    let mut context = s.context.trim().to_owned();
    if legacy && !s.keywords.is_empty() {
        context = format!("{context} {}", s.keywords.join(", "))
            .trim()
            .to_owned();
    }
    if s.polish_context
        && s.languages.iter().any(|l| l == "pl")
        && s.languages.iter().any(|l| l == "en")
    {
        context = format!(
            "Rozmowa głównie po polsku, z angielskimi terminami i pełnymi wypowiedziami po angielsku. \
             Rozmówcy zmieniają język także w środku zdania. {context}"
        ).trim_end().to_owned();
    }
    if !context.is_empty() {
        t["prompt"] = json!(context);
    }
    let mut input = json!({
        "format":{"type":"audio/pcm","rate":24000},"transcription":t,"turn_detection":null
    });
    if source == 0
        && let Some(kind) = s.noise_reduction.api_value()
    {
        input["noise_reduction"] = json!({"type": kind});
    }
    Ok(json!({"type":"session.update","session":{"type":"transcription","audio":{"input":input}}}))
}

fn api_error(event: &Value) -> LaneError {
    let message = code(event);
    if event["error"]["type"] == "server_error"
        || matches!(
            event["error"]["code"].as_str(),
            Some("server_error" | "session_expired")
        )
    {
        LaneError::transient(&message)
    } else {
        message.into()
    }
}
fn code(event: &Value) -> String {
    let code = event["error"]["code"].as_str().unwrap_or("session_error");
    format!(
        "OpenAI Realtime • {}",
        code.chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .take(60)
            .collect::<String>()
    )
}
#[derive(Debug)]
pub struct LaneError {
    pub message: String,
    retry: bool,
}
pub type LaneResult<T> = std::result::Result<T, LaneError>;

impl LaneError {
    pub fn retryable(&self) -> bool {
        self.retry
    }

    pub fn transient(message: &str) -> Self {
        Self {
            message: message.into(),
            retry: true,
        }
    }
    pub fn http(status: u16, message: String) -> Self {
        Self {
            message,
            retry: status == 408 || (500..600).contains(&status),
        }
    }
}
impl From<String> for LaneError {
    fn from(message: String) -> Self {
        Self {
            message,
            retry: false,
        }
    }
}
impl From<&str> for LaneError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

async fn send(ws: &mut Socket, v: Value) -> LaneResult<()> {
    timeout(
        Duration::from_secs(5),
        ws.send(Message::Text(v.to_string().into())),
    )
    .await
    .map_err(|_| {
        LaneError::transient(crate::i18n::tr(
            "Audio upload timed out.",
            "Przekroczono czas wysyłania audio.",
        ))
    })?
    .map_err(|_| {
        LaneError::transient(crate::i18n::tr(
            "Lost the connection to OpenAI.",
            "Utracono połączenie z OpenAI.",
        ))
    })
}
fn authorization(s: &Settings) -> Result<HeaderValue> {
    let mut auth: HeaderValue = format!("Bearer {}", key(&s.account)?.trim())
        .parse()
        .map_err(|_| {
            crate::i18n::tr("Invalid OpenAI key format.", "Błędny format klucza OpenAI.")
        })?;
    auth.set_sensitive(true);
    Ok(auth)
}
pub(crate) fn direct() -> Dial {
    Arc::new(|s, source| Box::pin(async move { connect(&s, source).await }))
}
async fn connect(s: &Settings, source: usize) -> LaneResult<Socket> {
    if s.model.starts_with("gemini-") {
        return crate::gemini::connect(s).await;
    }
    let config = session(s, source)?;
    let mut req = ENDPOINT
        .into_client_request()
        .map_err(|_| crate::i18n::tr("Invalid API address.", "Błąd adresu API."))?;
    req.headers_mut().insert("Authorization", authorization(s)?);
    let handshake = async {
        let (mut ws, _) = connect_async(req).await.map_err(|e| match e {
            tokio_tungstenite::tungstenite::Error::Http(r) => LaneError::http(
                r.status().as_u16(),
                format!("OpenAI Realtime • HTTP {}", r.status()),
            ),
            _ => LaneError::transient(crate::i18n::tr(
                "Could not connect to OpenAI Realtime.",
                "Nie udało się połączyć z OpenAI Realtime.",
            )),
        })?;
        send(&mut ws, config).await?;
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(t) = msg {
                let v: Value = serde_json::from_str(&t).map_err(|_| {
                    crate::i18n::tr("Invalid response from OpenAI.", "Błędna odpowiedź OpenAI.")
                })?;
                match v["type"].as_str() {
                    Some("session.updated" | "transcription_session.updated") => return Ok(ws),
                    Some("error") => return Err(api_error(&v)),
                    _ => {}
                }
            }
        }
        Err(LaneError::transient(crate::i18n::tr(
            "OpenAI closed the session.",
            "OpenAI zamknęło sesję.",
        )))
    };
    timeout(Duration::from_secs(15), handshake)
        .await
        .map_err(|_| {
            LaneError::transient(crate::i18n::tr(
                "OpenAI is not responding.",
                "OpenAI nie odpowiada.",
            ))
        })?
}

/// Check the configuration and prepare a lane for each enabled source. Nothing
/// here waits for a provider or a model, so capture can start right away.
pub fn open(s: &Settings, mic: bool, system: bool, since: std::time::Instant) -> Result<Lanes> {
    // Switching devices within a connected channel needs no new lane.
    if !mic && !system {
        return Ok(vec![]);
    }
    let local = crate::cohere::local(&s.model);
    if s.model == crate::cohere::ID {
        crate::cohere::check()?;
    } else if local {
        crate::whisper::check()?;
    } else if s.model.starts_with("gemini-") {
        crate::gemini::check(s)?;
    } else {
        session(s, 0)?;
        authorization(s)?;
    }
    let dial = direct();
    Ok([mic, system]
        .into_iter()
        .enumerate()
        .filter(|(_, enabled)| *enabled)
        .map(|(i, _)| {
            let lane = if local {
                Lane::Local
            } else {
                Lane::Remote(dial.clone(), since)
            };
            (i, lane)
        })
        .collect())
}

use crate::store::{Correction, TranscriptTurn};

// Limit suppression to a single short, isolated script intrusion. A full
// phrase, a quoted foreign term and mixed-language configurations pass through.
fn script_guard(row: &mut TranscriptTurn, languages: &[String]) {
    const LATIN: &[&str] = &[
        "pl", "en", "fr", "es", "de", "it", "pt", "nl", "cs", "sk", "da", "fi", "sv", "no", "ro",
        "hu", "tr", "vi", "id", "lt", "lv", "et", "hr", "sl",
    ];
    if languages.is_empty()
        || !languages
            .iter()
            .all(|l| LATIN.contains(&l.split('-').next().unwrap_or_default()))
    {
        return;
    }
    static FOREIGN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^[\p{Devanagari}\p{Hiragana}\p{Katakana}\p{Han}\p{Hangul}\p{Arabic}\p{Cyrillic}\p{Hebrew}\p{Thai}\p{Bengali}\p{M}]{1,10}$").unwrap()
    });
    let text = &row.raw_text;
    let word = text.trim().trim_end_matches(['.', ',', '!', '?']);
    let word = if FOREIGN.is_match(word) && word.chars().any(char::is_alphabetic) {
        row.display_text.clear();
        word
    } else {
        // A very short kana fragment followed by an ASR segment break can
        // precede real speech. Keep single-spaced terms, names and quotes.
        static FRAGMENT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"^([\p{Hiragana}\p{Katakana}]{1,3}) {2,}((?:\p{Latin}|[^\p{L}])+)$")
                .unwrap()
        });
        let Some(captures) = FRAGMENT.captures(text.trim()) else {
            return;
        };
        let prefix = captures.get(1).unwrap().as_str();
        let rest = captures.get(2).unwrap().as_str();
        if rest
            .split_whitespace()
            .filter(|w| w.chars().any(char::is_alphabetic))
            .nth(1)
            .is_none()
        {
            return;
        }
        row.display_text = rest.to_owned();
        prefix
    };
    row.correction = Some(Correction {
        vocabulary: false,
        heard: word.into(),
        likely: String::new(),
        reason: "script".into(),
        confidence: 1.,
        source: "script".into(),
    });
}

mod attribution;

/// What one source's transcript lacks. Another source failing or recovering
/// never changes it.
#[derive(Default)]
struct Health {
    /// The reason and whether another attempt follows. Cleared on connection.
    failure: Option<(String, bool)>,
    /// Speech that may be missing. Stays until the recording has been saved.
    gap: Option<&'static str>,
}
impl Health {
    fn notice(&self, source: usize, recording: bool) -> Option<String> {
        let mut parts = vec![];
        if let Some((reason, retrying)) = &self.failure {
            parts.push(format!("{}.", reason.trim_end_matches('.')));
            parts.push(
                if !recording {
                    crate::i18n::tr(
                        "Some speech may be missing from the transcript. The audio is saved.",
                        "W transkrypcji może brakować wypowiedzi. Dźwięk jest zapisany.",
                    )
                } else if *retrying {
                    crate::i18n::tr(
                        "Audio recording continues. Reconnecting…",
                        "Nagrywanie trwa. Łączę ponownie…",
                    )
                } else {
                    crate::i18n::tr(
                        "Audio recording continues without live text. Check the account and speech model.",
                        "Nagrywanie trwa bez tekstu na żywo. Sprawdź konto i model mowy.",
                    )
                }
                .into(),
            );
        }
        parts.extend(self.gap.map(str::to_owned));
        let name = crate::i18n::current().speaker(LABELS[source]);
        (!parts.is_empty()).then(|| format!("{name} • {}", parts.join(" ")))
    }
}

#[derive(Default)]
pub struct Captions {
    pub(crate) agent_activity: Option<RemoteActivity>,
    pub preload: Option<crate::voices::Preload>,
    // Clip-relative times for the live speaker worker only. Saved wording can change.
    pub(crate) cohere_words: Option<BTreeMap<u64, Vec<crate::cohere::Word>>>,
    pub stable: [usize; 2],
    pub defer_turn: Option<u64>,
    pub remote_speech_end: Option<u64>,
    pub remote_processed: Option<u64>,
    identities: attribution::Identities,
    pub(crate) private: bool,
    pub(crate) audio_file: String,
    pub mute: MuteHistory,

    pub languages: Vec<String>,
    last_mic_ms: Option<u64>,
    pub prefix_turns: Vec<TranscriptTurn>,
    // Text and turns before the first live correction of the prefix.
    pub(crate) prefix_before: Option<(String, Vec<TranscriptTurn>)>,
    pub(crate) turns: BTreeMap<(u64, usize), TranscriptTurn>,
    pub(crate) astra_checked: BTreeMap<u64, (u64, usize, u64)>,
    pub(crate) astra_deferred: BTreeMap<u64, (u64, usize, u64)>,
    pub(crate) astra_warning: Option<String>,
    next_id: u64,
    pub voices: crate::voices::Timeline,
    pub filtered: BTreeMap<(u64, usize), String>,
    pub spans: BTreeMap<(u64, usize), (u64, u64)>,
    pub(crate) playback_tail: Option<(u64, u64)>,
    pub(crate) listener_playback_end: u64,
    pub(crate) listener_edges: BTreeMap<u64, u64>,
    pub pair: bool,
    pub assigned: Option<String>,
    participants: BTreeSet<String>,
    pub connected: [bool; 2],
    /// Sources whose recognizer is still loading or connecting.
    pub starting: [bool; 2],
    health: [Health; 2],
    pub prefix: String,
    pub offset_ms: u64,
    pub sent_ms: [u64; 2],
    pub recognition: crate::costs::Recognition,
    pub lines: BTreeMap<(u64, usize), String>,
    matches: BTreeMap<(u64, usize), String>,
    pub corrections: BTreeMap<u64, String>,
    tentative: BTreeMap<u64, String>,
    panel_ms: u64,
    pub panel: Vec<crate::teams::Entry>,
    pub discovery: crate::discovery::Discovery,
    partial: HashMap<(usize, String), String>,
    // Computer-channel commit IDs can arrive before or after their first delta.
    draft_starts: HashMap<String, u64>,
    open_remote: Option<(u64, u64)>,
    gemini_preview: [Option<(u64, u64)>; 2],
    /// For the next microphone caption from Gemini.
    pub gemini_doubt: Option<Doubt>,
    pub revision: u64,
    write_error: Option<String>,
    pub error: Option<String>,
}
// Replace a row with its accepted correction, unless a person or a separate
// audio review already settled it.
fn amend(row: &mut TranscriptTurn, changes: &[TranscriptTurn]) -> bool {
    let Some(new) = changes
        .iter()
        .find(|r| r.turn_id == row.turn_id && r.raw_text == row.raw_text)
    else {
        return false;
    };
    if row.manual_edit.is_some()
        || new.resegment.is_none()
            && row.correction.as_ref().is_some_and(|c| c.reason == "astra")
            && new
                .correction
                .as_ref()
                .is_some_and(|c| c.source == "memory")
    {
        return false;
    }
    let mut next = new.clone();
    next.inherit_evidence(row);
    // Pairing and Teams matches are derived on read. A wording edit must
    // not make their temporary protection permanent in the raw timeline.
    next.speaker_locked = row.speaker_locked;
    if !new.attributes(row) {
        next.attribution.clone_from(&row.attribution);
        next.dialogue.clone_from(&row.dialogue);
    } else if new.speaker_locked {
        // A locked split accepts only wording edits. Keep the staged texts
        // and boundaries but retain the raw numbers behind the displayed names.
        for (part, raw) in next.dialogue.iter_mut().zip(&row.dialogue) {
            part.speaker.clone_from(&raw.speaker);
        }
    }
    if !next.dialogue.is_empty() {
        next.reconcile_dialogue(&format!("[00:00] Rozmówcy · {}", next.visible()));
    }
    *row = next;
    true
}

impl Captions {
    pub fn set_pair(&mut self, name: &str) -> Result<()> {
        if !name.is_empty() && name != "Rozmówcy" {
            crate::store::validate_speaker(name)?;
            self.assigned = Some(name.to_owned());
        } else {
            self.assigned = None;
        }
        self.pair = true;
        Ok(())
    }
    pub fn assign_channel(&mut self, dir: &std::path::Path, name: &str) -> Result<()> {
        self.set_pair(name)?;
        // A deliberate channel edit overrides automatic pairing.
        self.pair = false;
        self.revision += 1;
        self.checkpoint(dir);
        self.flush(dir)
    }
    // Keep previously edited captions verbatim. Recognition and Teams timestamps
    // are relative to the current segment, including after a reconnect.
    pub fn resume(prefix: String, offset_ms: u64) -> Feed {
        Arc::new(Mutex::new(Self {
            voices: crate::voices::Timeline::resume(&prefix),
            prefix_turns: TranscriptTurn::legacy(&prefix),
            prefix,
            offset_ms,
            ..Self::default()
        }))
    }

    // The remote recognizer can finalize first, while the user's
    // interruption is still in the microphone recognizer's queue.
    pub fn interrupted(&self) -> bool {
        self.lines
            .last_key_value()
            .is_some_and(|(&(start, src), _)| {
                // An early interjection during a long presentation may be
                // over well before the final clause. Keep the end guard
                // anchored to audio time, independent of provider latency.
                let tail = self
                    .spans
                    .get(&(start, src))
                    .map_or(start, |(end, _)| end.saturating_sub(1800));
                src == 1
                    && self
                        .last_mic_ms
                        .is_some_and(|ms| ms >= (start + 300).max(tail))
            })
    }
    pub fn turns(&self) -> Vec<TranscriptTurn> {
        let disputed = self.disputed_groups();
        self.prefix_turns
            .iter()
            .cloned()
            .chain(self.turns.iter().map(|(&(start, source), row)| {
                let mut row = row.clone();
                if disputed.contains(&row.turn_id) {
                    row.unjoin();
                }
                row.mixed_voices = self.mixed_turn(start, source);
                if source == 1 && (self.assigned.is_some() || self.corrections.contains_key(&start))
                {
                    row.lock_speaker();
                } else {
                    if source == 1 && self.matches.contains_key(&(start, 1)) {
                        row.speaker_locked = true;
                    }
                    for (i, part) in row.dialogue.iter_mut().enumerate() {
                        if let Some(name) = self.part_name(row.turn_id, i, part) {
                            part.speaker.clone_from(name);
                            row.speaker_locked = true;
                        }
                    }
                }
                row.audio_file.clone_from(&self.audio_file);
                row.private_audio = self.private
                    || source == 0 && self.mute.exposed(start)
                    || source == 0
                        && self.spans.get(&(start, source)).is_some_and(|&(end, _)| {
                            self.mute
                                .exclusions(start, end)
                                .iter()
                                .any(|&(a, b)| a < end && b > start)
                        });
                row.span =
                    self.spans
                        .get(&(start, source))
                        .map(|&(end, _)| crate::store::TurnSpan {
                            start: self.offset_ms.saturating_add(start),
                            end: self.offset_ms.saturating_add(end),
                            source,
                        });
                row
            }))
            .collect()
    }
    #[cfg(test)]
    pub(crate) fn observe_mute(
        &mut self,
        ms: u64,
        sample: Option<(std::time::Instant, bool)>,
    ) -> bool {
        self.mute.observe(ms, sample);
        self.settle_mute(ms)
    }
    /// Apply a reading of the Teams microphone. It can be ahead of the packets.
    fn read_mute(&mut self, reading: Reading, clock: &Clock) -> bool {
        match reading {
            Reading::Stale => self.lose_mute(clock.at(std::time::Instant::now())),
            Reading::Taken { read, done, muted } => {
                let ms = clock.at(read);
                match muted {
                    Some(true) => {
                        let sample = Some((read, true));
                        self.mute.observe_until(ms, clock.at(done), sample);
                    }
                    // A mute may have lasted until the reading had finished.
                    Some(false) => {
                        let sample = Some((read, false));
                        let done = clock.at(done + MUTE_MARGIN);
                        self.mute.observe_until(ms, done, sample);
                    }
                    None => self.mute.unreadable(ms, clock.at(done + MUTE_MARGIN)),
                }
                self.settle_mute(ms)
            }
        }
    }
    /// Close the evidence after Stop. Speech that no reading covers stays private.
    fn finish_mute(&mut self, end: u64) -> bool {
        let changed = self.lose_mute(end);
        self.mute.tracked = false;
        changed
    }
    fn lose_mute(&mut self, end: u64) -> bool {
        self.mute.observe_until(end, end, None);
        self.settle_mute(end)
    }
    fn settle_mute(&mut self, ms: u64) -> bool {
        let mut changed = false;
        for (start, line) in std::mem::take(&mut self.mute.pending) {
            if self.awaiting_mute(start) {
                self.mute.pending.insert(start, line);
            } else {
                self.commit_line((start, 0), line);
                changed = true;
            }
        }
        // A sample can also describe the moments before a published caption.
        let recent = |d: &Doubt| d.ranges.iter().any(|r| r.1.saturating_add(2000) >= ms);
        let doubts = self.mute.doubts.iter();
        let starts: Vec<_> = doubts.filter(|(_, d)| recent(d)).map(|d| *d.0).collect();
        for start in starts {
            let shown = (self.mic_label(start) == MUTED, self.may_command(start));
            if let Some(doubt) = self.mute.doubts.get_mut(&start)
                && std::mem::replace(&mut doubt.shown, shown) != shown
            {
                changed |= self.lines.contains_key(&(start, 0));
            }
        }
        if changed {
            self.revision += 1;
        }
        changed
    }
    pub fn split_mic_block(&self, previous: u64) -> bool {
        self.mute.state == Some(true)
            || self
                .mute
                .intervals
                .last()
                .is_some_and(|&(_, end)| end >= previous)
            || self.mute.labels.contains_key(&previous)
    }
    fn awaiting_mute(&self, start: u64) -> bool {
        let span = self.spans.get(&(start, 0));
        span.is_some_and(|&(end, _)| {
            self.mute.state == Some(true)
                && self.mute.intervals.last().is_some_and(|&(from, through)| {
                    start >= from.saturating_add(600) && end > through
                })
        }) || self
            .mute
            .doubts
            .get(&start)
            .is_some_and(|d| !d.ranges.iter().all(|r| self.mute.settled(r.1)))
    }
    pub(crate) fn mic_label(&self, start: u64) -> &str {
        if let Some(label) = self.mute.labels.get(&start) {
            return label;
        }
        // Words that may have been spoken while muted stay out of the analysis.
        if self.spoken_muted(start) || self.mute.exposed(start) {
            MUTED
        } else {
            LABELS[0]
        }
    }
    fn spoken_muted(&self, start: u64) -> bool {
        self.spans
            .get(&(start, 0))
            .is_some_and(|&(end, _)| self.mute.covers(start, end))
    }
    // Speech of unknown origin is private, but it is not a command.
    fn may_command(&self, start: u64) -> bool {
        !self.mute.labels.contains_key(&start) && self.spoken_muted(start) && !self.mute.open(start)
    }
    fn take_doubt(&mut self, start: u64, source: usize) {
        if source == 0
            && let Some(doubt) = self.gemini_doubt.take()
        {
            self.mute.doubts.insert(start, doubt);
            let shown = (self.mic_label(start) == MUTED, self.may_command(start));
            if let Some(doubt) = self.mute.doubts.get_mut(&start) {
                doubt.shown = shown;
            }
        }
    }
    pub fn next_muted(&self, seen: &BTreeSet<u64>) -> Option<(u64, String)> {
        if self.mute.intervals.is_empty() {
            return None;
        }
        self.turns.iter().find_map(|(&(ms, source), row)| {
            (source == 0 && !seen.contains(&row.turn_id) && self.may_command(ms))
                .then(|| (row.turn_id, row.raw_text.clone()))
        })
    }
    pub fn command_eligible(&self, id: u64) -> bool {
        self.turns
            .iter()
            .any(|(&(start, src), row)| src == 0 && row.turn_id == id && self.may_command(start))
    }
    pub fn mark_command(&mut self, id: u64, dir: &std::path::Path) -> bool {
        let Some((&(start, _), _)) = self
            .turns
            .iter()
            .find(|((_, src), r)| *src == 0 && r.turn_id == id)
        else {
            return false;
        };
        if !self.may_command(start) {
            return false;
        }
        self.mute.labels.insert(start, COMMAND.into());
        self.revision += 1;
        self.checkpoint(dir);
        true
    }
    fn commit_line(&mut self, key: (u64, usize), text: String) {
        // A fast decode may beat the next UIA sample. Publish it once
        // the interval covers the end or the signal is lost.
        if key.1 == 0 && self.awaiting_mute(key.0) {
            self.mute.pending.insert(key.0, text);
            return;
        }
        if self.lines.get(&key) == Some(&text) {
            return;
        }
        if self.next_id == 0 {
            self.next_id = self
                .prefix_turns
                .iter()
                .map(|r| r.turn_id)
                .max()
                .unwrap_or(0);
        }
        let mut row = TranscriptTurn::new(self.next_id + 1, &text);
        script_guard(&mut row, &self.languages);
        // A replacement or late interruption invalidates the whole cut.
        // A filtered new decode never enters the timeline.
        let affected = self
            .turns
            .get(&key)
            .and_then(|r| r.resegment.as_ref())
            .or_else(|| {
                if row.visible().trim().is_empty() {
                    return None;
                }
                let (_, left) = self.turns.range(..key).next_back()?;
                let (_, right) = self.turns.range(key..).next()?;
                left.resegment
                    .as_ref()
                    .filter(|s| s.group.contains(&right.turn_id))
            });
        if let Some(group) = affected.map(|s| s.group.clone()) {
            if self.manually_joined().iter().any(|id| group.contains(id)) {
                // Keep every physical source of a manual edit. A new
                // interruption still gets its own chronological slot.
                if self.turns.contains_key(&key) {
                    return;
                }
            } else {
                for row in self
                    .turns
                    .values_mut()
                    .filter(|r| group.contains(&r.turn_id))
                {
                    row.unjoin();
                }
            }
        }
        if row.visible().trim().is_empty() {
            self.filtered.insert(key, text);
            self.lines.remove(&key);
            self.turns.remove(&key);
            self.matches.remove(&key);
            return;
        }
        self.filtered.remove(&key);
        self.next_id += 1;
        self.turns.insert(key, row);
        self.lines.insert(key, text);
    }
    pub fn correct_words(
        &mut self,
        dir: &std::path::Path,
        changes: &[TranscriptTurn],
    ) -> Result<()> {
        let turns = self.turns.clone();
        let prefix = (self.prefix.clone(), self.prefix_turns.clone());
        for row in self.turns.values_mut() {
            amend(row, changes);
        }
        // The prefix is stored as text and rows. A difference between them
        // would read as a manual edit when the meeting is opened again.
        if self.prefix.lines().count() == self.prefix_turns.len() {
            let mut text = String::with_capacity(self.prefix.len());
            for ((line, row), old) in self
                .prefix
                .split_inclusive('\n')
                .zip(&mut self.prefix_turns)
                .zip(&prefix.1)
            {
                let body = line.trim_end_matches(['\r', '\n']);
                if amend(row, changes) {
                    text.push_str(
                        &row.patched_line(old, body)
                            .unwrap_or_else(|| row.visible().to_owned()),
                    );
                    text.push_str(&line[body.len()..]);
                } else {
                    text.push_str(line);
                }
            }
            self.prefix = text;
        }
        let first = self.prefix_before.is_none() && self.prefix_turns != prefix.1;
        if first {
            self.prefix_before = Some(prefix.clone());
        }
        self.revision += 1;
        let saved = crate::store::transcript_path(dir).map(|path| (std::fs::read(&path), path));
        self.checkpoint(dir);
        self.flush(dir).inspect_err(|_| {
            // The caller reports a failure, so the wording must not appear later.
            // The text can be saved without its rows. Reopening would then read
            // the correction as a manual edit.
            let _ = match saved {
                Ok((Ok(text), path)) => crate::store::replace(&path, text),
                Ok((Err(e), path)) if e.kind() == std::io::ErrorKind::NotFound => {
                    std::fs::remove_file(path).map_err(|e| e.to_string())
                }
                _ => Ok(()),
            };
            self.turns = turns;
            (self.prefix, self.prefix_turns) = prefix;
            if first {
                self.prefix_before = None;
            }
        })
    }
    #[cfg(test)]
    fn insert(&mut self, ms: u64, src: usize, line: &str) {
        self.insert_language(ms, src, line, None)
    }
    fn insert_language(&mut self, ms: u64, src: usize, line: &str, language: Option<&str>) {
        if line.is_empty() {
            return;
        }
        let fresh = !self.lines.contains_key(&(ms, src));
        self.commit_line((ms, src), line.replace(['\n', '\r'], " "));
        if self.filtered.contains_key(&(ms, src)) {
            self.revision += 1;
            return;
        }
        if fresh && let Some(language) = language {
            self.discovery.provider_language(language);
        }
        if !self.panel.is_empty() {
            self.matches.remove(&(ms, src));
            self.align(ms);
        }
        self.revision += 1;
    }
    fn panel_update(&mut self, rows: Vec<crate::teams::Entry>, now_ms: u64) -> bool {
        self.panel_ms = now_ms;
        if rows == self.panel {
            return false;
        }
        self.panel = rows;
        self.participants
            .extend(self.panel.iter().map(|r| r.name.clone()));
        if self.panel.is_empty() {
            return false;
        }
        let changed = self.align(now_ms) | self.learn_parts();
        if changed {
            self.revision += 1;
        }
        changed
    }
    // Teams also displays our own microphone. Establish the remote identity
    // from a matched output turn, and account for every visible name.
    fn candidate(&self, ms: u64) -> Option<&str> {
        let (&(at, _), name) = self
            .matches
            .range((ms.saturating_sub(15_000), 1)..=(ms.saturating_add(15_000), 1))
            .filter(|&(&(_, src), _)| src == 1)
            .min_by_key(|&(&(at, _), _)| at.abs_diff(ms))?;
        if at > ms
            && self
                .lines
                .range((ms, 1)..(at, 1))
                .any(|(&(_, src), _)| src == 0)
        {
            return None;
        }
        if self.corrections.contains_key(&at) {
            return None;
        }
        // The microphone user can be silent for the entire remote answer.
        let local = self
            .matches
            .range(..)
            .rev()
            .find_map(|(&(_, src), speaker)| (src == 0).then_some(speaker));
        for (&(time, src), other) in self
            .matches
            .range((ms.saturating_sub(18_000), 0)..=(ms.max(at), 1))
        {
            if src == 1 {
                if self.corrections.contains_key(&time) {
                    continue;
                }
                if other != name {
                    return None;
                }
            } else if other == name || Some(other) != local {
                return None;
            }
        }
        self.panel
            .iter()
            .any(|row| row.name == *name)
            .then_some(name.as_str())
            .filter(|_| {
                self.panel
                    .iter()
                    .all(|row| row.name == *name || Some(&row.name) == local)
            })
    }

    fn align(&mut self, now: u64) -> bool {
        let recent = (now.saturating_sub(33_000), 0)..;
        let mut changed = false;
        let cutoff = now.saturating_sub(18_000);
        let mut seen: BTreeSet<_> = self
            .matches
            .range(..(cutoff, 0))
            .filter(|&(&(at, src), _)| src == 1 && !self.corrections.contains_key(&at))
            .map(|(_, n)| n.clone())
            .collect();
        for (&key, text) in self.lines.range((now.saturating_sub(18_000), 0)..) {
            // The first source to use a phrase is stronger evidence than an echo.
            let Some(name) = crate::speakers::by_text(&self.panel, text) else {
                continue;
            };
            if key.1 == 0 && seen.contains(name) {
                if self.matches.get(&key).is_some_and(|n| n == name) {
                    self.matches.remove(&key);
                }
                continue;
            }
            if key.1 == 1 {
                if self
                    .matches
                    .range(..key)
                    .rev()
                    .find(|&(&(_, src), _)| src == 0)
                    .is_some_and(|(_, local)| local == name)
                {
                    continue;
                }
                seen.insert(name.to_owned());
            }
            if let std::collections::btree_map::Entry::Vacant(slot) = self.matches.entry(key) {
                slot.insert(name.to_owned());
                changed |= key.1 == 1;
            }
        }
        // A remote answer can repeat the question word for word. A later
        // microphone match also invalidates an earlier attribution.
        let local = self
            .matches
            .iter()
            .rev()
            .find_map(|(&(_, src), n)| (src == 0).then(|| n.clone()));
        if let Some(local) = &local {
            self.matches.retain(|&(at, src), name| {
                let keep = at < cutoff || src == 0 || name != local;
                changed |= !keep;
                keep
            });
        }
        if self.pair {
            let remotes: BTreeSet<_> = self
                .matches
                .iter()
                .filter(|&(&(ms, src), _)| src == 1 && !self.corrections.contains_key(&ms))
                .map(|(_, n)| n.clone())
                .collect();
            if self.participants.len() > 2
                || remotes.len() > 1
                || self
                    .assigned
                    .as_ref()
                    .is_some_and(|n| Some(n) == local.as_ref())
            {
                self.pair = false;
                self.assigned = None;
                changed = true;
            } else if self.assigned.is_none()
                && remotes.len() == 1
                && (local.is_some() || self.participants.len() == 1)
            {
                self.assigned = remotes.into_iter().next();
                changed = true;
            }
        }
        for (&(ms, src), _) in self.lines.range(recent) {
            if src != 1 {
                continue;
            }
            let guess = if self.matches.contains_key(&(ms, 1)) || self.corrections.contains_key(&ms)
            {
                None
            } else {
                self.candidate(ms).map(|name| format!("{name} (?)"))
            };
            if self.tentative.get(&ms) != guess.as_ref() {
                changed = true;
                if let Some(name) = guess {
                    self.tentative.insert(ms, name);
                } else {
                    self.tentative.remove(&ms);
                }
            }
        }
        changed
    }

    pub fn correct(
        &mut self,
        dir: &std::path::Path,
        index: usize,
        expected: &str,
        name: &str,
    ) -> Result<()> {
        let mut updated = self.transcript();
        let members =
            crate::store::relabel_group(&mut updated, &self.turns(), index, expected, name)?;
        let before = self.prefix.lines().count();
        if index < before {
            crate::store::relabel_group(
                &mut self.prefix,
                &self.prefix_turns,
                index,
                expected,
                name,
            )?;
        }
        for &i in members.iter().filter(|&&i| i < before) {
            if let Some(row) = self.prefix_turns.get_mut(i) {
                row.lock_speaker();
            }
        }
        for i in members.into_iter().filter(|i| *i >= before) {
            let &(ms, _) = self
                .lines
                .keys()
                .nth(i - before)
                .filter(|&&(_, src)| src == usize::from(!local(name)))
                .ok_or(crate::i18n::tr(
                    "The turn has changed.",
                    "Wypowiedź uległa zmianie.",
                ))?;
            if local(name) {
                self.mute.labels.insert(ms, name.to_owned());
            } else {
                self.corrections.insert(ms, name.to_owned());
                self.tentative.remove(&ms);
                // Invalidate dependent guesses even for an old turn or a closed panel.
                if self.matches.contains_key(&(ms, 1)) {
                    for (&(time, src), _) in self
                        .lines
                        .range((ms.saturating_sub(15_000), 1)..=(ms.saturating_add(15_000), 1))
                    {
                        if src == 1 && time != ms {
                            self.tentative.remove(&time);
                        }
                    }
                }
            }
        }
        self.revision += 1;
        self.checkpoint(dir);
        Ok(())
    }
    // Keep recognizing while e.g. an editor temporarily locks the export.
    // Every snapshot contains all committed turns, including earlier failed writes.
    pub(crate) fn checkpoint(&mut self, dir: &std::path::Path) {
        self.refresh_identities();
        let disputed = self.disputed_groups();
        if !disputed.is_empty() {
            for row in self
                .turns
                .values_mut()
                .filter(|r| disputed.contains(&r.turn_id))
            {
                row.unjoin();
            }
            self.revision += 1;
        }
        if self.private {
            return;
        }
        self.write_error = crate::store::transcript_path(dir)
            .and_then(|path| crate::store::replace(&path, self.transcript()))
            .and_then(|_| crate::store::save_turns(dir, &self.turns()))
            .err()
            .map(|e| {
                localized_format!(
                    crate::i18n::current(),
                    "Could not save the transcript. Retrying. {e}",
                    "Nie zapisano transkrypcji. Ponowię zapis. {e}"
                )
            });
    }

    pub fn warning(&self) -> Option<String> {
        self.write_error
            .clone()
            .or_else(|| self.recognition_warning(true))
            .or_else(|| self.astra_warning.clone())
    }

    /// Every recognizer problem at once, so that none hides another.
    pub fn recognition_warning(&self, recording: bool) -> Option<String> {
        let lanes = self.health.iter().enumerate();
        let notices: Vec<_> = self
            .error
            .clone()
            .into_iter()
            .chain(lanes.filter_map(|(i, health)| health.notice(i, recording)))
            .collect();
        (!notices.is_empty()).then(|| notices.join(" "))
    }

    // Keep an earlier problem next to one found while finishing.
    fn unfinished(&mut self, message: &str) {
        self.error = Some(
            self.error
                .take()
                .map_or_else(|| message.into(), |prior| format!("{prior} {message}")),
        );
    }

    pub fn flush(&mut self, dir: &std::path::Path) -> Result<()> {
        if self.write_error.is_some() {
            crate::store::replace(&crate::store::transcript_path(dir)?, self.transcript())?;
            crate::store::save_turns(dir, &self.turns())?;
            self.write_error = None;
        }
        Ok(())
    }

    // A Teams match on a single short utterance can be an echo. Require
    // consistent local attribution and keep the raw channel label stable.
    pub(crate) fn local_name(&self) -> Option<&str> {
        let mut names = self
            .matches
            .iter()
            .filter(|((_, src), _)| *src == 0)
            .map(|(_, n)| n.as_str());
        let first = names.next()?;
        (names.next() == Some(first)
            && names.all(|n| n == first)
            && !self
                .matches
                .iter()
                .any(|((_, src), n)| *src == 1 && n == first))
        .then_some(first)
    }

    pub(crate) fn remote_name(&self, ms: u64) -> Option<&String> {
        if let Some(name) = self.corrections.get(&ms).or(self.assigned.as_ref()) {
            return Some(name);
        }
        if self.split(ms) {
            return None;
        }
        let attributed = self
            .turns
            .get(&(ms, 1))
            .and_then(|row| row.attribution.as_ref());
        let direct = self.matches.get(&(ms, 1));
        if attributed.is_some() && direct.is_some() {
            return direct;
        }
        self.manual_turn_voice(ms)
            .or(direct)
            .or_else(|| self.bound_name(ms))
            .or_else(|| attributed.map(|a| &a.speaker))
            .or_else(|| self.tentative.get(&ms))
    }

    fn speaker(&self, ms: u64, source: usize) -> std::borrow::Cow<'_, str> {
        if source == 0 {
            return self.mic_label(ms).into();
        }
        if let Some(name) = self.remote_name(ms) {
            return name.as_str().into();
        }
        if self.split(ms) {
            return LABELS[source].into();
        }
        self.spans
            .get(&(ms, source))
            .and_then(|&(end, _)| self.voices.label(ms, end))
            .map_or_else(|| LABELS[source].into(), Into::into)
    }

    fn mixed_turn(&self, ms: u64, source: usize) -> bool {
        source == 1
            && self
                .spans
                .get(&(ms, source))
                .is_some_and(|&(end, _)| self.voices.mixed(ms, end).is_some())
    }

    // Automatic updates may retire an entire join only when none of its
    // members carries a user edit. Explicit Undo uses the saved snapshot.
    fn manually_joined(&self) -> BTreeSet<u64> {
        self.turns
            .values()
            .filter(|r| r.manual_edit.is_some())
            .filter_map(|r| r.resegment.as_ref())
            .flat_map(|s| s.group.iter().copied())
            .collect()
    }

    // Both readers must agree even between diarization and the checkpoint
    // that permanently retires the disputed overlay.
    fn disputed_groups(&self) -> BTreeSet<u64> {
        let mut first = BTreeMap::new();
        let mut disputed = BTreeSet::new();
        for (&(ms, src), row) in &self.turns {
            let Some(s) = &row.resegment else { continue };
            let name = self.speaker(ms, src);
            if unattributed(&name)
                || row.mixed_voices
                || self.mixed_turn(ms, src)
                || first.entry(s.group.first()).or_insert_with(|| name.clone()) != &name
            {
                disputed.extend(s.group.iter().copied());
            }
        }
        if !disputed.is_empty() {
            let protected = self.manually_joined();
            disputed.retain(|id| !protected.contains(id));
        }
        disputed
    }

    pub fn transcript(&self) -> String {
        let disputed = self.disputed_groups();
        let current = self
            .lines
            .iter()
            .map(|(&(ms, src), line)| {
                let line = self.turns.get(&(ms, src)).map_or(line.as_str(), |r| {
                    if disputed.contains(&r.turn_id) {
                        &r.display_text
                    } else {
                        r.visible()
                    }
                });
                let stamp = self.offset_ms.saturating_add(ms);
                format!(
                    "[{:02}:{:02}] {} · {}",
                    stamp / 60000,
                    stamp / 1000 % 60,
                    self.speaker(ms, src),
                    line
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        if self.prefix.is_empty() {
            return current;
        }
        let mut text = self.prefix.clone();
        if !current.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&current);
        text
    }
    pub fn current_voice(&self, elapsed: u64) -> Option<String> {
        let (at, voice) = self.voices.current(elapsed)?;
        // Match against the audio that produced this result, not the last
        // person listed by Teams (who may be speaking into the microphone).
        if let Some((&(start, _), &(end, _))) = self
            .spans
            .range(..=(at, 1))
            .rev()
            .find(|&(&(_, source), _)| source == 1)
            && at < end
            && let Some(name) = self.remote_name(start)
        {
            return Some(name.clone());
        }
        if let Some(name) = &self.assigned {
            return Some(name.clone());
        }
        if let Some(name) = self.manual_voice(&voice) {
            return Some(name.to_owned());
        }
        for ((source, id), line) in &self.partial {
            if *source == 1
                && self
                    .draft_span(id)
                    .is_some_and(|(a, b)| (a..b).contains(&at))
                && let Some(name) = self.teams_draft(line)
            {
                return Some(name.to_owned());
            }
        }
        if let Some(name) = self.known_voice(&voice) {
            return Some(name.to_owned());
        }
        Some(
            self.candidate(at)
                .map_or(voice, |name| format!("{name} (?)")),
        )
    }

    pub fn mixed_voices(&self) -> BTreeMap<u64, String> {
        self.turns
            .iter()
            .filter_map(|(&(ms, source), row)| {
                if source != 1 || self.remote_name(ms).is_some() {
                    return None;
                }
                let &(end, _) = self.spans.get(&(ms, source))?;
                Some((row.turn_id, self.voices.mixed(ms, end)?))
            })
            .collect()
    }

    fn teams_draft(&self, line: &str) -> Option<&str> {
        crate::speakers::by_text(&self.panel, line).filter(|name| {
            !self
                .matches
                .iter()
                .any(|(&(_, src), n)| src == 0 && n == *name)
        })
    }

    fn draft_span(&self, id: &str) -> Option<(u64, u64)> {
        if id.is_empty() {
            self.gemini_preview[1]
        } else {
            let start = *self.draft_starts.get(id)?;
            let end = self.spans.get(&(start, 1)).map(|span| span.0).or_else(|| {
                self.open_remote
                    .filter(|&(ms, _)| ms == start)
                    .map(|(_, end)| end)
            })?;
            Some((start, end))
        }
    }

    pub fn preview(&self) -> String {
        let mut drafts: Vec<_> = self.partial.iter().collect();
        drafts.sort_by_key(|(key, _)| *key);
        // Only collapse a mic draft while the same phrase is present in
        // simultaneous playback. Keep both underlying drafts for final ASR.
        let words = |s: &str| {
            s.split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .map(str::to_lowercase)
                .collect::<Vec<_>>()
        };
        let playback: Vec<_> = drafts
            .iter()
            .filter(|((src, _), _)| *src == 1)
            .map(|(_, text)| words(text))
            .collect();
        drafts
            .into_iter()
            .filter(|((src, _), line)| {
                if *src != 0 || playback.is_empty() {
                    return true;
                }
                let mic = words(line);
                mic.len() < 4
                    || !playback
                        .iter()
                        .any(|other| other.windows(mic.len()).any(|part| part == mic))
            })
            .filter_map(|((src, id), line)| {
                let mut row = TranscriptTurn::new(0, line.trim());
                script_guard(&mut row, &self.languages);
                let line = row.visible();
                if line.trim().is_empty() {
                    return None;
                }
                let name = if *src == 1 {
                    let voice = self
                        .draft_span(id)
                        .and_then(|(a, b)| self.voices.draft(a, b));
                    if let Some(name) = self
                        .assigned
                        .as_deref()
                        .or_else(|| voice.as_deref().and_then(|v| self.manual_voice(v)))
                        .or_else(|| self.teams_draft(line))
                        .or_else(|| voice.as_deref().and_then(|v| self.known_voice(v)))
                    {
                        name
                    } else if let Some(name) = self.candidate(self.panel_ms) {
                        return Some(format!("{} (?) · {}", name, line.trim()));
                    } else if let Some(name) = voice {
                        return Some(format!("{name} · {}", line.trim()));
                    } else {
                        LABELS[*src]
                    }
                } else {
                    LABELS[*src]
                };
                Some(format!("{} · {}", name, line.trim()))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub async fn finish_transcript(feed: &Feed, dir: &std::path::Path) -> Option<String> {
    for delay in [0, 100, 250] {
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        if feed.lock().unwrap().flush(dir).is_ok() {
            return None;
        }
    }
    let text = feed.lock().unwrap().transcript();
    let rows = feed.lock().unwrap().turns();
    Some(
        match crate::store::recover_transcript(dir, &text)
            .and_then(|name| crate::store::save_turns(dir, &rows).map(|_| name))
        {
            Ok(name) => localized_format!(
                crate::i18n::current(),
                "The transcript was locked. The full text was saved to {name}.",
                "Plik transkrypcji był zablokowany. Zapisano pełny tekst w {name}."
            ),
            Err(e) => localized_format!(
                crate::i18n::current(),
                "Could not save the full transcript or a backup. {e}",
                "Nie udało się zapisać pełnej transkrypcji ani kopii zapasowej. {e}"
            ),
        },
    )
}

pub fn local_partial(feed: &Feed, source: usize, text: &str, start: u64, end: u64, stable: usize) {
    let mut c = feed.lock().unwrap();
    c.stable[source] = stable;
    c.gemini_preview[source] = Some((start, end));
    c.partial.insert((source, String::new()), text.to_owned());
}
impl Captions {
    // A successful continuation can claim part of the preceding playback
    // clip. Keep the listener's split if it already selected that clip.
    fn claim_playback_tail(&mut self, start: u64, source: usize) -> u64 {
        if source == 1
            && let Some((previous, end)) = self.playback_tail.take()
            && previous < start
            && start < end
            && let Some(span) = self.spans.get_mut(&(previous, 1))
            && span.0 == end
        {
            // A suppressed result has no playable caption. Index just the
            // new audio for diagnostics, leaving the onset with its owner.
            if let Some(text) = self.filtered.remove(&(start, 1)) {
                self.filtered.insert((end, 1), text);
                if let Some(span) = self.spans.remove(&(start, 1)) {
                    self.spans.insert((end, 1), span);
                }
                return end;
            }
            span.0 = start;
            if self.listener_playback_end == self.offset_ms + end {
                self.listener_edges
                    .insert(self.offset_ms + start, self.offset_ms + end);
            }
        }
        start
    }
}

// Make the provisional span and its marker visible under the same lock.
pub(crate) fn local_playback_tail(
    feed: &Feed,
    dir: &std::path::Path,
    start: u64,
    end: u64,
    text: &str,
    words: Vec<crate::cohere::Word>,
) {
    let mut c = feed.lock().unwrap();
    let owner = commit_local(&mut c, dir, 1, start..end, text, true, words);
    c.playback_tail = Some((owner, end));
}

pub(crate) fn local_final(
    feed: &Feed,
    dir: &std::path::Path,
    source: usize,
    span: std::ops::Range<u64>,
    text: &str,
    ended: bool,
    words: Vec<crate::cohere::Word>,
) {
    commit_local(
        &mut feed.lock().unwrap(),
        dir,
        source,
        span,
        text,
        ended,
        words,
    );
}

fn commit_local(
    c: &mut Captions,
    dir: &std::path::Path,
    source: usize,
    span: std::ops::Range<u64>,
    text: &str,
    ended: bool,
    words: Vec<crate::cohere::Word>,
) -> u64 {
    let std::ops::Range { start, end } = span;
    if source == 1
        && let Some(cache) = &mut c.cohere_words
    {
        // Match the live aligner's rolling audio buffer, including late FIFO revisions.
        cache.retain(|&ms, _| ms >= start.saturating_sub(90_000));
        cache.remove(&start);
        if !words.is_empty() && !text.is_empty() {
            cache.insert(start, words);
        }
    }
    c.gemini_preview[source] = None;
    c.partial.remove(&(source, String::new()));
    c.stable[source] = 0;
    if text.is_empty() {
        if source == 1 {
            c.playback_tail = None;
        }
        return start;
    }
    c.spans.insert((start, source), (end, 0));
    c.insert_language(start, source, text, None);
    let start = c.claim_playback_tail(start, source);
    c.defer_turn = if ended {
        None
    } else {
        c.turns.get(&(start, source)).map(|row| row.turn_id)
    };
    c.checkpoint(dir);
    start
}
pub fn gemini_partial(feed: &Feed, source: usize, text: &str, start: u64, end: u64) {
    let mut c = feed.lock().unwrap();
    c.gemini_preview[source] = Some((start, end));
    c.partial.insert((source, String::new()), text.to_owned());
}

pub fn recover_last_preview(feed: &Feed, dir: &std::path::Path, source: usize) {
    let span = feed.lock().unwrap().gemini_preview[source];
    if let Some((start, end)) = span
        && recover_gemini_preview(feed, dir, source, start, end)
    {
        crate::diagnostics::speech(dir, "speech_recovered", source, end, true);
    }
}

pub fn unanswered(feed: &Feed, source: usize) {
    feed.lock().unwrap().health[source].gap = Some(crate::i18n::tr(
        "Gemini did not return all of the speech. The transcript may have a gap.",
        "Gemini nie zwróciło tekstu całej wypowiedzi. W transkrypcji może być luka.",
    ));
}

pub fn gemini_timestamp(c: &Captions, source: usize, mut ms: u64) -> u64 {
    while c.lines.contains_key(&(ms, source)) || source == 0 && c.mute.pending.contains_key(&ms) {
        ms += 1;
    }
    ms
}

pub fn recover_gemini_preview(
    feed: &Feed,
    dir: &std::path::Path,
    source: usize,
    start: u64,
    end: u64,
) -> bool {
    let mut c = feed.lock().unwrap();
    let start = gemini_timestamp(&c, source, start);
    c.gemini_preview[source] = None;
    c.take_doubt(start, source);
    let Some(text) = c
        .partial
        .remove(&(source, String::new()))
        .filter(|s| s.chars().any(char::is_alphanumeric))
    else {
        if source == 1 {
            c.playback_tail = None;
        }
        return false;
    };
    let key = (start, source);
    c.spans.insert(key, (end.max(start + 50), 0));
    c.commit_line(
        key,
        format!(
            "[niepotwierdzone] {}",
            text.trim().replace(['\n', '\r'], " ")
        ),
    );
    c.claim_playback_tail(start, source);
    c.revision += 1;
    c.checkpoint(dir);
    true
}

pub fn complete(
    feed: &Feed,
    dir: &std::path::Path,
    source: usize,
    ms: u64,
    text: &str,
) -> Result<()> {
    complete_with_language(feed, dir, source, ms, text, None)
}

pub fn complete_with_language(
    feed: &Feed,
    dir: &std::path::Path,
    source: usize,
    ms: u64,
    text: &str,
    language: Option<&str>,
) -> Result<()> {
    let mut c = feed.lock().unwrap();
    c.gemini_preview[source] = None;
    c.partial.remove(&(source, String::new()));
    c.take_doubt(ms, source);
    c.insert_language(ms, source, text.trim(), language);
    c.checkpoint(dir);
    Ok(())
}

#[derive(Default)]
struct Turns {
    commits: VecDeque<u64>,
    items: HashMap<String, u64>,
    early: HashMap<String, Value>,
}
impl Turns {
    fn pending(&self) -> bool {
        !self.items.is_empty() || !self.commits.is_empty()
    }
    fn event(&mut self, src: usize, v: &Value, c: &mut Captions) -> LaneResult<bool> {
        let id = v["item_id"].as_str().unwrap_or_default().to_string();
        let k = (src, id.clone());
        match v["type"].as_str() {
            Some("input_audio_buffer.committed") => {
                if let Some(ms) = self.commits.pop_front() {
                    self.items.insert(id.clone(), ms);
                    if src == 1 {
                        c.draft_starts.insert(id.clone(), ms);
                    }
                    if let Some(done) = self.early.remove(&id) {
                        return self.event(src, &done, c);
                    }
                }
            }
            Some("conversation.item.input_audio_transcription.delta") => {
                // Before commit, bind a new item once. An outstanding commit
                // makes the item ambiguous until the server supplies its ID.
                if src == 1
                    && self.commits.is_empty()
                    && !c.partial.contains_key(&k)
                    && let Some((start, _)) = c.open_remote
                {
                    c.draft_starts.entry(id).or_insert(start);
                }
                c.partial
                    .entry(k)
                    .or_default()
                    .push_str(v["delta"].as_str().unwrap_or_default());
            }
            Some("conversation.item.input_audio_transcription.completed") => {
                let Some(ms) = self.items.remove(&id) else {
                    // A final result can precede its commit acknowledgement.
                    if !self.commits.is_empty() && self.early.len() < self.commits.len() {
                        self.early.insert(id, v.clone());
                    }
                    return Ok(false);
                };
                if src == 1 {
                    c.draft_starts.remove(&id);
                }
                let draft = c.partial.remove(&k);
                let text = v["transcript"].as_str().unwrap_or_default().trim();
                if text.is_empty() {
                    c.recognition.empty[src] += 1;
                    if let Some(draft) = draft.filter(|t| t.chars().any(char::is_alphanumeric)) {
                        c.commit_line(
                            (ms, src),
                            format!(
                                "[niepotwierdzone] {}",
                                draft.trim().replace(['\n', '\r'], " ")
                            ),
                        );
                        c.recognition.recovered[src] += 1;
                        c.revision += 1;
                        return Ok(true);
                    }
                    return Ok(false);
                }
                c.insert_language(ms, src, text, v["languages"][0]["code"].as_str());
                return Ok(true);
            }
            Some("error" | "conversation.item.input_audio_transcription.failed") => {
                return Err(api_error(v));
            }
            _ => {}
        }
        Ok(false)
    }
}

// One detector per source, retained across turns. Use the quietest fifth of
// the last two seconds as a floor so normal speech cannot raise the old cutoff.
#[derive(Default)]
pub(crate) struct Detector {
    levels: VecDeque<u16>,
    weak: bool,
}

/// Packet activity for an adaptive agent using cloud transcription. Keep
/// only the detector history and timing. Transcription can be backlogged.
#[derive(Default)]
pub(crate) struct RemoteActivity {
    detector: Detector,
    processed: Option<u64>,
    voice_end: Option<u64>,
}

/// Match the local recognizer's 15 quiet packets. Silence never moves the
/// last voiced edge, and the recording clock expires a stalled input.
pub(crate) fn continuing_speech(now: u64, processed: Option<u64>, voice_end: Option<u64>) -> bool {
    processed
        .zip(voice_end)
        .is_some_and(|(through, voiced)| voiced <= through && now.max(through) - voiced < 750)
}

impl RemoteActivity {
    /// Return the raw packet decision separately from the end of speech.
    pub(crate) fn observe(&mut self, packet: &Packet, adaptive: bool) -> bool {
        if packet.source != 1 {
            return false;
        }
        if self.processed.is_some_and(|end| end != packet.ms) {
            *self = Self::default();
        }
        let speech = if adaptive {
            self.detector.speech(
                &packet.pcm,
                self.processed.is_some() && self.processed == self.voice_end,
            )
        } else {
            rms(&packet.pcm) > 115.
        };
        self.processed = Some(packet.ms + packet.pcm.len() as u64 / 24);
        if speech {
            self.voice_end = self.processed;
        }
        speech
    }
}

impl Captions {
    pub(crate) fn agent_speaking(&self, ms: u64) -> bool {
        !self.private
            && self.connected[1]
            && self.health[1].failure.is_none()
            && match &self.agent_activity {
                Some(activity) => continuing_speech(ms, activity.processed, activity.voice_end),
                // Cohere can be decoding while speech queues. Measure quiet
                // on processed packets. Its receive timeout clears this clock.
                None => self.remote_processed.is_some_and(|through| {
                    continuing_speech(through, Some(through), self.remote_speech_end)
                }),
            }
    }
}
impl Detector {
    pub(crate) fn speech(&mut self, pcm: &[i16], active: bool) -> bool {
        let rms = rms(pcm);
        let mut history: Vec<_> = self.levels.iter().copied().collect();
        let i = history.len() / 5;
        let noise = if history.len() < 5 {
            0.0
        } else {
            f64::from(*history.select_nth_unstable(i).1)
        };
        // Filtered silence is not a measurement of the room noise floor.
        if rms > 0. {
            if self.levels.len() == 40 {
                self.levels.pop_front();
            }
            self.levels.push_back(rms as u16);
        }
        let threshold = (noise * 2.5).clamp(42.0, 115.0);
        let weak = rms > threshold;
        let speech = rms > 115.0
            || (weak && self.weak)
            || (active && rms > (threshold * 0.75).max(noise * 1.35));
        self.weak = weak;
        speech
    }
}
pub fn rms(pcm: &[i16]) -> f64 {
    let power = pcm.iter().map(|&s| i64::from(s).pow(2)).sum::<i64>();
    (power as f64 / pcm.len().max(1) as f64).sqrt()
}

// Boost only the microphone copy used for recognition. Keep headroom on
// loud packets and release the limiter gradually. The local WAV is unchanged.
fn boost(pcm: &mut [i16], gain: &mut f32) {
    let peak = pcm
        .iter()
        .map(|s| s.unsigned_abs())
        .max()
        .unwrap_or(0)
        .max(1);
    let target = (27000.0 / f32::from(peak)).clamp(1.0, 4.0);
    *gain = target.min(*gain + 0.15);
    for sample in pcm {
        *sample = (f32::from(*sample) * *gain).round() as i16;
    }
}

#[derive(Default)]
struct Gate {
    voiced: u64,
    end: u64,
    detector: Option<Detector>,
    gain: f32,
    pre: VecDeque<Packet>,
    start: Option<u64>,
    silent: usize,
    frames: usize,
}
impl Gate {
    fn new(adaptive: bool) -> Self {
        Self {
            detector: adaptive.then(Detector::default),
            gain: 4.0,
            ..Self::default()
        }
    }
    fn push(&mut self, p: Packet, mic_boost: bool) -> Option<(Value, u64)> {
        let speech = match self.detector.as_mut() {
            Some(d) => d.speech(&p.pcm, self.start.is_some()),
            None => rms(&p.pcm) > 115.0,
        };
        if !mic_boost && p.source == 0 {
            self.gain = 4.0;
        }
        self.end = p.ms + p.pcm.len() as u64 / 24;
        if speech {
            self.voiced += p.pcm.len() as u64 / 24;
        }
        self.pre.push_back(p);
        if self.start.is_none() {
            if !speech {
                let keep = if self.detector.is_some() { 7 } else { 5 };
                if self.pre.len() > keep {
                    self.pre.pop_front();
                }
                return None;
            }
            self.start = self.pre.front().map(|p| p.ms);
        }
        self.silent = if speech { 0 } else { self.silent + 1 };
        self.frames += self.pre.len();
        let bytes: Vec<_> = self
            .pre
            .drain(..)
            .flat_map(|mut p| {
                if mic_boost && p.source == 0 {
                    boost(&mut p.pcm, &mut self.gain);
                }
                p.pcm.into_iter().flat_map(i16::to_le_bytes)
            })
            .collect();
        let ms = bytes.len() as u64 / 48; // PCM16, 24 kHz
        Some((
            json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(bytes)}),
            ms,
        ))
    }
    fn due(&self) -> bool {
        if self.detector.is_none() {
            return self.silent >= 12 || self.frames >= 240;
        }
        // Give short replies a little longer to join the next phrase. Prefer
        // a breath over splitting a word when a long turn approaches its cap.
        let tail = if self.frames - self.silent < 20 {
            17
        } else {
            13
        };
        self.silent >= tail || (self.frames >= 220 && self.silent >= 4) || self.frames >= 360
    }
    fn reset(&mut self) {
        self.voiced = 0;
        self.start = None;
        self.silent = 0;
        self.frames = 0;
        self.pre.clear();
        if let Some(d) = &mut self.detector {
            d.weak = false;
        }
    }
    async fn commit(
        &mut self,
        ws: &mut Socket,
        turns: &mut Turns,
        feed: &Feed,
        source: usize,
    ) -> LaneResult<()> {
        if let Some(start) = self.start.take() {
            if self.frames < 3 {
                send(ws,json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(vec![0u8;7200])})).await?;
                feed.lock().unwrap().sent_ms[source] += 150;
            }
            turns.commits.push_back(start);
            {
                let mut c = feed.lock().unwrap();
                c.spans.insert((start, source), (self.end, self.voiced));
                if source == 1 {
                    c.open_remote = None;
                }
            }
            send(ws, json!({"type":"input_audio_buffer.commit"})).await?;
            feed.lock().unwrap().recognition.commits[source] += 1;
        }
        self.reset();
        Ok(())
    }
}

async fn stream(
    mut ws: Socket,
    source: usize,
    rx: &mut mpsc::Receiver<Packet>,
    feed: &Feed,
    dir: &std::path::Path,
    mut settings: tokio::sync::watch::Receiver<Settings>,
) -> LaneResult<()> {
    let mut turns = Turns::default();
    let initial = settings.borrow().clone();
    let mut gate = Gate::new(initial.adaptive);
    let mut responsive = source == 1 && initial.delay == "minimal";
    let mut applied = (!settings.has_changed().unwrap_or(false)).then_some(initial);
    let mut closing = false;
    let mut last = Instant::now();
    let period = Duration::from_secs(20);
    let mut heartbeat = tokio::time::interval_at(last + period, period);
    let mut last_response = last;
    let mut listening = true;
    let mut pending: Option<Settings> = None;
    loop {
        if closing && !turns.pending() {
            return Ok(());
        }
        tokio::select! {
            changed=settings.changed(),if listening && !closing && pending.is_none() && gate.start.is_none()=>{
                if changed.is_err(){listening=false;continue}
                let next=settings.borrow_and_update().clone();
                let noise_changed=source==0 && applied.as_ref().is_none_or(|prev| next.noise_reduction!=prev.noise_reduction);
                let text_changed=applied.as_ref().is_none_or(|prev| next.delay!=prev.delay || next.languages!=prev.languages || next.keywords!=prev.keywords || next.polish_context!=prev.polish_context);
                if !noise_changed && !text_changed{
                    applied=Some(next);
                    continue
                }
                let mut event=session(&next,source)?;
                let audio_input=&mut event["session"]["audio"]["input"];
                let input=&mut audio_input["transcription"];
                input["languages"]=json!(next.languages);
                input["keywords"]=json!(next.keywords);
                if input.get("prompt").is_none(){input["prompt"]=json!("");}
                if noise_changed
                    && next.noise_reduction==NoiseReduction::Off
                    && applied.as_ref().is_none_or(|prev| prev.noise_reduction!=NoiseReduction::Off)
                {
                    audio_input["noise_reduction"]=Value::Null;
                }
                send(&mut ws,event).await?;
                pending=Some(next);
            }
            packet=rx.recv(),if !closing=>{
                if let Some(p)=packet{
                    last=Instant::now();
                    let mic_boost=settings.borrow().mic_boost;
                    if let Some((event,ms))=gate.push(p,mic_boost){
                        send(&mut ws,event).await?;
                        let mut c = feed.lock().unwrap();
                        c.sent_ms[source]+=ms;
                        if source == 1 {
                            c.open_remote = gate.start.map(|start| (start, gate.end));
                        }
                    }
                    // In minimal-delay mode a remote pause can close a clause.
                    // The desktop coalesces subsequent clauses for 900 ms.
                    if gate.due() || responsive && gate.silent>=6 && gate.voiced>=300 {gate.commit(&mut ws,&mut turns,feed,source).await?;}
                }else{
                    gate.commit(&mut ws,&mut turns,feed,source).await?;
                    closing=true;
                }
            }
            _=tokio::time::sleep_until(last+Duration::from_millis(650)),if gate.start.is_some()=>{
                gate.commit(&mut ws,&mut turns,feed,source).await?;
            }
            _=heartbeat.tick()=>{
                if last_response.elapsed()>Duration::from_secs(50)
                    || !matches!(timeout(Duration::from_secs(5),ws.send(Message::Ping(Default::default()))).await,Ok(Ok(()))){
                    return Err(LaneError::transient(crate::i18n::tr("Lost the connection to OpenAI.", "Utracono połączenie z OpenAI.")))
                }
            }
            msg=ws.next()=>{
                last_response=Instant::now();
                match msg{
                    Some(Ok(Message::Text(text)))=>{
                        let v:Value=serde_json::from_str(&text).map_err(|_|crate::i18n::tr("Invalid Realtime message.", "Uszkodzony komunikat Realtime."))?;
                        let mut c=feed.lock().unwrap();
                        if pending.is_some() && v["type"]=="error"{
                            pending=None;
                            c.error=Some(localized_format!(crate::i18n::current(), "Could not apply live audio or language settings. {}", "Nie zastosowano zmian ustawień dźwięku lub języka. {}",code(&v)));
                            continue
                        }
                        if (v["type"]=="session.updated" || v["type"]=="transcription_session.updated")
                            && let Some(next)=pending.take()
                        {
                            responsive=source==1 && next.delay=="minimal";
                            applied=Some(next);
                        }
                        if turns.event(source,&v,&mut c)?{
                            c.checkpoint(dir);
                        }
                    }
                    Some(Ok(Message::Close(_)))|Some(Err(_))|None=>return Err(LaneError::transient(crate::i18n::tr("Transcription session disconnected.", "Rozłączono sesję transkrypcji."))),
                    _=>{}
                }
            }
        }
    }
}

async fn reconnect<T, F: Future<Output = LaneResult<T>>>(
    mut connect_once: impl FnMut() -> F,
    stop: &mut tokio::sync::watch::Receiver<()>,
    feed: &Feed,
    source: usize,
    backoff: &mut Duration,
) -> Option<T> {
    loop {
        let delay = *backoff;
        *backoff = if delay.is_zero() {
            Duration::from_millis(500)
        } else {
            (delay * 2).min(Duration::from_secs(8))
        };
        // Stop skips backoff but lets a final connection drain queued audio.
        // The worker's shutdown deadline bounds the handshake and drain together.
        // The opening attempt is never the last one, even if Stop came before it.
        let last_attempt = !delay.is_zero()
            && tokio::select! {
                biased;
                _ = stop.changed() => true,
                _ = tokio::time::sleep(delay) => false,
            };
        let result = connect_once().await;
        let health = &mut feed.lock().unwrap().health[source];
        match result {
            Ok(next) => {
                health.failure = None;
                return Some(next);
            }
            Err(e) => {
                let retrying = e.retry && !last_attempt;
                health.failure = Some((e.message, retrying));
                if !retrying {
                    return None;
                }
            }
        }
    }
}

pub async fn run(
    mut additions: mpsc::UnboundedReceiver<Lanes>,
    incoming: Incoming,
    feed: Feed,
    dir: PathBuf,
    settings: tokio::sync::watch::Receiver<Settings>,
    teams: crate::teams::Options,
    engine: Option<crate::cohere::Engine>,
) {
    {
        let mut c = feed.lock().unwrap();
        c.languages = settings.borrow().languages.clone();
        if engine.is_some() && settings.borrow().voices && crate::voices::timed_available() {
            c.cohere_words = Some(BTreeMap::new());
            c.preload = None;
        }
    }

    let reader = (teams.names || teams.voice).then(crate::teams::watch);
    let mut checked = Instant::now();
    let mut stamp = 0u64;
    // The end of the last packet. Nothing was heard before the first one.
    let mut heard = 0u64;
    let Incoming { packets: rx, clock } = incoming;
    feed.lock().unwrap().mute.tracked = teams.voice && reader.is_some();
    let offline = crate::cohere::local(&settings.borrow().model);
    let adaptive = settings.borrow().adaptive;
    let activity = crate::whisper::Activity::default();
    let voices_enabled = settings.borrow().voices;
    let mut voices = None;
    let mut senders = [None, None];
    let (shutdown, stopping) = tokio::sync::watch::channel(());
    let mut jobs = tokio::task::JoinSet::new();
    'receive: loop {
        while let Ok(lanes) = additions.try_recv() {
            for (i, lane) in lanes {
                // Audio queues here in order while a model loads, a session
                // connects or reconnects.
                let (tx, mut packets) = mpsc::channel(LANE_PACKETS);
                senders[i] = Some(tx);
                let (f, dir, mut s) = (feed.clone(), dir.clone(), settings.clone());
                let activity = activity.clone();
                let engine = engine.clone();
                let mut stop = stopping.clone();
                jobs.spawn(async move {
                    if let Lane::Remote(dial, since) = lane {
                        let gemini = s.borrow().model.starts_with("gemini-");
                        let mut delay = Duration::ZERO;
                        let first = reconnect(
                            || dial(s.borrow_and_update().clone(), i),
                            &mut stop,
                            &f,
                            i,
                            &mut delay,
                        )
                        .await;
                        crate::diagnostics::recognizer(
                            &dir,
                            Some(i),
                            since,
                            first.is_some(),
                            false,
                        );
                        f.lock().unwrap().starting[i] = false;
                        let mut session = first;
                        delay = Duration::from_millis(500);
                        let mut final_attempt = packets.is_closed();
                        while let Some(ws) = session.take() {
                            let started = Instant::now();
                            let result = if gemini {
                                let s = s.clone();
                                crate::gemini::stream(ws, i, &mut packets, &f, &dir, s, &dial).await
                            } else {
                                stream(ws, i, &mut packets, &f, &dir, s.clone()).await
                            };
                            let Err(e) = result else { break };
                            let (interim, span) = {
                                let c = f.lock().unwrap();
                                (
                                    c.partial.iter().any(|((source, _), line)| {
                                        *source == i && !line.trim().is_empty()
                                    }),
                                    c.gemini_preview[i],
                                )
                            };
                            crate::diagnostics::connection(
                                &dir,
                                i,
                                false,
                                started.elapsed(),
                                interim,
                            );
                            // Preserve the last preview on any Gemini failure, including
                            // failed boundary sends. Record the disconnect before consuming it.
                            if let Some((start, end)) = span
                                && recover_gemini_preview(&f, &dir, i, start, end)
                            {
                                crate::diagnostics::speech(&dir, "speech_recovered", i, end, true);
                            }
                            {
                                let mut c = f.lock().unwrap();
                                c.partial.retain(|(source, _), _| *source != i);
                                if i == 1 {
                                    c.draft_starts.clear();
                                    c.open_remote = None;
                                }
                            }
                            let last = !e.retry
                                || final_attempt
                                || (packets.is_closed() && packets.is_empty());
                            f.lock().unwrap().health[i].failure = Some((e.message, !last));
                            if last {
                                break;
                            }
                            if started.elapsed() > Duration::from_secs(30) {
                                delay = Duration::from_millis(500);
                            }
                            let Some(next) = reconnect(
                                || dial(s.borrow_and_update().clone(), i),
                                &mut stop,
                                &f,
                                i,
                                &mut delay,
                            )
                            .await
                            else {
                                break;
                            };
                            final_attempt = packets.is_closed();
                            session = Some(next);
                            crate::diagnostics::connection(&dir, i, true, started.elapsed(), false);
                            f.lock().unwrap().health[i].gap = Some(crate::i18n::tr(
                                "Reconnected. The transcript may have a gap.",
                                "Połączono ponownie. W zapisie może być przerwa.",
                            ));
                        }
                    } else if let Some(engine) = engine {
                        let adaptive = s.borrow().adaptive;
                        if let Err(e) =
                            crate::cohere::stream(i, &mut packets, &f, &dir, engine, adaptive).await
                        {
                            f.lock().unwrap().error = Some(e);
                        }
                    } else if let Err(e) =
                        crate::whisper::stream(i, &mut packets, &f, &dir, s, activity).await
                    {
                        f.lock().unwrap().error = Some(e);
                    }
                    let mut c = f.lock().unwrap();
                    c.connected[i] = false;
                    c.starting[i] = false;
                });
            }
        }
        if let Some(reader) = &reader
            && checked.elapsed() >= Duration::from_millis(300)
        {
            checked = Instant::now();
            let rows = if teams.names {
                reader.snapshot()
            } else {
                vec![]
            };
            let mut c = feed.lock().unwrap();
            let mut updated = false;
            if teams.voice {
                for reading in reader.readings() {
                    updated |= c.read_mute(reading, &clock);
                }
            }
            if c.panel_update(rows, stamp) || updated {
                c.checkpoint(&dir);
            }
        }
        loop {
            match rx.try_recv() {
                Ok(p) => {
                    stamp = p.ms;
                    heard = heard.max(p.ms + p.pcm.len() as u64 / 24);
                    if p.source == 0 && rms(&p.pcm) > 115. {
                        let mut c = feed.lock().unwrap();
                        if c.mute.state != Some(true) {
                            c.last_mic_ms = Some(stamp);
                        }
                    }
                    if offline {
                        activity.observe(&p);
                    } else if p.source == 1
                        && let Some(activity) = &mut feed.lock().unwrap().agent_activity
                    {
                        activity.observe(&p, adaptive);
                    }
                    if voices_enabled && p.source == 1 {
                        voices
                            .get_or_insert_with(|| {
                                crate::voices::Worker::start(
                                    &feed,
                                    &dir,
                                    !settings.borrow().model.starts_with("gemini"),
                                )
                            })
                            .offer(&p);
                    }
                    let source = p.source;
                    if let Some(tx) = &senders[source]
                        && let Err(mpsc::error::TrySendError::Full(_)) = tx.try_send(p)
                    {
                        feed.lock().unwrap().health[source].gap = Some(if offline {
                            crate::i18n::tr(
                                "Transcription could not keep up. The transcript may have a gap.",
                                "Transkrypcja nie nadążała. W tekście może być luka.",
                            )
                        } else {
                            crate::i18n::tr(
                                "Slow connection. The transcript may have a gap.",
                                "Sieć nie nadążała. W transkrypcji może być luka.",
                            )
                        });
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break 'receive,
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The live aligner shuts down at Stop. Flush queued audio without requesting
    // extra word times. The offline pass works from the final saved wording.
    feed.lock().unwrap().cohere_words = None;
    drop(shutdown);
    drop(senders);
    // Teams is read about once a second. Wait for a reading that covers the end.
    // One that began before Stop can still finish first and show a mute.
    clock.fill(heard);
    let finish_mute = async {
        let limit = std::time::Instant::now() + Duration::from_secs(2);
        if let Some(reader) = reader.as_ref().filter(|_| teams.voice) {
            let mut covered = false;
            while !covered && std::time::Instant::now() < limit {
                for reading in reader.readings() {
                    let mut c = feed.lock().unwrap();
                    if c.read_mute(reading, &clock) {
                        c.checkpoint(&dir);
                    }
                    covered |=
                        matches!(reading, Reading::Taken { read, .. } if clock.at(read) >= heard);
                }
                if !covered {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        }
        let mut c = feed.lock().unwrap();
        if c.finish_mute(heard) {
            c.checkpoint(&dir);
        }
    };
    let finish_voices = async {
        if let Some(worker) = voices {
            worker.finish(&feed, &dir).await;
        }
    };
    // A local model may still be loading. A remote lane may still be connecting.
    let limit = Duration::from_secs(if offline { 60 } else { 15 });
    tokio::join!(drain(jobs, limit, &feed), finish_voices, finish_mute);
}

// Let the lanes read what was recorded before Stop, within a limit. Lanes that
// miss it are dropped here even if the speaker worker is still busy.
async fn drain(mut jobs: tokio::task::JoinSet<()>, limit: Duration, feed: &Feed) {
    let finished = timeout(limit, async {
        while let Some(result) = jobs.join_next().await {
            if result.is_err() {
                feed.lock().unwrap().unfinished(crate::i18n::tr(
                    "Transcription interrupted.",
                    "Przerwano transkrypcję.",
                ));
            }
        }
    })
    .await;
    jobs.shutdown().await;
    if finished.is_err() {
        feed.lock().unwrap().unfinished(crate::i18n::tr(
            "The end of the transcript was not received.",
            "Nie otrzymano końcówki transkrypcji.",
        ));
    }
}

// Forward packets immediately. Keep only complete short commands for the
// optional isolated second reading, never a truncated prefix of a long hold.
pub async fn dictate(
    mut audio: crate::audio::PrivateAudio,
    settings: Settings,
    feed: &Feed,
    engine: Option<crate::cohere::Engine>,
    retain: bool,
) -> (Result<String>, Option<Vec<i16>>) {
    if !retain {
        return (recognize(audio, settings, feed, engine).await, None);
    }
    let (tx, packets) = tokio::sync::mpsc::channel(240);
    let stream = crate::audio::PrivateAudio {
        packets,
        incomplete: audio.incomplete.clone(),
    };
    let forward = async {
        let mut clip = Some(Vec::new());
        while let Some(packet) = audio.packets.recv().await {
            if let Some(pcm) = &mut clip {
                if pcm.len() + packet.pcm.len() <= 24_000 * 30 {
                    pcm.extend_from_slice(&packet.pcm);
                } else {
                    clip = None;
                }
            }
            let _ = tx.send(packet).await;
        }
        drop(tx);
        clip.filter(|pcm| {
            !pcm.is_empty() && !audio.incomplete.load(std::sync::atomic::Ordering::Relaxed)
        })
    };
    tokio::join!(recognize(stream, settings, feed, engine), forward)
}

async fn recognize(
    mut audio: crate::audio::PrivateAudio,
    settings: Settings,
    feed: &Feed,
    engine: Option<crate::cohere::Engine>,
) -> Result<String> {
    {
        let mut f = feed.lock().unwrap();
        f.private = true;
        f.languages.clone_from(&settings.languages);
    }
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let (_, updates) = tokio::sync::watch::channel(settings.clone());
    let rx = &mut audio.packets;
    if settings.model == crate::cohere::ID {
        crate::cohere::stream(
            0,
            rx,
            feed,
            temp.path(),
            engine.ok_or_else(crate::cohere::failed)?,
            settings.adaptive,
        )
        .await?;
    } else if settings.model == "whisper" {
        crate::whisper::stream(0, rx, feed, temp.path(), updates, Default::default()).await?;
    } else {
        let ws = connect(&settings, 0).await.map_err(|e| e.message)?;
        if settings.model.starts_with("gemini-") {
            crate::gemini::stream(ws, 0, rx, feed, temp.path(), updates, &direct()).await
        } else {
            stream(ws, 0, rx, feed, temp.path(), updates).await
        }
        .map_err(|e| e.message)?;
    }
    let f = feed.lock().unwrap();
    if audio.incomplete.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(crate::i18n::tr(
            "Voice input was interrupted.",
            "Przerwano wprowadzanie głosowe.",
        )
        .into());
    }
    let text = f.lines.values().cloned().collect::<Vec<_>>().join(" ");
    if text.trim().is_empty() {
        return Err(crate::i18n::tr("No speech detected.", "Nie wykryto mowy.").into());
    }
    Ok(text)
}

pub async fn replay(settings: &Settings, pcm: &[i16], sent: &mut u64) -> Result<String> {
    try_replay(settings, pcm, sent).await.map_err(|e| e.message)
}

pub async fn try_replay(settings: &Settings, pcm: &[i16], sent: &mut u64) -> LaneResult<String> {
    let mut ws = connect(settings, 1).await?;
    timeout(Duration::from_secs(30), replay_clip(&mut ws, pcm, sent))
        .await
        .map_err(|_| {
            LaneError::transient(crate::i18n::tr(
                "Transcript repair timed out.",
                "Upłynął czas oczekiwania na korektę.",
            ))
        })?
}

async fn replay_clip(ws: &mut Socket, pcm: &[i16], sent: &mut u64) -> LaneResult<String> {
    let audio: Vec<_> = pcm.iter().flat_map(|x| x.to_le_bytes()).collect();
    send(
        ws,
        json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(audio)}),
    )
    .await?;
    *sent = pcm.len() as u64 / 24;
    send(ws, json!({"type":"input_audio_buffer.commit"})).await?;
    while let Some(Ok(msg)) = ws.next().await {
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(&t).map_err(|_| {
                crate::i18n::tr("Invalid response from OpenAI.", "Błędna odpowiedź OpenAI.")
            })?;
            match v["type"].as_str() {
                Some("conversation.item.input_audio_transcription.completed") => {
                    return Ok(v["transcript"].as_str().unwrap_or_default().trim().into());
                }
                Some("error" | "conversation.item.input_audio_transcription.failed") => {
                    return Err(api_error(&v));
                }
                _ => {}
            }
        }
    }
    Err(LaneError::transient(crate::i18n::tr(
        "Transcript repair interrupted.",
        "Przerwano korektę transkrypcji.",
    )))
}
