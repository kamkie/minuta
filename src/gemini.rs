//! Gemini streaming transcription. See https://aistudio.google.com/docs/live-api/live-transcribe
use crate::{
    audio::Packet,
    live::{self, Feed, LaneError, LaneResult, Settings, Socket},
    store::Result,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{collections::VecDeque, path::Path, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, sleep_until, timeout},
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Error, Message, client::IntoClientRequest, http::HeaderValue},
};

const ENDPOINT: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
fn lost() -> &'static str {
    crate::i18n::tr(
        "Lost the connection to Gemini Live.",
        "Utracono połączenie z Gemini Live.",
    )
}
const END: &str = r#"{"realtimeInput":{"audioStreamEnd":true}}"#;

fn setup(s: &Settings) -> Result<Value> {
    if !s.model.starts_with("gemini-") || !live::speech_model(&s.model) {
        return Err(crate::i18n::tr(
            "Unsupported Gemini Live model.",
            "Nieobsługiwany model Gemini Live.",
        )
        .into());
    }
    if s.keywords.len() > 1000 {
        return Err(crate::i18n::tr(
            "Gemini vocabulary supports up to 1,000 terms.",
            "Słownik Gemini może zawierać do 1000 pojęć.",
        )
        .into());
    }
    // Language hints use regional BCP-47 tags. Unknown locales are left to
    // automatic detection instead of breaking a running session.
    const TAGS: &str = "af-ZA am-ET ar-EG hy-AM az-AZ be-BY bn-BD bs-BA bg-BG my-MM ca-ES km-KH hr-HR cs-CZ da-DK nl-NL en-US et-EE fa-IR fi-FI fr-FR gl-ES ka-GE de-DE el-GR gu-IN he-IL hi-IN hu-HU is-IS id-ID it-IT ja-JP kn-IN kk-KZ ko-KR lv-LV lt-LT mk-MK ms-MY ml-IN mt-MT mr-IN mn-MN ne-NP pl-PL pt-PT pa-IN ro-RO ru-RU sr-RS sk-SK sl-SI es-419 sw-KE sv-SE te-IN th-TH tr-TR uk-UA uz-UZ vi-VN";
    let languages: Vec<_> = s
        .languages
        .iter()
        .filter_map(|lang| match lang.as_str() {
            "no" => Some("nb-NO"),
            "zh" | "zh-cn" => Some("cmn-Hans-CN"),
            "yue" | "zh-hk" => Some("yue-Hant-HK"),
            other if other.contains('-') => Some(other),
            other => TAGS
                .split_whitespace()
                .find(|t| t.split('-').next() == Some(other)),
        })
        .collect();
    // VERBATIM returns one final segment per utterance. SMART rewrites past turns.
    Ok(json!({"setup": {
        "model": format!("models/{}", s.model),
        "generationConfig": {"responseModalities": ["TEXT"]},
        "inputAudioTranscription": {
            "mode": "VERBATIM", "languageCodes": languages, "customVocabulary": s.keywords
        }
    }}))
}

async fn send(ws: &mut Socket, message: Message) -> LaneResult<()> {
    timeout(Duration::from_secs(5), ws.send(message))
        .await
        .map_err(|_| LaneError::transient(lost()))?
        .map_err(|_| LaneError::transient(lost()))
}

// Google sends JSON in both text and binary WebSocket frames.
fn parse(frame: Option<std::result::Result<Message, Error>>) -> LaneResult<Option<Value>> {
    let msg = match frame {
        Some(Ok(msg @ (Message::Text(_) | Message::Binary(_)))) => msg,
        Some(Ok(Message::Close(Some(frame)))) if matches!(u16::from(frame.code), 1007 | 1008) => {
            return Err(localized_format!(
                crate::i18n::current(),
                "Gemini Live • WS {}. Check the key and settings.",
                "Gemini Live • WS {}. Sprawdź klucz i ustawienia.",
                frame.code
            )
            .into());
        }
        Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
            return Err(LaneError::transient(lost()));
        }
        _ => return Ok(None),
    };
    let v: Value = serde_json::from_slice(&msg.into_data()).map_err(|_| {
        crate::i18n::tr(
            "Invalid Gemini Live message.",
            "Uszkodzony komunikat Gemini Live.",
        )
    })?;
    if let Some(err) = v.get("error") {
        let code = err["code"].as_u64().unwrap_or_default();
        return Err(LaneError::http(
            code as u16,
            localized_format!(
                crate::i18n::current(),
                "Gemini Live • API error {code}",
                "Gemini Live • błąd API {code}"
            ),
        ));
    }
    Ok(Some(v))
}

fn api_key(s: &Settings) -> Result<HeaderValue> {
    let mut key =
        HeaderValue::from_str(live::provider_key("gemini", &s.account)?.trim()).map_err(|_| {
            crate::i18n::tr("Invalid Gemini key format.", "Błędny format klucza Gemini.")
        })?;
    key.set_sensitive(true);
    Ok(key)
}

pub fn check(s: &Settings) -> Result<()> {
    setup(s)?;
    api_key(s).map(|_| ())
}

pub async fn connect(s: &Settings) -> LaneResult<Socket> {
    let config = setup(s)?;
    let mut req = ENDPOINT
        .into_client_request()
        .map_err(|_| crate::i18n::tr("Invalid Gemini address.", "Błąd adresu Gemini."))?;
    req.headers_mut().insert("x-goog-api-key", api_key(s)?);
    timeout(Duration::from_secs(15), async {
        let (mut ws, _) = connect_async(req).await.map_err(|err| match err {
            Error::Http(r) => LaneError::http(
                r.status().as_u16(),
                format!("Gemini Live • HTTP {}", r.status()),
            ),
            _ => LaneError::transient(crate::i18n::tr(
                "Could not connect to Gemini Live.",
                "Nie udało się połączyć z Gemini Live.",
            )),
        })?;
        send(&mut ws, Message::text(config.to_string())).await?;
        loop {
            if let Some(event) = parse(ws.next().await)?
                && event.get("setupComplete").is_some()
            {
                return Ok(ws);
            }
        }
    })
    .await
    .map_err(|_| {
        LaneError::transient(crate::i18n::tr(
            "Gemini Live is not responding.",
            "Gemini Live nie odpowiada.",
        ))
    })?
}

// Late answers arrive this long after a provider had time to hear the audio.
const GRACE: Duration = Duration::from_secs(2);
// A shorter sound is a click. It rarely gets an answer, but it can be a word.
const CLICK_FRAMES: usize = 2;
// One second of queued speech without an answer is worth a warning.
const GAP_FRAMES: usize = 20;

// How long faint sound waits for the mute sample that covers it. Teams is read
// every 700 ms, and a reading takes a while.
const HOLD_MS: u64 = 1500;
// This much of the quiet after a phrase is sent with it, for soft endings.
const TAIL_FRAMES: usize = 3;
// Quiet after a phrase that ends its turn.
const PAUSE_FRAMES: usize = 8;
// Sounds closer together than this count as one range.
const JOIN_MS: u64 = 500;
const MAX_RANGES: usize = 32;

/// A packet that has not been sent. Speech never waits, but faint sound does
/// until it is known on which side of a mute it belongs.
struct Held {
    packet: Packet,
    voiced: bool,
    at: Instant,
}

fn audible(p: &Packet) -> bool {
    p.pcm.iter().any(|&s| s != 0)
}

/// One stretch of speech without an answer, on the recording clock. Answers carry
/// no offsets, and queued audio is sent much faster than it was spoken. The packet
/// read last can therefore be far ahead of the words being answered.
struct Turn {
    start: u64,
    end: u64,
    voiced: usize,
    /// Set once the stretch is complete. No answer is expected afterwards.
    expires: Option<Instant>,
    /// Sent faster than spoken.
    queued: bool,
}

#[derive(Default)]
struct Audio {
    bytes: Vec<u8>,
    active: bool,
    latest: u64,
    // Oldest first. Only the last one can still grow, while turn_frames > 0.
    turns: VecDeque<Turn>,
    // Latest expiry of the turns that were answered or given up.
    closed: Option<Instant>,
    // All microphone audio sent in this session except digital silence, however
    // faint. A late or additional answer may be about any of it, and neither the
    // speech detector nor a delay rules that out.
    sent: Vec<(u64, u64)>,
    // Sound below the speech threshold was sent. It can still get an answer.
    faint: bool,
    // Where the audio began that the provider has not caught up with.
    since: u64,
    // The microphone was muted or unmuted since the first sound was sent.
    mute_changed: bool,
    // Voiced frames of queued speech given up without an answer.
    missed: usize,
    // The oldest pending turn has a preview and awaits its final.
    answering: bool,
    // End of the last answered turn while queued audio is still being worked off.
    tail: Option<(u64, Instant)>,
    // When a provider working at speaking speed has heard the queued audio. It
    // takes live audio in passing. Otherwise it would never catch up.
    heard: Option<Instant>,
    pushed: Option<Instant>,
    interim: bool,
    finalized: bool,
    quiet_frames: usize,
    turn_frames: usize,
    final_grace_frames: usize,
    detector: live::Detector,
    refresh_after: Option<Instant>,
    #[cfg(test)]
    ahead: Duration,
}

impl Audio {
    fn now(&self) -> Instant {
        #[cfg(test)]
        return Instant::now() + self.ahead;
        #[cfg(not(test))]
        Instant::now()
    }

    fn hints_changed(&mut self, now: Instant) {
        // The watch channel holds the latest vocabulary throughout the drain.
        self.refresh_after = Some(now + Duration::from_secs(1));
    }

    fn renew_at(&self, limit: Instant, stopping: bool) -> Instant {
        // A quiet loopback still sends 50 ms packets. Accept 600 ms of low
        // energy, an actual pause, or the boundary before the next utterance.
        let boundary = !self.active || self.quiet_frames >= 12 || self.finalized;
        if self.mute_changed && !stopping && (boundary || self.turn_frames == 0) {
            return Instant::now();
        }
        if stopping || !boundary {
            return limit;
        }
        if self.interim {
            return limit;
        }
        self.refresh_after.unwrap_or(limit).min(limit)
    }

    /// Whether the next packet can be sent.
    fn ready(&self, queue: &VecDeque<Held>, feed: &Feed, stopping: bool) -> bool {
        let (Some(first), Some(last)) = (queue.front(), queue.back()) else {
            return false;
        };
        let p = &first.packet;
        let speech = queue.iter().any(|h| h.voiced);
        // A preview alone also opens a turn, but its sound is still faint.
        let detected = self.turns.back().is_some_and(|t| t.voiced > 0);
        if p.source == 0 && !stopping && !speech && audible(p) && self.owed() {
            // Noise from the moment a mute changed can join this session once
            // its speech is answered. That saves a session of its own.
            let c = feed.lock().unwrap();
            let divides = |owed| c.mute.divides(&self.sent, p.ms, p.ms + 50, owed);
            if divides(true) && !divides(false) {
                return false;
            }
        }
        p.source != 0
            || stopping
            || self.turn_frames > 0 && self.quiet_frames < TAIL_FRAMES && detected
            || !audible(p)
            || speech
            || last.packet.ms.saturating_sub(p.ms) >= HOLD_MS
            || first.at.elapsed() >= Duration::from_millis(HOLD_MS)
            || feed.lock().unwrap().mute.settled(p.ms + 50)
    }

    /// Whether a phrase has ended while the quiet after it still waits.
    fn paused(&self, queue: &VecDeque<Held>) -> bool {
        self.turn_frames > 0
            && !queue.iter().any(|h| h.voiced)
            && self.quiet_frames + queue.len() >= PAUSE_FRAMES
    }

    fn hears(&mut self, p: &Packet) -> bool {
        self.detector.speech(&p.pcm, self.turn_frames > 0)
    }

    #[cfg(test)]
    fn push(&mut self, p: Packet) {
        let voiced = self.hears(&p);
        let at = self.now();
        self.take(p, voiced, at);
    }

    /// Send a packet that arrived at this time.
    fn take(&mut self, p: Packet, voiced: bool, at: Instant) {
        self.active = true;
        self.finalized = false;
        self.final_grace_frames = self.final_grace_frames.saturating_sub(1);
        self.quiet_frames = if voiced { 0 } else { self.quiet_frames + 1 };
        let length = p.pcm.len() as u64 / 24;
        let now = self.now();
        if !self.behind(now) {
            let lag = self.heard.map_or(Duration::ZERO, |t| t - now);
            self.since = p.ms.saturating_sub(lag.as_millis() as u64);
        }
        let length_ms = Duration::from_millis(length);
        let live = self.pushed.is_none_or(|t| at - t >= length_ms / 2);
        self.pushed = Some(at);
        self.heard = Some(match self.heard {
            Some(t) if live => t.max(now + length_ms),
            Some(t) => t.max(now) + length_ms,
            None => now + length_ms,
        });
        if voiced || self.turn_frames > 0 {
            if self.turn_frames == 0 {
                self.close();
                self.settle(now);
                self.turns.push_back(Turn {
                    start: p.ms,
                    end: p.ms + length,
                    voiced: 0,
                    expires: None,
                    queued: false,
                });
            }
            self.turn_frames += 1;
        }
        if p.source == 0 && audible(&p) {
            self.faint |= self.turn_frames == 0;
            self.expose(p.ms, p.ms + length);
        }
        if voiced && let Some(turn) = self.turns.back_mut() {
            turn.end = p.ms + length;
            turn.voiced += 1;
        }
        if self.behind(now) {
            let since = self.since;
            for turn in self.turns.iter_mut().filter(|t| t.end > since) {
                turn.queued = true;
            }
        }
        self.latest = self.latest.max(p.ms);
        // Integrate over 1.5 source samples per output sample. Each 50 ms
        // packet contains 1200 mono samples, so phase aligns at both ends.
        for chunk in p.pcm.as_chunks::<3>().0 {
            let (a, b, c) = (
                i32::from(chunk[0]),
                i32::from(chunk[1]),
                i32::from(chunk[2]),
            );
            for value in [2 * a + b, b + 2 * c] {
                self.bytes
                    .extend_from_slice(&((value / 3) as i16).to_le_bytes());
            }
        }
    }

    // Joining two ranges only adds possible sources, so the list stays short.
    fn expose(&mut self, start: u64, end: u64) {
        match self.sent.last_mut() {
            Some(last) if start <= last.1 + JOIN_MS => last.1 = last.1.max(end),
            _ => self.sent.push((start, end)),
        }
        if self.sent.len() > MAX_RANGES {
            let gap = |i: &usize| self.sent[i + 1].0 - self.sent[*i].1;
            if let Some(i) = (0..MAX_RANGES).min_by_key(gap) {
                self.sent[i].1 = self.sent.remove(i + 1).1;
            }
        }
    }

    /// Whether an answer to detected speech can still be expected.
    fn owed(&self) -> bool {
        let now = self.now();
        let waits = |t: &Turn| t.expires.is_none_or(|expires| expires > now);
        self.turns.iter().any(waits) || self.closed > Some(now)
    }

    // Gemini never says which audio it answers. Only a new session keeps muted
    // and ordinary speech apart, whatever it answers and however late.
    fn follow_mute(&mut self, feed: &Feed, ms: u64) {
        let owed = self.owed();
        let c = feed.lock().unwrap();
        self.mute_changed = c.mute.divides(&self.sent, ms, ms + 50, owed);
    }

    fn close(&mut self) {
        let expires = self.heard.unwrap_or_else(|| self.now()) + GRACE;
        if let Some(turn) = self.turns.back_mut() {
            turn.expires.get_or_insert(expires);
        }
    }

    /// Whether the provider may still be busy with audio that waited in the queue.
    fn behind(&self, now: Instant) -> bool {
        self.heard
            .is_some_and(|t| t > now + Duration::from_millis(500))
    }

    /// Skip turns that will not be answered.
    fn settle(&mut self, now: Instant) {
        while !self.answering
            && let Some(turn) = self.turns.front()
            && let Some(expires) = turn.expires
        {
            let click = turn.voiced <= CLICK_FRAMES;
            if now < expires && !(click && self.turns.len() > 1) {
                break;
            }
            if turn.queued && !click {
                self.missed += turn.voiced;
            }
            self.closed = self.closed.max(Some(expires));
            self.turns.pop_front();
        }
    }

    /// Everything the next answer may contain. Only the end of the session rules
    /// anything out.
    fn doubt(&self) -> Option<live::Doubt> {
        (!self.sent.is_empty()).then(|| self.sent.clone().into())
    }

    /// Where an answer without detected speech belongs. Digital silence has no words.
    fn last_heard(&self) -> (u64, u64) {
        let start = self.sent.last().map(|r| r.1.saturating_sub(50));
        let start = start.map_or(self.latest, |ms| ms.min(self.latest));
        (start, start + 50)
    }

    /// Locate the next answer.
    fn answered(&mut self, now: Instant) -> Option<(u64, u64)> {
        self.settle(now);
        if let Some(turn) = self.turns.front() {
            // An open turn is answered up to the audio sent so far.
            let end = turn.expires.map_or(self.latest + 50, |_| turn.end);
            return Some((turn.start, end));
        }
        // The provider split a finished turn into several answers.
        self.tail
            .filter(|&(_, until)| now < until)
            .map(|(end, _)| (end.saturating_sub(50), end))
    }

    // Hybrid VAD. Keep the server's automatic speech detection and request a
    // final at a pause. For continuous audio prefer a short dip after 10 s,
    // then flush at 15 s even with music or a speaker who never pauses.
    fn boundary(&self) -> Option<&'static str> {
        if self.turn_frames == 0 {
            return None;
        }
        if self.quiet_frames >= PAUSE_FRAMES || (self.turn_frames >= 200 && self.quiet_frames >= 2)
        {
            Some("speech_pause")
        } else if self.turn_frames >= 300 {
            Some("speech_limit")
        } else {
            None
        }
    }

    async fn flush(&mut self, ws: &mut Socket, feed: &Feed, source: usize) -> LaneResult<()> {
        if !self.bytes.is_empty() {
            let input = json!({"realtimeInput":{"audio":{
                "mimeType":"audio/pcm;rate=16000", "data":STANDARD.encode(&self.bytes)
            }}});
            send(ws, Message::text(input.to_string())).await?;
            feed.lock().unwrap().sent_ms[source] += self.bytes.len() as u64 / 32; // PCM16, 16 kHz
            self.bytes.clear();
        }
        Ok(())
    }

    async fn end(&mut self, ws: &mut Socket, feed: &Feed, source: usize) -> LaneResult<()> {
        if self.active {
            self.flush(ws, feed, source).await?;
            send(ws, Message::text(END)).await?;
            // Allow two seconds for late interims. Noise-only turns may never get a final.
            self.final_grace_frames = if self.turn_frames > 0 || self.interim {
                40
            } else {
                0
            };
            self.pause();
        }
        Ok(())
    }

    fn pause(&mut self) {
        self.active = false;
        self.turn_frames = 0;
        self.close();
    }

    fn receive(&mut self, v: &Value, feed: &Feed, dir: &Path, source: usize) -> LaneResult<()> {
        let content = &v["serverContent"];
        let now = self.now();
        // Live transcripts lack timestamp offsets. Anchor each segment to the
        // oldest unanswered speech, excluding recording pauses.
        if let Some(text) = content["interimInputTranscription"]["text"].as_str() {
            self.interim = !text.trim().is_empty();
            let mut span = self.answered(now);
            if self.interim && span.is_none() {
                // The provider heard speech below the local threshold.
                let open = self.final_grace_frames == 0 && self.turn_frames == 0 && self.active;
                if open {
                    self.turn_frames = 1;
                    self.quiet_frames = 0;
                }
                let (start, end) = self.last_heard();
                self.turns.push_back(Turn {
                    start,
                    end,
                    voiced: 0,
                    expires: (!open).then_some(now + GRACE),
                    queued: self.behind(now),
                });
                span = self.answered(now);
            }
            self.answering |= self.interim && !self.turns.is_empty();
            self.finalized = false;
            let (start, end) = span.unwrap_or_else(|| self.last_heard());
            if source == 0 {
                feed.lock().unwrap().gemini_doubt = self.doubt();
            }
            live::gemini_partial(feed, source, text, start, end);
        }
        if let Some(final_text) = content.get("inputTranscription") {
            let text = final_text["text"].as_str().unwrap_or_default();
            let found = self.answered(now);
            let (start, end) = found.unwrap_or_else(|| self.last_heard());
            if found.is_none() && !text.trim().is_empty() {
                // The provider heard speech below the local threshold.
                self.turns.push_back(Turn {
                    start,
                    end,
                    voiced: 0,
                    expires: Some(now + GRACE),
                    queued: self.behind(now),
                });
            }
            let ms = live::gemini_timestamp(&feed.lock().unwrap(), source, start);
            if source == 0 {
                feed.lock().unwrap().gemini_doubt = self.doubt();
            }
            let end = end.max(ms + 50);
            self.answering = false;
            let mut unheard = 0;
            let behind = self.behind(now);
            if let Some(turn) = self.turns.pop_front() {
                self.tail = turn
                    .expires
                    .filter(|_| behind)
                    .map(|until| (turn.end, until));
                if turn.expires.is_none() {
                    // Any speech that follows is a turn of its own.
                    self.turn_frames = 0;
                }
                let expires = turn.expires.unwrap_or(now + GRACE);
                self.closed = self.closed.max(Some(expires));
                if turn.queued && turn.voiced > CLICK_FRAMES {
                    unheard = turn.voiced;
                }
            }
            // Buffered finals may arrive together while capture is paused.
            // Each source needs distinct millisecond keys in the shared feed.
            self.latest = self.latest.max(ms.saturating_add(1));
            feed.lock().unwrap().spans.insert((ms, source), (end, 0));
            self.interim = false;
            self.final_grace_frames = 0;
            self.finalized = self.turn_frames == 0;
            if text.trim().is_empty() && live::recover_gemini_preview(feed, dir, source, ms, end) {
                crate::diagnostics::speech(dir, "speech_recovered", source, self.latest, true);
                return Ok(());
            }
            if text.trim().is_empty() {
                self.missed += unheard;
            }
            crate::diagnostics::speech(
                dir,
                if text.trim().is_empty() {
                    "speech_empty"
                } else {
                    "speech_final"
                },
                source,
                self.latest,
                false,
            );
            live::complete_with_language(
                feed,
                dir,
                source,
                ms,
                text,
                final_text["languageCode"].as_str(),
            )?;
        }
        Ok(())
    }
}

// There is no end-of-stream acknowledgement for silence. Allow a quiet
// interval after the last result, and wait longer for outstanding previews.
async fn drain(
    ws: &mut Socket,
    audio: &mut Audio,
    feed: &Feed,
    dir: &Path,
    source: usize,
    stopped: bool,
) -> LaneResult<()> {
    audio.end(ws, feed, source).await?;
    let now = audio.now();
    let mut quiet = now + Duration::from_secs(2);
    let spoken = audio.turns.iter().any(|t| t.voiced > CLICK_FRAMES);
    if audio.mute_changed && !stopped && !audio.faint && !spoken {
        // Do not hold up what is said next. All sound has been answered.
        let heard = audio.turns.iter().filter_map(|t| t.expires).max();
        quiet = quiet.min(heard.max(audio.closed).unwrap_or(now).max(now));
    }
    // Queued audio may have been sent moments ago. Give its answers more time,
    // within the limit after Stop.
    let last = audio.turns.iter().filter_map(|t| t.expires).max();
    let mut last = last.unwrap_or(now);
    // Speech can also be too faint to have been detected.
    let faint = stopped && audio.faint && audio.behind(now);
    if faint {
        last = last.max(audio.heard.unwrap_or(now) + GRACE);
    }
    let deadline = (now + Duration::from_secs(6)).max(last.min(now + Duration::from_secs(12)));
    loop {
        let owed = faint
            || audio
                .turns
                .iter()
                .any(|t| t.queued && t.voiced > CLICK_FRAMES);
        let until = if audio.interim {
            deadline
        } else if owed {
            quiet.max(last).min(deadline)
        } else {
            quiet.min(deadline)
        };
        match tokio::time::timeout_at(until, ws.next()).await {
            Err(_) if audio.interim && audio.mute_changed => {
                // The connection still works. Keep the preview and go on.
                live::recover_last_preview(feed, dir, source);
                break;
            }
            Err(_) if audio.interim => {
                return Err(LaneError::transient(crate::i18n::tr(
                    "The end of the Gemini transcript was lost.",
                    "Utracono końcówkę transkrypcji Gemini.",
                )));
            }
            Err(_) => break,
            Ok(Some(Ok(Message::Close(_))) | None) if !audio.interim => break,
            Ok(msg) => {
                if let Some(event) = parse(msg)? {
                    audio.receive(&event, feed, dir, source)?;
                    if event["serverContent"].get("inputTranscription").is_some() {
                        let next = Instant::now() + Duration::from_millis(500);
                        // Faint speech looks like room noise. After a mute change its
                        // answer keeps the full time, even if another one came first.
                        let faint = audio.mute_changed && audio.faint;
                        quiet = if faint { quiet.max(next) } else { next };
                    }
                }
            }
        }
    }
    // A new session after a mute also gives up a long live phrase.
    let cut = |t: &&Turn| t.queued || audio.mute_changed && t.voiced >= GAP_FRAMES;
    let owed: usize = audio.turns.iter().filter(cut).map(|t| t.voiced).sum();
    if audio.missed + owed >= GAP_FRAMES {
        live::unanswered(feed, source);
    }
    let _ = timeout(Duration::from_secs(1), ws.close(None)).await;
    Ok(())
}

pub async fn stream(
    mut ws: Socket,
    source: usize,
    rx: &mut mpsc::Receiver<Packet>,
    feed: &Feed,
    dir: &Path,
    mut settings: watch::Receiver<Settings>,
    dial: &live::Dial,
) -> LaneResult<()> {
    let mut queue = VecDeque::<Held>::new();
    loop {
        let mut applied_hints = (!settings.has_changed().unwrap_or(false)).then(|| {
            let s = settings.borrow();
            (s.languages.clone(), s.keywords.clone())
        });
        let mut audio = Audio::default();
        let mut last_packet = Instant::now();
        let mut last_response = last_packet;
        // Transcribe Live sessions last at most ten minutes. While renewing
        // or changing hints, the existing lane queue retains incoming audio.
        let renew = last_packet + Duration::from_secs(9 * 60);
        let period = Duration::from_secs(20);
        let mut heartbeat = tokio::time::interval_at(last_packet + period, period);
        let stopped = loop {
            let stopping = rx.is_closed();
            let ready = audio.ready(&queue, feed, stopping);
            if ready && source == 0 {
                audio.follow_mute(feed, queue[0].packet.ms);
            }
            let deadline = audio.renew_at(renew, stopping);
            if deadline <= Instant::now() {
                break false;
            }
            if ready && let Some(next) = queue.pop_front() {
                audio.take(next.packet, next.voiced, next.at);
                if let Some(reason) = audio.boundary() {
                    audio.end(&mut ws, feed, source).await?;
                    crate::diagnostics::speech(dir, reason, source, audio.latest, audio.interim);
                } else if audio.bytes.len() >= 3200 {
                    audio.flush(&mut ws, feed, source).await?;
                }
                continue;
            }
            if audio.paused(&queue) {
                audio.end(&mut ws, feed, source).await?;
                let (latest, interim) = (audio.latest, audio.interim);
                crate::diagnostics::speech(dir, "speech_pause", source, latest, interim);
            }
            tokio::select! {
                packet = rx.recv() => {
                    let Some(packet) = packet else {
                        if queue.is_empty() { break true }
                        continue;
                    };
                    last_packet = Instant::now();
                    let voiced = audio.hears(&packet);
                    queue.push_back(Held { packet, voiced, at: last_packet });
                }
                // A mute sample may have settled the packets that wait.
                _ = tokio::time::sleep(Duration::from_millis(50)), if !queue.is_empty() => {}
                _ = sleep_until(last_packet + Duration::from_millis(650)), if audio.active => {
                    audio.end(&mut ws,feed,source).await?;
                }
                _ = heartbeat.tick() => {
                    if last_response.elapsed() > Duration::from_secs(50) {return Err(LaneError::transient(lost()))}
                    send(&mut ws, Message::Ping(Default::default())).await?;
                }
                msg = ws.next() => {
                    last_response = Instant::now();
                    if let Some(event) = parse(msg)? {
                        audio.receive(&event, feed, dir, source)?;
                        if event.get("goAway").is_some() { break false }
                    }
                }
                Ok(()) = settings.changed() => {
                    let s = settings.borrow_and_update();
                    if applied_hints
                        .as_ref()
                        .is_none_or(|(langs, terms)| s.languages != *langs || s.keywords != *terms)
                    {
                        applied_hints = Some((s.languages.clone(), s.keywords.clone()));
                        audio.hints_changed(Instant::now());
                    }
                }
                _ = sleep_until(deadline) => break false,
            }
        };
        crate::diagnostics::speech(
            dir,
            if stopped {
                "speech_stop"
            } else {
                "speech_renew"
            },
            source,
            audio.latest,
            audio.interim,
        );
        if let Err(e) = drain(&mut ws, &mut audio, feed, dir, source, stopped).await {
            crate::diagnostics::speech(
                dir,
                "speech_drain_failed",
                source,
                audio.latest,
                audio.interim,
            );
            return Err(e);
        }
        if stopped || (rx.is_closed() && rx.is_empty() && queue.is_empty()) {
            return Ok(());
        }
        let s = settings.borrow_and_update().clone();
        ws = dial(s, source).await?;
        crate::diagnostics::speech(dir, "speech_renewed", source, audio.latest, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Settings {
        serde_json::from_value(json!({
            "model":"gemini-transcribe-live-1", "account":"test", "delay":"medium",
            "languages":["pl","en","en-GB"], "keywords":["Argo CD"], "context":"Sprint"
        }))
        .unwrap()
    }

    #[test]
    fn verbatim_transcription_has_language_and_vocabulary_hints() {
        let mut s = config();
        let v = setup(&s).unwrap();
        let setup_message = &v["setup"];
        assert_eq!(setup_message["model"], "models/gemini-transcribe-live-1");
        assert_eq!(
            setup_message["generationConfig"]["responseModalities"],
            json!(["TEXT"])
        );
        let hints = &setup_message["inputAudioTranscription"];
        assert_eq!(hints["mode"], "VERBATIM");
        assert_eq!(hints["languageCodes"], json!(["pl-PL", "en-US", "en-GB"]));
        assert_eq!(hints["customVocabulary"], json!(["Argo CD"]));
        s.model = "gemini-3.5-transcribe-live".into();
        let legacy = setup(&s).unwrap();
        assert_eq!(
            legacy["setup"]["model"],
            "models/gemini-3.5-transcribe-live"
        );
        assert_eq!(legacy["setup"]["inputAudioTranscription"], *hints);
        s.model = "gemini-next-transcribe-live".into();
        assert_eq!(
            setup(&s).unwrap()["setup"]["model"],
            "models/gemini-next-transcribe-live"
        );
        s.keywords = vec!["word".into(); 1001];
        assert!(setup(&s).is_err());
    }

    #[test]
    fn server_errors_do_not_echo_request_data() {
        let error = json!({"error":{"code":403,"message":"sensitive details"}});
        assert_eq!(
            parse(Some(Ok(Message::text(error.to_string()))))
                .unwrap_err()
                .message,
            "Gemini Live • API error 403"
        );
    }

    fn packet(ms: u64, sample: i16) -> Packet {
        Packet {
            source: 1,
            ms,
            pcm: vec![sample; 1200],
        }
    }

    #[test]
    fn recovery_preserves_a_completed_caption_at_the_same_timestamp() {
        let feed = Feed::default();
        let dir = tempfile::tempdir().unwrap();
        live::complete(&feed, dir.path(), 1, 500, "first").unwrap();
        live::gemini_partial(&feed, 1, "second", 500, 650);
        assert!(live::recover_gemini_preview(&feed, dir.path(), 1, 500, 650));
        let c = feed.lock().unwrap();
        assert_eq!(c.lines[&(500, 1)], "first");
        assert_eq!(c.lines[&(501, 1)], "[niepotwierdzone] second");
        assert!(c.preview().is_empty());
    }

    #[test]
    fn empty_final_keeps_pending_words_for_review() {
        let mut audio = Audio::default();
        let feed = Feed::default();
        let folder = tempfile::tempdir().unwrap();
        audio.push(packet(600, 1500));
        audio.receive(&json!({"serverContent":{"interimInputTranscription":{"text":"unfinished sentence"}}}),&feed,folder.path(),1).unwrap();
        audio.push(packet(1600, 0));
        audio
            .receive(
                &json!({"serverContent":{"inputTranscription":{"text":""}}}),
                &feed,
                folder.path(),
                1,
            )
            .unwrap();
        let captions = feed.lock().unwrap();
        assert!(captions.preview().is_empty());
        assert_eq!(captions.spans[&(600, 1)].0, 1650);
        assert!(
            captions
                .transcript()
                .contains("[niepotwierdzone] unfinished sentence")
        );
        crate::diagnostics::flush();
        let log = std::fs::read_to_string(folder.path().join("app.log")).unwrap();
        assert!(log.contains("speech_recovered"));
        assert!(!log.contains("unfinished"));
    }

    /// Speech from the microphone. `queued` packets arrive all at once.
    fn hear(a: &mut Audio, speech: &[(u64, u64)], through: u64, queued: bool) {
        let from = if a.heard.is_some() { a.latest + 50 } else { 0 };
        for ms in (from..through).step_by(50) {
            let loud = speech.iter().any(|&(x, y)| (x..y).contains(&ms));
            a.push(Packet {
                source: 0,
                ..packet(ms, if loud { 3000 } else { 0 })
            });
            a.bytes.clear();
            if a.boundary().is_some() {
                a.pause();
            }
            if !queued {
                a.ahead += Duration::from_millis(50);
            }
        }
    }

    fn mute(feed: &Feed, from: u64, through: u64) {
        let (mut c, t) = (feed.lock().unwrap(), std::time::Instant::now());
        for ms in (from..=through).step_by(300) {
            c.observe_mute(ms, Some((t + Duration::from_millis(ms), true)));
        }
        c.observe_mute(
            through,
            Some((t + Duration::from_millis(through + 1), false)),
        );
        // Later samples find the microphone on.
        c.observe_mute(3_600_000, Some((t + Duration::from_secs(3600), false)));
    }

    /// How the row with these words is treated: muted, private audio, command.
    fn row(feed: &Feed, words: &str) -> (bool, bool, bool) {
        let c = feed.lock().unwrap();
        let text = c.transcript();
        let line = text.lines().find(|l| l.contains(words));
        let line = line.unwrap_or_else(|| panic!("{words} is missing from\n{text}"));
        let turns = c.turns();
        let turn = turns.iter().find(|t| t.raw_text.contains(words)).unwrap();
        let muted = live::muted_line(line);
        assert_eq!(!muted, live::meeting_speech(&text).contains(words));
        (muted, turn.private_audio, c.command_eligible(turn.turn_id))
    }

    fn answer(a: &mut Audio, feed: &Feed, dir: &Path, kind: &str, text: &str) {
        let event = json!({"serverContent":{kind:{"text":text}}});
        a.receive(&event, feed, dir, 0).unwrap();
    }
    const INTERIM: &str = "interimInputTranscription";
    const FINAL: &str = "inputTranscription";

    // Two public phrases around a muted one, all in one session. Whatever Gemini
    // splits, omits or delays, the muted words never reach the analysis.
    #[test]
    fn muted_speech_stays_private_however_gemini_answers() {
        const SPEECH: [(u64, u64); 3] = [(500, 1500), (4000, 5000), (8000, 9000)];
        // Each letter is an answer to phrase a, b (muted) or c.
        for answers in [
            "abc", "aabc", "aaabc", "bc", "b", "aac", "abbc", "bbbb", "ab",
        ] {
            // Seconds before the first answer, between answers and between a
            // preview and its final.
            for (first, next, last) in [
                (0, 0, 0),
                (5, 1, 0),
                (13, 16, 0),
                (0, 40, 16),
                (40, 0, 120),
                (120, 300, 0),
            ] {
                for (interims, lost, queued) in [
                    (false, false, true),
                    (true, false, true),
                    (true, true, true),
                    (false, false, false),
                    (true, true, false),
                ] {
                    let (feed, dir) = (Feed::default(), tempfile::tempdir().unwrap());
                    let mut a = Audio::default();
                    hear(&mut a, &SPEECH, 10_000, queued);
                    mute(&feed, 3000, 6000);
                    a.ahead += Duration::from_secs(first);
                    for (i, phrase) in answers.chars().enumerate() {
                        let text = format!("{phrase} words {i}");
                        if interims {
                            answer(&mut a, &feed, dir.path(), INTERIM, &text);
                            a.ahead += Duration::from_secs(last);
                        }
                        // An empty final recovers the preview.
                        let text = if lost { "" } else { &text };
                        answer(&mut a, &feed, dir.path(), FINAL, text);
                        a.ahead += Duration::from_secs(next);
                    }
                    for (i, phrase) in answers.chars().enumerate() {
                        let case = format!(
                            "{answers} {i} {first}/{next}/{last}s {interims} {lost} {queued}"
                        );
                        let treated = row(&feed, &format!("{phrase} words {i}"));
                        if phrase == 'b' {
                            assert_eq!(treated, (true, true, false), "{case}");
                        } else {
                            // Held back as well, and never taken for a command.
                            assert!(!treated.2, "{case}");
                        }
                    }
                }
            }
        }
    }

    // The preview belongs to the muted phrase and its empty final comes much later.
    #[test]
    fn a_preview_keeps_its_possible_sources_until_its_final() {
        let (feed, dir) = (Feed::default(), tempfile::tempdir().unwrap());
        let mut a = Audio::default();
        hear(&mut a, &[(800, 1800), (3000, 4000)], 4500, true);
        mute(&feed, 0, 2400);
        answer(&mut a, &feed, dir.path(), FINAL, "first");
        answer(&mut a, &feed, dir.path(), INTERIM, "private");
        a.ahead += Duration::from_secs(16);
        answer(&mut a, &feed, dir.path(), FINAL, "");
        assert_eq!(row(&feed, "private"), (true, true, false));
        answer(&mut a, &feed, dir.path(), FINAL, "remainder");
        assert_eq!(row(&feed, "remainder"), (true, true, false));
    }

    // The muted phrase gets no answer. The next one must not become a command.
    #[test]
    fn a_public_answer_is_not_a_command_after_an_omitted_muted_one() {
        for queued in [false, true] {
            let (feed, dir) = (Feed::default(), tempfile::tempdir().unwrap());
            let mut a = Audio::default();
            hear(&mut a, &[(800, 1800), (3000, 3800)], 3950, queued);
            mute(&feed, 0, 2400);
            answer(&mut a, &feed, dir.path(), FINAL, "public");
            assert_eq!(row(&feed, "public"), (true, true, false));
            assert!(
                feed.lock()
                    .unwrap()
                    .next_muted(&Default::default())
                    .is_none()
            );
        }
    }

    // An answer can beat the next mute sample. Nothing is published or saved
    // until every possible source is settled.
    #[test]
    fn a_caption_waits_for_the_mute_evidence_of_every_possible_source() {
        let read = |dir: &Path| {
            (
                std::fs::read_to_string(dir.join("transcript.txt")).unwrap_or_default(),
                std::fs::read_to_string(dir.join("turns.json")).unwrap_or_default(),
            )
        };
        let t = std::time::Instant::now();
        for (first, samples, then, treated) in [
            (
                (100, 1000),
                vec![1500, 1800, 2100],
                Some(true),
                (true, true, false),
            ),
            // The signal changes or is lost before it covers the speech.
            (
                (100, 1000),
                vec![1500, 1800, 2100],
                Some(false),
                (true, true, false),
            ),
            (
                (100, 1000),
                vec![1500, 1800, 2100],
                None,
                (true, true, false),
            ),
            // One sample so far, and speech soon after it.
            ((100, 1000), vec![2100], Some(true), (true, true, false)),
            // Muted throughout, so it is a command once that is confirmed.
            (
                (800, 1500),
                vec![0, 300, 600, 900, 1200, 1500, 1800, 2100],
                Some(true),
                (true, true, true),
            ),
        ] {
            let (feed, dir) = (Feed::default(), tempfile::tempdir().unwrap());
            let observe = |ms: u64, muted: Option<bool>| {
                let at = t + Duration::from_millis(ms);
                let mut c = feed.lock().unwrap();
                let changed = c.observe_mute(ms, muted.map(|muted| (at, muted)));
                if changed {
                    c.checkpoint(dir.path());
                }
                changed
            };
            for ms in &samples {
                observe(*ms, Some(true));
            }
            let mut a = Audio::default();
            hear(&mut a, &[first, (2250, 2550)], 2550, true);
            answer(&mut a, &feed, dir.path(), FINAL, "private");
            answer(&mut a, &feed, dir.path(), FINAL, "aside");
            {
                let c = feed.lock().unwrap();
                assert!(c.transcript().is_empty() && c.turns().is_empty());
                assert!(c.next_muted(&Default::default()).is_none());
            }
            let saved = read(dir.path());
            assert!(!saved.0.contains("private") && !saved.1.contains("private"));
            let revision = feed.lock().unwrap().revision;
            let early = samples.len() == 1 && observe(2400, then);
            let changed = observe(2700, then) || early;
            assert!(changed);
            assert!(feed.lock().unwrap().revision > revision);
            for words in ["private", "aside"] {
                assert_eq!(row(&feed, words), treated);
                let saved = read(dir.path());
                let line = saved.0.lines().find(|l| l.contains(words)).unwrap();
                assert!(live::muted_line(line));
                assert!(saved.1.contains(words));
            }
            let rows: Vec<crate::store::TranscriptTurn> =
                serde_json::from_str(&read(dir.path()).1).unwrap();
            assert!(rows.iter().all(|row| row.private_audio));
            let next = feed.lock().unwrap().next_muted(&Default::default());
            assert_eq!(next.is_some(), treated.2);
        }
    }

    // A slow sample can describe a moment before the caption was published.
    #[test]
    fn late_mute_evidence_updates_a_published_caption() {
        let (feed, dir) = (Feed::default(), tempfile::tempdir().unwrap());
        let mut a = Audio::default();
        hear(&mut a, &[(100, 1000), (2250, 2550)], 2550, true);
        answer(&mut a, &feed, dir.path(), FINAL, "words");
        assert_eq!(row(&feed, "words"), (false, false, false));
        let (mut c, t) = (feed.lock().unwrap(), std::time::Instant::now());
        let revision = c.revision;
        assert!(c.observe_mute(2500, Some((t, true))));
        assert!(c.revision > revision);
        assert!(!c.observe_mute(2800, Some((t + Duration::from_millis(300), true))));
        drop(c);
        assert_eq!(row(&feed, "words"), (true, true, false));
    }

    // A click can be a short word, so only a new session leaves it behind.
    #[test]
    fn a_muted_click_affects_later_speech_only_within_its_session() {
        for renewed in [true, false] {
            let (feed, dir) = (Feed::default(), tempfile::tempdir().unwrap());
            let mut a = Audio::default();
            hear(&mut a, &[(800, 850)], 2000, true);
            mute(&feed, 0, 1800);
            a.follow_mute(&feed, 2000);
            assert!(a.mute_changed);
            if renewed {
                a = Audio::default();
            }
            hear(&mut a, &[(120_000, 121_000)], 121_400, false);
            answer(&mut a, &feed, dir.path(), FINAL, "public");
            assert_eq!(row(&feed, "public"), (!renewed, !renewed, false));
        }
    }

    // Only the end of a detected phrase may be sent before a mute sample covers it.
    #[test]
    fn faint_sound_after_a_preview_waits_for_its_mute_sample() {
        let (feed, dir) = (Feed::default(), tempfile::tempdir().unwrap());
        feed.lock().unwrap().mute.tracked = true;
        let mut a = Audio::default();
        let queue = |ms| {
            VecDeque::from([Held {
                packet: Packet {
                    source: 0,
                    ..packet(ms, 8)
                },
                voiced: false,
                at: Instant::now(),
            }])
        };
        hear(&mut a, &[(0, 500)], 500, false);
        assert!(a.ready(&queue(500), &feed, false));
        answer(&mut a, &feed, dir.path(), FINAL, "one");
        answer(&mut a, &feed, dir.path(), INTERIM, "two");
        assert!(a.turn_frames > 0 && !a.ready(&queue(500), &feed, false));
    }

    // A preview rescued after the connection breaks is treated the same way.
    #[test]
    fn a_rescued_preview_of_queued_speech_stays_private() {
        let (feed, dir) = (Feed::default(), tempfile::tempdir().unwrap());
        let mut a = Audio::default();
        hear(&mut a, &[(500, 1500), (4000, 5000)], 6000, true);
        mute(&feed, 3000, 6000);
        let event = json!({"serverContent":{"interimInputTranscription":{"text":"aside"}}});
        a.receive(&event, &feed, dir.path(), 0).unwrap();
        assert!(live::recover_gemini_preview(
            &feed,
            dir.path(),
            0,
            500,
            1500
        ));
        assert_eq!(row(&feed, "aside"), (true, true, false));
    }

    #[test]
    fn queued_speech_without_a_mute_is_public_and_all_muted_speech_is_a_command() {
        for muted in [false, true] {
            let (feed, dir) = (Feed::default(), tempfile::tempdir().unwrap());
            let mut a = Audio::default();
            hear(&mut a, &[(1000, 2000), (3000, 4000)], 5000, true);
            if muted {
                mute(&feed, 0, 5000);
            }
            for text in ["one", "two", "three"] {
                let event = json!({"serverContent":{"inputTranscription":{"text":text}}});
                a.receive(&event, &feed, dir.path(), 0).unwrap();
            }
            for text in ["one", "two", "three"] {
                assert_eq!(row(&feed, text), (muted, muted, muted), "{text}");
            }
        }
    }

    // With live mute samples each side of a mute gets a session of its own, so
    // every answer keeps its ordinary treatment.
    #[test]
    fn a_new_session_at_every_mute_change_keeps_answers_apart() {
        let (feed, dir) = (Feed::default(), tempfile::tempdir().unwrap());
        let (mut a, t) = (Audio::default(), std::time::Instant::now());
        let speech = [(500, 1500), (6000, 7000), (8500, 9500), (9900, 10_900)];
        let limit = Instant::now() + Duration::from_secs(3600);
        let mut sessions = vec![];
        for ms in (0..12_000).step_by(50) {
            if ms % 300 == 0 {
                let muted = (4000..7500).contains(&ms);
                let at = t + Duration::from_millis(ms);
                feed.lock().unwrap().observe_mute(ms, Some((at, muted)));
            }
            hear(&mut a, &speech, ms + 50, false);
            a.follow_mute(&feed, ms);
            if a.renew_at(limit, false) < limit {
                sessions.push(ms);
                let (heard, ahead, latest) = (a.heard, a.ahead, a.latest);
                a = Audio {
                    heard,
                    ahead,
                    latest,
                    ..Audio::default()
                };
            }
            match ms {
                // The split answer comes much later than the first one.
                2000 | 3800 => answer(&mut a, &feed, dir.path(), FINAL, &format!("open {ms}")),
                7350 | 7450 => answer(&mut a, &feed, dir.path(), FINAL, &format!("aside {ms}")),
                9850 | 11_300 => answer(&mut a, &feed, dir.path(), FINAL, &format!("close {ms}")),
                _ => {}
            }
        }
        assert_eq!(sessions, [4200, 7500]);
        for (words, treated) in [
            ("open 2000", (false, false, false)),
            ("open 3800", (false, false, false)),
            ("aside 7350", (true, true, true)),
            // Nothing but muted speech was sent by then.
            ("aside 7450", (true, true, true)),
            ("close 9850", (false, false, false)),
            ("close 11300", (false, false, false)),
        ] {
            assert_eq!(row(&feed, words), treated, "{words}");
        }
    }

    // Sound below the local threshold is no speech, but Gemini may answer it.
    #[test]
    fn faint_sound_on_the_other_side_of_a_mute_needs_a_new_session() {
        for (level, divided) in [(8, true), (0, false)] {
            let feed = Feed::default();
            let mut a = Audio::default();
            for ms in (1500..3500).step_by(50) {
                a.push(Packet {
                    source: 0,
                    ..packet(ms, if ms < 3000 { level } else { 0 })
                });
            }
            assert!(a.turns.is_empty());
            mute(&feed, 1500, 3000);
            a.follow_mute(&feed, 2500);
            assert!(!a.mute_changed);
            a.follow_mute(&feed, 3500);
            assert_eq!(a.mute_changed, divided);
        }
    }

    #[test]
    fn the_audio_of_a_long_session_is_kept_in_a_few_ranges() {
        let mut a = Audio::default();
        for ms in (0..540_000).step_by(1000) {
            a.expose(ms, ms + 50);
        }
        assert_eq!(a.sent.len(), MAX_RANGES);
        for ms in (0..540_000).step_by(1000) {
            assert!(a.sent.iter().any(|&(x, y)| x <= ms && y >= ms + 50));
        }
        for ms in (540_000..1_080_000).step_by(50) {
            a.expose(ms, ms + 50);
        }
        assert_eq!(a.sent.len(), MAX_RANGES);
    }

    // A pending preview must not keep both sides of a mute in one session.
    #[test]
    fn a_mute_change_waits_for_a_pause_but_not_for_a_preview() {
        let limit = Instant::now() + Duration::from_secs(3600);
        let mut a = Audio {
            mute_changed: true,
            interim: true,
            ..Default::default()
        };
        a.push(packet(0, 3000));
        assert_eq!(a.renew_at(limit, false), limit);
        for i in 1..=12 {
            a.push(packet(i * 50, 0));
        }
        assert!(a.renew_at(limit, false) < limit);
        assert_eq!(a.renew_at(limit, true), limit);
        a.mute_changed = false;
        assert_eq!(a.renew_at(limit, false), limit);
    }

    #[test]
    fn late_preview_does_not_repeat_a_pause_boundary() {
        let feed = Feed::default();
        let mut a = Audio {
            final_grace_frames: 40,
            quiet_frames: 8,
            ..Default::default()
        };
        for i in 0..15 {
            a.push(packet(i * 50, 0));
            a.receive(
                &json!({"serverContent":{"interimInputTranscription":{"text":"tail"}}}),
                &feed,
                Path::new("."),
                1,
            )
            .unwrap();
            assert_eq!(a.boundary(), None);
        }
        a.push(packet(800, 2000));
        assert_eq!(a.turn_frames, 1);
    }

    #[test]
    fn missing_final_allows_subsequent_low_volume_interims_to_start_a_turn() {
        let feed = Feed::default();
        let mut a = Audio {
            final_grace_frames: 40,
            ..Default::default()
        };
        for i in 0..40 {
            a.push(packet(i * 50, 0));
        }
        a.receive(
            &json!({"serverContent":{"interimInputTranscription":{"text":"soft speech"}}}),
            &feed,
            Path::new("."),
            1,
        )
        .unwrap();
        assert_eq!(a.turn_frames, 1);
        assert_eq!(a.boundary(), None);
        for i in 0..8 {
            a.push(packet(2000 + i * 50, 0));
        }
        assert_eq!(a.boundary(), Some("speech_pause"));
    }

    #[test]
    fn turn_boundaries_prefer_pauses_and_bound_continuous_speech() {
        let mut a = Audio::default();
        for i in 0..500 {
            a.push(packet(i * 50, 0));
            assert_eq!(a.boundary(), None);
        }
        for i in 0..300 {
            a.push(packet(25000 + i * 50, 2000));
            assert_eq!(a.boundary(), (i == 299).then_some("speech_limit"));
        }
        for (spoken, quiet) in [(25, 8), (202, 2)] {
            let mut a = Audio::default();
            for i in 0..spoken {
                a.push(packet(i * 50, 2000));
            }
            for i in 0..quiet {
                a.push(packet((spoken + i) * 50, 0));
                assert_eq!(a.boundary(), (i == quiet - 1).then_some("speech_pause"));
            }
        }
    }

    #[tokio::test]
    #[ignore = "Uses a personal Gemini key and a synthetic speech fixture"]
    async fn synthetic_stream() {
        let path = std::env::var("MINUTA_SYNTHETIC_WAV").unwrap();
        let mut wav = hound::WavReader::open(path).unwrap();
        assert_eq!((wav.spec().channels, wav.spec().sample_rate), (1, 24000));
        let samples: Vec<_> = wav.samples::<i16>().map(|x| x.unwrap()).collect();
        assert!(samples.len() >= 24 * 24000);
        let mut s = config();
        s.account = "personal".into();
        s.model = std::env::var("MINUTA_SYNTHETIC_MODEL").unwrap();
        s.languages = vec!["en".into()];
        let ws = connect(&s).await.unwrap();
        let dial = live::direct();
        let feed = Feed::default();
        let folder = tempfile::tempdir().unwrap();
        let (tx, mut rx) = mpsc::channel(128);
        let (_updates, settings) = watch::channel(s);
        let sender = async {
            let mut clock = tokio::time::interval(Duration::from_millis(50));
            for (i, chunk) in samples.as_chunks::<1200>().0.iter().take(550).enumerate() {
                clock.tick().await;
                if tx
                    .send(Packet {
                        source: 1,
                        ms: i as u64 * 50,
                        pcm: chunk.to_vec(),
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
            drop(tx);
        };
        let (result, ()) = timeout(Duration::from_secs(50), async {
            tokio::join!(
                stream(ws, 1, &mut rx, &feed, folder.path(), settings, &dial),
                sender
            )
        })
        .await
        .unwrap();
        result.unwrap();
        let text = feed.lock().unwrap().transcript();
        println!("{}", text);
        crate::diagnostics::flush();
        println!(
            "{}",
            std::fs::read_to_string(folder.path().join("app.log")).unwrap()
        );
        assert!(text.lines().count() >= 2);
    }

    #[test]
    #[ignore = "Replay the computer channel of a local stereo Minuta recording"]
    fn replay_boundaries() {
        let path = std::env::var("MINUTA_REPLAY_WAV").unwrap();
        let mut a = Audio::default();
        let mut samples = crate::recording::replay(std::path::Path::new(&path))
            .skip(1)
            .step_by(2);
        let mut elapsed = 0;
        let mut count = 0;
        let mut limit = 0;
        let mut max_frames = 0;
        loop {
            let pcm: Vec<_> = samples.by_ref().take(1200).collect();
            if pcm.len() != 1200 {
                break;
            }
            a.push(Packet {
                source: 1,
                ms: elapsed,
                pcm,
            });
            a.bytes.clear();
            elapsed += 50;
            max_frames = max_frames.max(a.turn_frames);
            if let Some(reason) = a.boundary() {
                count += 1;
                limit += usize::from(reason == "speech_limit");
                a.turn_frames = 0;
                a.active = false;
            }
        }
        println!(
            "Local replay {elapsed}ms, pauses {}, limits {limit}, longest active stretch {}ms",
            count - limit,
            max_frames * 50
        );
        assert!(max_frames <= 300);
    }

    #[test]
    fn vocabulary_waits_for_a_final_and_coalesces_edits() {
        let now = Instant::now();
        let limit = now + Duration::from_secs(540);
        let mut audio = Audio::default();
        audio.push(packet(0, -1000));
        audio.hints_changed(now);
        audio.hints_changed(now + Duration::from_millis(800));
        assert_eq!(audio.renew_at(limit, false), limit);
        audio.finalized = true;
        assert_eq!(
            audio.renew_at(limit, false),
            now + Duration::from_millis(1800)
        );
        assert_eq!(audio.renew_at(limit, true), limit);
        audio.push(packet(50, i16::MIN));
        assert_eq!(audio.renew_at(limit, false), limit);
        audio.active = false;
        assert_eq!(
            audio.renew_at(limit, false),
            now + Duration::from_millis(1800)
        );
        audio.hints_changed(limit - Duration::from_millis(300));
        assert_eq!(audio.renew_at(limit, false), limit);
    }

    #[test]
    fn quiet_packets_allow_refresh_unless_a_caption_is_pending() {
        let now = Instant::now();
        let limit = now + Duration::from_secs(540);
        let mut audio = Audio::default();
        audio.hints_changed(now);
        for i in 0..11 {
            audio.push(packet(i * 50, 25));
        }
        assert_eq!(audio.renew_at(limit, false), limit);
        audio.push(packet(550, 0));
        assert_eq!(audio.renew_at(limit, false), now + Duration::from_secs(1));
        audio.interim = true;
        assert_eq!(audio.renew_at(limit, false), limit);
        audio.interim = false;
        audio.push(packet(600, 1000));
        assert_eq!(audio.renew_at(limit, false), limit);
    }

    #[tokio::test]
    async fn local_socket_resamples_and_drains_one_last_partial_packet() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
            for (index, expected) in [3200, 3200, 1600].into_iter().enumerate() {
                let msg = socket.next().await.unwrap().unwrap();
                let v: Value = serde_json::from_slice(&msg.into_data()).unwrap();
                let audio = &v["realtimeInput"]["audio"];
                assert_eq!(audio["mimeType"], "audio/pcm;rate=16000");
                let pcm = STANDARD.decode(audio["data"].as_str().unwrap()).unwrap();
                assert_eq!(pcm.len(), expected);
                assert_eq!(&pcm[..2], &(-1000i16).to_le_bytes());
                if index == 0 {
                    for text in ["Ma", "Mamy"] {
                        let event =
                            json!({"serverContent":{"interimInputTranscription":{"text":text}}});
                        socket
                            .send(Message::binary(event.to_string().into_bytes()))
                            .await
                            .unwrap();
                    }
                }
            }
            assert_eq!(
                socket
                    .next()
                    .await
                    .unwrap()
                    .unwrap()
                    .into_text()
                    .unwrap()
                    .as_str(),
                END
            );
            for text in ["Mamy czas.", "Tak."] {
                let event = json!({"serverContent":{"inputTranscription":{"text":text}}});
                socket.send(Message::text(event.to_string())).await.unwrap();
            }
            socket.close(None).await.unwrap();
        });
        let (ws, _) = connect_async(format!("ws://{addr}")).await.unwrap();
        let feed = Feed::default();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("_scratch")
            .join(format!(
                "gemini-{}-{}",
                std::process::id(),
                chrono::Utc::now().timestamp_micros()
            ));
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, mut rx) = mpsc::channel(5);
        let (updates, settings) = watch::channel(config());
        let producer = async {
            for ms in [4000, 4050, 4100] {
                tx.send(packet(ms, -1000)).await.unwrap();
            }
            while feed.lock().unwrap().preview() != "Rozmówcy · Mamy" {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            // A change during speech must keep sending on the original socket.
            updates.send_modify(|s| s.keywords.push("Gemini".into()));
            tokio::task::yield_now().await;
            tx.send(packet(4150, -1000)).await.unwrap();
            tx.send(packet(4200, -1000)).await.unwrap();
            drop(tx);
        };
        timeout(Duration::from_secs(4), async {
            let dial = live::direct();
            let (res, ()) = tokio::join!(
                stream(ws, 1, &mut rx, &feed, &dir, settings, &dial),
                producer
            );
            res.unwrap();
            server.await.unwrap();
        })
        .await
        .unwrap();
        let transcript = dir.join("transcript.txt");
        assert_eq!(feed.lock().unwrap().sent_ms, [0, 250]);
        assert_eq!(
            std::fs::read_to_string(&transcript).unwrap(),
            "[00:04] Rozmówcy · Mamy czas.\n[00:04] Rozmówcy · Tak."
        );
        assert!(feed.lock().unwrap().preview().is_empty());
        crate::diagnostics::flush();
        let log = std::fs::read_to_string(dir.join("app.log")).unwrap();
        assert!(log.contains("speech_stop"));
        assert!(!log.contains("Mamy"));
        std::fs::remove_file(dir.join("app.log")).unwrap();
        std::fs::remove_file(transcript).unwrap();
        std::fs::remove_file(dir.join("turns.json")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
