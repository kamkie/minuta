//! Meeting assistant. Model replies are matched against the transcript and audio channel sent.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

#[derive(Clone, Debug)]
pub(super) struct Hint {
    pub hint_id: usize,
    pub record: Option<usize>,
    pub qa: Option<usize>,
    pub subject: String,
    pub text: String,
    pub why: String,
    pub kind: String,
    pub topic: String,
    pub intent: String,
    pub pinned: bool,
    pub hidden: bool,
    pub remaining: Duration,
    pub lifetime: Duration,
}

impl Hint {
    pub(super) fn label(&self) -> &'static str {
        t(match self.kind.as_str() {
            "reply" => "Reply",
            "ask" => "Ask",
            "clarify" => "Clarify",
            "revisit" => "Revisit",
            "challenge" => "Challenge",
            "remind" => "Remind",
            _ => "Suggest",
        })
    }
}

use store::TranscriptTurn;
fn turns(text: &str, rows: &[TranscriptTurn], start: usize) -> Vec<Value> {
    text.lines()
        .zip(rows)
        .enumerate()
        .skip(start)
        .map(|(index, (line, row))| {
            let (time, speaker, _) = actions::split_line(line);
            if matches!(speaker, live::MUTED | live::COMMAND) {
                return json!({"turn_id":row.turn_id,"index":index,"time":time,"speaker":speaker,"text":"","muted":true});
            }
            let mut turn = json!({
                "turn_id":row.turn_id,"index":index,"time":time,"speaker":speaker,"text":row.raw_text
            });
            if row.visible() != row.raw_text {
                turn["display_text"] = json!(row.visible());
            }
            turn
        })
        .collect()
}

// Include the complete turn straddling the normal HTTP byte boundary.
fn history_start(text: &str, budget: usize) -> usize {
    let start = text.len().saturating_sub(budget);
    text.as_bytes()[..start]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
}

// The model sees dense indices. Resolve them once against the submitted IDs.
pub(super) struct Addressed {
    hint_id: usize,
    text: String,
    turn_id: u64,
    quote: String,
}
impl Addressed {
    pub(super) fn valid(&self, rows: &[TranscriptTurn]) -> bool {
        rows.iter().any(|r| {
            r.turn_id == self.turn_id
                && r.manual_edit
                    .as_deref()
                    .unwrap_or(&r.raw_text)
                    .contains(&self.quote)
        })
    }
}
pub(super) fn addressed_hints(
    data: &Value,
    active: &[(usize, String, String)],
    rows: &[TranscriptTurn],
    new: std::ops::Range<usize>,
) -> Vec<Addressed> {
    data["addressed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let (hint_id, text, intent) =
                active.get(usize::try_from(entry["index"].as_u64()?).ok()?)?;
            if !hints::resolves(entry, intent) {
                return None;
            }
            let id = entry["turn_id"].as_u64()?;
            let i = rows.iter().position(|r| r.turn_id == id)?;
            let row = rows.get(i)?;
            let quote = entry["quote"].as_str()?;
            if !new.contains(&i)
                || quote.trim().is_empty()
                || quote.chars().count() > 600
                || !row.raw_text.contains(quote)
            {
                return None;
            }
            Some(Addressed {
                hint_id: *hint_id,
                text: text.clone(),
                turn_id: row.turn_id,
                quote: quote.to_owned(),
            })
        })
        .collect()
}
pub(super) struct MemoryContext<'a> {
    pub active: &'a [(usize, String, String)],
    pub before: &'a [store::Topic],
    pub notes: Option<&'a str>,
}
pub(super) fn merge_memory(
    topics: &mut store::MeetingTopics,
    transcript: &str,
    rows: &[TranscriptTurn],
    raw: &str,
    new: std::ops::Range<usize>,
    context: MemoryContext<'_>,
) -> Result<(Vec<Addressed>, Vec<TranscriptTurn>)> {
    let bad = tr(
        "Invalid conversation analysis.",
        "Nieprawidłowa analiza rozmowy.",
    );
    let data: Value = serde_json::from_str(
        raw.get(raw.find('{').ok_or(bad)?..=raw.rfind('}').ok_or(bad)?)
            .ok_or(bad)?,
    )
    .map_err(|_| bad)?;
    conversation::merge(
        topics,
        context.before,
        &turns(transcript, &rows[..new.end], 0),
        new.clone(),
        &data,
        context.notes,
    )
    .ok_or(bad)?;
    let corrections = conversation::corrections(&data, &rows[new.start.saturating_sub(3)..new.end]);
    let addressed = addressed_hints(&data, context.active, rows, new.clone());
    Ok((addressed, corrections))
}

fn lifetime(item: &Value) -> Duration {
    let seconds = item["ttl_s"]
        .as_f64()
        .or_else(|| item["ttl_s"].as_str()?.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .map(|v| v.round() as u64);
    let (min, max) = match item["importance"].as_str() {
        Some("high") => (60, 120),
        Some("low") => (15, 30),
        Some("normal") => (30, 60),
        _ => match seconds {
            Some(0..=29) => (15, 30),
            Some(60..) => (60, 120),
            _ => (30, 60),
        },
    };
    Duration::from_secs(seconds.unwrap_or(min).clamp(min, max))
}

pub(super) fn hint_from(item: &Value) -> Option<Hint> {
    let text = item["text"].as_str()?.trim();
    if text.is_empty()
        || !matches!(
            item["kind"].as_str(),
            Some("reply" | "ask" | "clarify" | "revisit" | "challenge" | "suggest" | "remind")
        )
    {
        return None;
    }
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
    Some(Hint {
        hint_id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        record: None,
        qa: None,
        subject: item["subject"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .chars()
            .take(180)
            .collect(),
        text: text.chars().take(600).collect(),
        why: item["why"].as_str().unwrap_or_default().into(),
        kind: item["kind"].as_str().unwrap_or("suggest").into(),
        topic: item["topic"]
            .as_str()
            .or_else(|| item["id"].as_str())
            .unwrap_or_default()
            .into(),
        intent: item["intent"].as_str().unwrap_or_default().into(),
        hidden: false,
        pinned: false,
        lifetime: lifetime(item),
        remaining: lifetime(item),
    })
}
pub(super) fn snapshot(h: &Hint) -> Value {
    let mut row = json!({"kind":h.kind,"text":h.text,"id":h.topic,"why":h.why,"intent":h.intent,"ttl_s":h.lifetime.as_secs(),"remaining_s":h.remaining.as_secs()});
    if !h.subject.is_empty() {
        row["subject"] = json!(h.subject);
    }
    row
}

fn turn_hash(line: &str, words: &str) -> i32 {
    let (time, speaker, _) = actions::split_line(line);
    let channel = if live::muted_line(line) {
        " muted "
    } else if live::local(speaker) {
        " mic "
    } else {
        " remote "
    };
    time.encode_utf16()
        .chain(channel.encode_utf16())
        .chain(words.encode_utf16())
        .fold(2166136261u32, |h, v| {
            (h ^ u32::from(v)).wrapping_mul(16777619)
        }) as i32
}
// Display edits and speaker labels leave the raw ASR cursor intact.
fn batch(
    text: &str,
    rows: &[TranscriptTurn],
    memory: &Value,
) -> (Vec<Value>, usize, Vec<i32>, bool) {
    let turns = turns(text, rows, 0);
    let hashes = text
        .lines()
        .zip(rows)
        .map(|(l, r)| turn_hash(l, &r.raw_text))
        .collect::<Vec<_>>();
    let first = hashes
        .iter()
        .zip(memory["cursor"].as_array().into_iter().flatten())
        .take_while(|(a, b)| b.as_i64() == Some(i64::from(**a)))
        .count();
    let mut end = first;
    let mut size = 0;
    while end < turns.len() && size < 8000 {
        size += turns[end]["text"]
            .as_str()
            .unwrap_or_default()
            .encode_utf16()
            .count()
            + 32;
        end += 1;
    }
    (
        turns[first.saturating_sub(3)..end].to_vec(),
        first,
        hashes[..end].to_vec(),
        end < turns.len(),
    )
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) struct RequestTag {
    meeting_generation: u64,
    request_id: u64,
    snapshot_revision: u64,
}

struct Sent {
    tag: RequestTag,
    rows: std::rc::Rc<Vec<TranscriptTurn>>,
    mode: &'static str,
    snapshot: String,
    goal: String,
    before: Vec<store::Topic>,
    active: Vec<(usize, String, String)>,
    first: usize,
    cursor: Vec<i32>,
    more: bool,
}
impl Sent {
    fn compatible(&self, live: &[TranscriptTurn]) -> bool {
        // Ordered subsets allow a late turn from the other channel to
        // arrive anywhere without matching by timestamp or formatted text.
        let mut current = live.iter();
        let limit = if self.mode == "memory" {
            self.cursor.len()
        } else {
            self.rows.len()
        };
        self.rows.iter().take(limit).all(|r| {
            current.any(|now| {
                now.turn_id == r.turn_id
                    && now.raw_text == r.raw_text
                    && now.manual_edit == r.manual_edit
            })
        })
    }
}
fn hint_focus<'a>(
    rows: &'a [TranscriptTurn],
    preview: &str,
    requested: bool,
) -> Option<&'a TranscriptTurn> {
    if board::mic_only(rows) {
        if requested && !preview.is_empty() {
            return None;
        }
        return rows.last().filter(|_| !remote_preview(preview));
    }
    None
}

fn remote_preview(preview: &str) -> bool {
    !preview.is_empty()
        && preview.lines().any(|l| {
            l.split_once(" · ").is_some_and(|(who, words)| {
                !live::local(who) && words.split_whitespace().count() >= 3
            })
        })
}
impl Desktop {
    pub(super) fn restore_hints(&mut self) {
        self.hints.clear();
        let m = &self.topics.memory;
        for (index, data) in opportunities::history(&self.topics)
            .iter()
            .enumerate()
            .rev()
        {
            if let Some(mut hint) = hint_from(data) {
                hint.hidden = true;
                hint.record = Some(index);
                hint.qa = data["qa"].as_u64().map(|n| n as usize);
                self.hints.push(hint);
            }
        }
        for item in m["pins"].as_array().into_iter().flatten() {
            if let Some(h) = self
                .hints
                .iter_mut()
                .find(|h| item["text"] == h.text || item.as_str().is_some_and(|id| id == h.topic))
            {
                h.pinned = true;
                h.hidden = false;
            } else if let Some(mut h) = hint_from(item) {
                h.pinned = true;
                self.hints.push(h)
            }
        }
        for h in &self.hints {
            if h.hidden
                && h.record
                    .and_then(|i| opportunities::history(&self.topics).get(i))
                    .and_then(opportunities::stage)
                    == Some(Stage::Live)
            {
                opportunities::change(&mut self.topics, h, Stage::Unaddressed);
            }
        }
    }
    pub(super) fn persist_pins(&mut self, cx: &App) -> Result<()> {
        if !self.topics.memory.is_object() {
            self.topics.memory = json!({});
        }
        self.topics.memory["pins"] = Value::Array(
            self.hints
                .iter()
                .filter(|h| h.pinned && !h.hidden)
                .map(snapshot)
                .collect(),
        );
        self.save_topics(cx)
    }
    pub(super) fn hint_topic(&self, i: usize) -> Option<usize> {
        let id = &self.hints.get(i)?.topic;
        self.topics.topics.iter().position(|v| {
            v.fields.get("id").and_then(Value::as_str) == Some(id.as_str()) && !id.is_empty()
        })
    }
    pub(super) fn stream_hints(&mut self, cx: &App) {
        if !self.recording || self.hold_presentation() || self.busy.is_some() {
            return;
        }
        let goal = self.get("goal", cx);
        if let Some(stream) = self.streams.get("hint")
            && let Some(run) = self.session.hint_run.as_mut()
            && self
                .session
                .active
                .get("hint")
                .is_none_or(|tag| tag.snapshot_revision == self.session.revision)
            && run.goal == goal
        {
            let count = self.hints.len();
            run.preview(&stream.output, &self.topics, &mut self.hints);
            if self.hints.len() > count {
                run.timing.visible();
            }
        }
    }
    pub(super) fn hint_placeholder(&self) -> &'static str {
        if self.streams.contains_key("hint") {
            return tr("Preparing a hint…", "Przygotowuję podpowiedź…");
        }
        if let Some(reason) = self.session.hint_notice {
            return t(reason);
        }
        if !self.prefs.listen
            && self.ms().saturating_sub(self.session.preview_ms) >= self.prefs.pace(7000)
            && self.meter["preview"]
                .as_str()
                .is_some_and(|p| !p.trim().is_empty())
        {
            return t("The speaker is still talking. Select “Get hint” to use the live caption.");
        }
        t(match self.topics.memory["phase"].as_str() {
            Some("waiting") => "Waiting for the answer. Select “Get hint” to ask now.",
            Some("tangent") => "The subject changed. Select “Get hint” for a suggestion.",
            Some("listening") if !self.prefs.listen => {
                "Listening. Select “Get hint” for a follow-up."
            }
            _ if !self.prefs.automatic => "Select “Get hint” for a suggestion.",
            _ if self.transcript.is_empty() => "Listening for a useful moment to speak.",
            _ => "Nothing to add right now.",
        })
    }
    pub(super) fn quiet(&self) -> bool {
        matches!(
            self.topics.memory["phase"].as_str(),
            Some("waiting" | "tangent")
        ) || self.topics.memory["phase"] == "listening" && !self.prefs.listen
    }
    pub(super) fn sync_hints(&mut self) {
        for h in &mut self.hints {
            if !h.pinned && !hints::subject_open(&self.topics, h) {
                h.hidden = true;
            }
        }
        if !self.session.priority.is_empty()
            && !self.topics.topics.iter().any(|t| {
                t.fields
                    .get("id")
                    .is_some_and(|id| *id == self.session.priority)
                    && conversation::open(t)
            })
        {
            self.session.priority.clear();
        }
    }
    pub(super) fn output(&self, mode: &str) -> &str {
        let out = self.streams.get(mode).map_or("", |s| s.output.as_str());
        if mode == "ask" {
            crate::notes::visible_answer(out)
        } else {
            out
        }
    }
    pub(super) fn can_ask(&self) -> bool {
        !self.session.queued.contains_key("ask")
            && !self.streams.contains_key("final")
            && self.busy.is_none()
            && !self.session.finishing
    }
    pub(super) fn question_state(&self, cx: &App) -> workspace::QuestionDraft {
        workspace::QuestionDraft {
            request_id: None,
            text: self.get("question", cx),
            image: self.session.image.clone(),
            reply: self.reply,
            account: self.prefs.account.clone(),
            model: self.get("ask_model", cx),
        }
    }
    // The pointer can stay in the list while its last timed item is pinned or replaced.
    pub(super) fn reading_hints(&self) -> bool {
        (self.hover || self.session.timers_paused)
            && self.hints.iter().any(|h| !h.hidden && !h.pinned)
    }

    fn hold_presentation(&self) -> bool {
        self.hover && (!self.session.held_hints.is_empty() || self.hints.iter().any(|h| !h.hidden))
    }

    pub(super) fn retire_addressed(&mut self) {
        for answer in self.session.addressed.drain(..) {
            if answer.valid(&self.turns)
                && let Some(h) = self.hints.iter_mut().find(|h| h.hint_id == answer.hint_id)
                && !h.pinned
                && h.text == answer.text
            {
                h.hidden = true;
            }
        }
    }
    pub(super) fn missed_hint(&mut self, now: Instant) {
        self.session.hint_misses = self.session.hint_misses.saturating_add(1);
        if self.recording && self.prefs.automatic && self.session.hint_misses < 3 {
            self.session.retry_hint_at =
                Some(now + Duration::from_secs(u64::from(self.session.hint_misses) * 5));
        } else {
            self.session.retry_hint_at = None;
            self.session.failed.push("hint");
        }
        self.message = t("Could not read hints.").into();
    }

    pub(super) fn hint_blocked(&mut self, kind: &'static str, reason: &'static str) {
        if self.session.hint_block != Some(reason) {
            self.session.hint_block = Some(reason);
            self.log_fields(json!({"kind":kind,"mode":"hint","reason":reason,"phase":self.topics.memory["phase"]}));
        }
    }
    pub(super) fn switch_analysis_model(&mut self, hint: bool) {
        self.session.hint_cache = Default::default();
        self.session.socket = Default::default();
        let mode = if hint { "hint" } else { "memory" };
        self.session.active.remove(mode);
        self.session.queued.remove(mode);
        self.streams.remove(mode);
        self.session.failed.retain(|v| *v != mode);
        if hint {
            if let Some(run) = self.session.hint_run.take() {
                run.discard(&mut self.hints);
            }
            self.session.held_hints.clear();
            self.session.hint_misses = 0;
            self.session.retry_hint_at = None;
            self.session.hint_due = Some(self.ms());
        } else {
            self.session.analysis_misses = 0;
            self.session.retry_analysis_at = None;
            self.session.memory_due = self.ms();
        }
    }
    fn interim_due(&self, preview: &str) -> bool {
        self.prefs.listen
            && remote_preview(preview)
            && self.ms().saturating_sub(self.session.preview_ms) >= self.prefs.pace(7000)
            && self.session.last_preview != preview
    }
    fn hint_interval(&self, cx: &App) -> u64 {
        self.prefs.pace(
            self.get("hint_seconds", cx)
                .parse::<u64>()
                .unwrap_or(15)
                .clamp(3, 3600)
                * 1000,
        )
    }

    pub(super) fn hint_status(&self, cx: &App) -> String {
        let now = self.ms();
        if self.session.failed.contains(&"hint") {
            return tr("Failed", "Błąd").into();
        }
        if !self.prefs.automatic {
            return tr("Manual", "Ręcznie").into();
        }
        if self.session.retry_hint_at.is_some() {
            return tr("Retrying", "Ponawiam").into();
        }
        if self.meter["interrupted"] == true {
            return tr("Overlap", "Nakładanie").into();
        }
        let preview = self.meter["preview"].as_str().unwrap_or_default();
        if preview.lines().any(|l| l.starts_with("Ja · ")) {
            return tr("Speaking", "Mówisz").into();
        }
        if self.session.hint_block == Some("budget") {
            return tr("Waiting", "Oczekuję").into();
        }
        if !preview.is_empty() && self.session.hint_block == Some("preview") {
            return tr("Listening", "Słucham").into();
        }
        if self.prefs.metrics {
            let at = self.session.hint_due.or_else(|| {
                (self.session.hinted != self.transcript)
                    .then(|| self.last_hint + self.hint_interval(cx))
            });
            if let Some(ms) = at.filter(|at| *at > now) {
                return format!("{} s", (ms - now).div_ceil(1000));
            }
        }
        tr("Listening", "Słucham").into()
    }
    fn hints_ready(&self) -> bool {
        !self.session.failed.contains(&"hint")
            && self
                .session
                .retry_hint_at
                .is_none_or(|at| Instant::now() >= at)
    }

    pub(super) fn has_meeting_speech(&self) -> bool {
        self.lines
            .iter()
            .rev()
            .any(|line| !line.trim().is_empty() && !live::muted_line(line))
    }
    pub(super) fn automate(&mut self, dt: Duration, w: &mut Window, cx: &mut Context<Self>) {
        if !self.session.addressed.is_empty() {
            self.retire_addressed();
            cx.notify();
        }
        if !self.hold_presentation() && !self.session.held_hints.is_empty() {
            let mut topics = self.topics.clone();
            let ms = self.ms();
            for (raw, mut run) in std::mem::take(&mut self.session.held_hints) {
                let outcome =
                    if run.goal == self.get("goal", cx) && self.recording && self.busy.is_none() {
                        run.echoes.extend(hints::spoken(&self.transcript));
                        run.publish(&raw, &mut topics, &mut self.hints, ms)
                    } else {
                        run.discard(&mut self.hints);
                        "stale"
                    };
                self.log_hint(&run, outcome);
            }
            if let Err(e) = self.commit_topics(topics, cx) {
                self.message = e;
            }
            cx.notify();
        }
        if !self.reading_hints() && !self.paused && self.recording {
            let mut expired = false;
            for h in &mut self.hints {
                if !h.hidden && !h.pinned {
                    h.remaining = h.remaining.saturating_sub(dt);
                    h.hidden = h.remaining.is_zero();
                    if h.hidden && h.record.is_some() {
                        opportunities::change(&mut self.topics, h, Stage::Unaddressed);
                        expired = true;
                    }
                }
            }
            if expired {
                if let Err(e) = self.save_topics(cx) {
                    self.message = e;
                }
                cx.notify();
            }
        }
        if self.busy.is_some() || self.session.finishing && !self.streams.is_empty() {
            return;
        }
        let mut mode = None;
        if self.session.finishing {
            if std::mem::take(&mut self.session.pending_repair) {
                self.review(
                    crate::quality::Action::Repair {
                        settings: self.config(cx),
                        latest: true,
                        id: None,
                    },
                    w,
                    cx,
                );
                return;
            }
            if self.prefs.analysis
                && self.transcript != self.session.initial_text
                && (self.prefs.automatic || self.prefs.auto_notes)
                && self.has_meeting_speech()
                && self.last_analysis != self.transcript
                && !self.session.failed.contains(&"memory")
            {
                mode = Some("memory");
            } else if std::mem::take(&mut self.end_after)
                && self.has_meeting_speech()
                && (self.meter["revision"].as_u64().unwrap_or_default() > 0
                    || self.transcript != self.session.initial_text)
            {
                mode = Some("final");
            } else {
                self.session.finishing = false;
                self.select_saved_notes(cx);
                if self.summary.is_empty()
                    && !self.topics.topics.is_empty()
                    && let Some(id) = &self.id
                    && let Err(error) = crate::export_live_notes(&self.backend, id)
                {
                    self.message = error;
                }
                self.session.socket = Default::default();
                self.set("pair", "", w, cx);
                let mut title = self.get("title", cx);
                if title.trim().is_empty() && !self.session.suggested.is_empty() {
                    let new = self.session.suggested.clone();
                    match crate::rename_meeting(
                        &self.backend,
                        self.id.clone().unwrap(),
                        new.clone(),
                    ) {
                        Ok(()) => {
                            title = new;
                            self.refresh(w, cx);
                        }
                        Err(e) => self.message = e,
                    }
                }
                if title.trim().is_empty() {
                    title = self.meeting_heading(cx);
                }
                self.set("title", title.clone(), w, cx);
                self.set("title_edit", title, w, cx);
                self.session.rename = true;
                cx.notify();
                return;
            }
        } else if self.recording && !self.paused && self.prefs.analysis {
            let ms = self.ms();
            let preview = self.meter["preview"].as_str().unwrap_or_default();
            if !preview.is_empty()
                && !self.prefs.account.is_empty()
                && self.session.socket_account.is_empty()
                && self.prefs.automatic
                && crate::notes::provider(&self.get("hint_model", cx)) == "openai"
                && let Some(id) = &self.id
            {
                self.session.socket_account = self.prefs.account.clone();
                let socket = self.session.socket.clone();
                let profile = self.prefs.account.clone();
                let dir = self.backend.root.join(id);
                self.runtime
                    .spawn(async move { socket.warm(dir, profile).await });
            }
            if preview.is_empty() || !remote_preview(preview) {
                self.session.preview_ms = ms;
                self.session.last_preview.clear();
            }
            let focus = hint_focus(&self.turns, preview, self.session.hint_requested)
                .filter(|_| self.lines.last().is_none_or(|line| !live::muted_line(line)));
            let mixed = focus.is_some();
            let fresh_comment = focus.is_some_and(|row| {
                self.prefs.listen
                    && self.session.commentary_sent != Some(row.turn_id)
                    && row.visible().split_whitespace().count() >= 4
                    && !actions::question_mark(row.visible())
                    && row.span.is_some_and(|s| {
                        ms.saturating_sub(s.end) >= self.prefs.pace(900)
                            && ms.saturating_sub(s.end) < 20000
                    })
                    && !preview.lines().any(|l| l.starts_with("Ja · "))
            });
            let interim = self.interim_due(preview);
            let due = self.session.qa_due.is_some()
                || if mixed {
                    fresh_comment
                        || self.session.hint_requested
                        || self.session.retry_hint_at.is_some()
                } else {
                    self.session.urgent
                        || self.session.hint_requested
                        || interim
                        || self.session.retry_hint_at.is_some()
                        || self.session.hint_due.map_or_else(
                            || {
                                ms.saturating_sub(self.last_hint) >= self.hint_interval(cx)
                                    && (self.session.hinted != self.transcript)
                            },
                            |at| {
                                ms >= at
                                    && (board::overlap(&self.turns)
                                        || preview.is_empty()
                                        || self.prefs.listen && remote_preview(preview))
                            },
                        )
                };
            let waiting_preview =
                !mixed && self.session.hint_due.is_some_and(|at| ms >= at) && !due;
            let changed = self.has_meeting_speech() && self.last_analysis != self.transcript;
            let manual = self.get("manual", cx);
            if self.session.observed_note.as_ref() != Some(&manual) {
                if self.session.observed_note.is_some() {
                    self.session.note_due = Some(ms + 700);
                }
                self.session.observed_note = Some(manual);
            }
            let note_due = self.session.note_due.is_some_and(|at| ms >= at);
            if (self.prefs.auto_notes || self.prefs.automatic || self.session.hint_requested)
                && (changed && ms >= self.session.memory_due || note_due)
                && !self.session.failed.contains(&"memory")
                && self
                    .session
                    .retry_analysis_at
                    .is_none_or(|t| Instant::now() >= t)
                && !self.streams.contains_key("memory")
            {
                self.session.memory_due = ms + self.prefs.pace(5000);
                self.automatic_request("memory", w, cx);
            }
            if self.prefs.automatic || self.session.hint_requested {
                // Each automatic launch spends 15 s of budget. Short bursts
                // can borrow up to a minute, with one slot reserved for questions.
                let debt = self.session.hint_budget_ms.saturating_sub(ms);
                let budget = self.session.hint_requested
                    || debt
                        <= self
                            .prefs
                            .pace(if self.session.urgent { 45000 } else { 30000 });
                if waiting_preview {
                    self.hint_blocked("hint_deferred", "preview");
                } else if due && (self.has_meeting_speech() || interim) {
                    if self.meter["interrupted"] == true
                        && !board::overlap(&self.turns)
                        && !self.session.hint_requested
                        && (!interim || mixed)
                    {
                        self.hint_blocked("hint_deferred", "overlap");
                    } else if !budget {
                        self.hint_blocked("hint_deferred", "budget");
                    } else if !self.hints_ready() {
                        self.hint_blocked(
                            "hint_deferred",
                            if self.session.failed.contains(&"hint") {
                                "failed"
                            } else {
                                "retry"
                            },
                        );
                    } else if self.streams.contains_key("hint") {
                        self.hint_blocked("hint_deferred", "busy");
                    } else {
                        mode = Some("hint");
                    }
                }
            }
        }
        if let Some(mode) = mode {
            self.automatic_request(mode, w, cx);
        }
    }

    fn automatic_request(&mut self, mode: &'static str, w: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = self.request(mode, w, cx) {
            self.session.failed.push(mode);
            self.message = e;
            cx.notify();
        }
    }
    pub(super) fn request(
        &mut self,
        mode: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.request_with(mode, None, w, cx)
    }
    pub(super) fn request_with(
        &mut self,
        mode: &'static str,
        retry: Option<workspace::QuestionDraft>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if !self.prefs.analysis {
            return Err(t(
                "Analysis is off. Enable it in Models and account to ask questions via the API.",
            )
            .into());
        }
        if matches!(mode, "hint" | "memory")
            && !self.has_meeting_speech()
            && !(mode == "memory" && self.session.note_due.is_some())
            && !(mode == "hint"
                && self.meter["preview"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty()))
        {
            if mode == "hint" {
                self.hint_blocked("hint_skipped", "no_turn");
            }
            self.session.hint_requested = false;
            return Err(t("Wait for the first complete turn.").into());
        }
        let id = self
            .id
            .clone()
            .ok_or(tr("Open a meeting.", "Otwórz spotkanie."))?;
        if self.busy.is_some()
            || mode == "final" && !self.streams.is_empty()
            || self.streams.contains_key("final")
        {
            return Ok(());
        }
        if mode == "ask" && !self.can_ask() {
            return Ok(());
        }
        if self.streams.contains_key(mode) {
            if mode == "hint" {
                self.hint_blocked("hint_deferred", "busy");
            }
            let queued = if mode == "ask" {
                Some(self.take_question(&id, retry, w, cx)?)
            } else {
                None
            };
            self.session.queued.insert(mode, queued);
            return Ok(());
        }
        let submitted = (mode == "ask")
            .then(|| self.take_question(&id, retry, w, cx))
            .transpose()?;
        let question = submitted
            .as_ref()
            .map(|q| q.text.clone())
            .unwrap_or_default();
        let image = submitted
            .as_ref()
            .and_then(|q| q.image.as_ref())
            .map(|img| STANDARD.encode(img));
        if matches!(mode, "memory" | "hint") {
            self.save_topics(cx)?;
        }
        let snapshot = self.transcript.clone();
        let (batch, first, cursor, more) = if mode == "memory" {
            let (batch, mut first, cursor, more) =
                batch(&snapshot, &self.turns, &self.topics.memory);
            let refresh = std::mem::take(&mut self.session.refresh_board);
            self.session.update_highlights = refresh || self.prefs.auto_notes;
            if refresh {
                first = first.saturating_sub(3);
            } else if first == cursor.len() && self.session.note_due.is_none() {
                self.last_analysis = snapshot.clone();
                return Ok(());
            }
            (batch, first, cursor, more)
        } else {
            (vec![], 0, vec![], false)
        };
        let focus = if mode == "ask" {
            question.clone()
        } else {
            self.focus_terms(cx)
        };
        let priority = self.session.priority.clone();
        let requested =
            matches!(mode, "memory" | "hint") && self.session.hint_requested && priority.is_empty();
        let wait_ms = self
            .session
            .waiting
            .remove(mode)
            .filter(|_| !requested)
            .map(|from| self.ms().saturating_sub(from));
        self.session.next_request += 1;
        let tag = RequestTag {
            meeting_generation: self.generation,
            request_id: self.session.next_request,
            snapshot_revision: self.session.revision,
        };
        let guidance = if mode == "hint" {
            let Some(data) = self.guidance(priority, requested, cx) else {
                return Ok(());
            };
            let now = self.ms();
            if !requested {
                self.session.hint_budget_ms =
                    self.session.hint_budget_ms.max(now) + self.prefs.pace(15000);
            }
            if let Some(run) = &mut self.session.hint_run {
                run.timing = crate::diagnostics::HintTiming::start(
                    tag.request_id,
                    now,
                    wait_ms,
                    self.session.latest_change_ms,
                );
            }
            data
        } else if mode == "memory" {
            json!({"minuta":self.mic_state()})
        } else {
            Value::Null
        };
        let mut active = self
            .hints
            .iter()
            .filter(|h| {
                !h.hidden
                    && !h.pinned
                    && !self
                        .session
                        .addressed
                        .iter()
                        .any(|a| a.hint_id == h.hint_id)
            })
            .map(|h| (h.hint_id, h.text.clone(), h.intent.clone()))
            .collect::<Vec<_>>();
        if mode == "memory" {
            active.extend(self.include_waiting());
        }
        let sent = Sent {
            tag,
            rows: self.turns.clone(),
            mode,
            snapshot,
            before: self.topics.topics.clone(),
            goal: self.get("goal", cx),
            active,
            first,
            cursor,
            more,
        };
        let mut extra = self.extra(&sent, batch, image, &focus, guidance);
        extra.manual = self.get("manual", cx);
        if mode == "hint" {
            extra.meeting_context = self.get("context", cx);
            extra.hint_cache = Some(self.session.hint_cache.clone());
        }
        extra.diagnostics = json!({"selected":{"speech":self.get("speech",cx),"memory":self.get("memory_model",cx),"hint":self.get("hint_model",cx),"final":self.get("final_model",cx)}});
        // Keep the full evidence locally. Continuations need the current subject,
        // recent facts and stable ids, not a growing archive of quotes.
        for topic in &mut extra.topics {
            topic.fields.remove("timeline");
            if topic.related.len() > 3 {
                topic.related.drain(..topic.related.len() - 3);
            }
        }
        if mode == "memory" {
            extra.skip_highlights = !self.session.update_highlights;
            self.session.observed_note = Some(extra.manual.clone());
            self.session.note_due = None;
        }
        let field = format!("{mode}_model");
        let model = self.get(&field, cx);
        extra.effort = self.prefs.effort(&field, &model).to_owned();
        if (self.recording || self.session.finishing)
            && matches!(mode, "memory" | "ask" | "hint")
            && crate::notes::provider(&model) == "openai"
        {
            if self.session.socket_account != self.prefs.account {
                self.session.socket = Default::default();
                self.session.socket_account = self.prefs.account.clone();
            }
            let end = if mode == "memory" {
                sent.cursor.len()
            } else {
                sent.rows.len()
            };
            let start = match mode {
                "ask" if model == self.get("memory_model", cx) => {
                    history_start(&sent.snapshot, 48_000)
                }
                // Keep recovery context for a seed. Socket forks trim to the actual board checkpoint.
                "hint" if model == self.get("memory_model", cx) => {
                    history_start(&sent.snapshot, 6_000).min(end.saturating_sub(12))
                }
                "hint" | "ask" => history_start(&sent.snapshot, 6_000),
                _ => end.saturating_sub(12).min(sent.first),
            }
            .min(end);
            let recent = turns(&sent.snapshot, &sent.rows[..end], start);
            extra.live = Some((
                self.session.socket.clone(),
                self.backend.root.join(&id),
                recent,
            ));
        }
        let request = crate::Request {
            snapshot: sent.snapshot.clone(),
            request_id: submitted.as_ref().and_then(|q| q.request_id.clone()),
            glossary: actions::entries(&self.get("words", cx)),
            account: self.prefs.account.clone(),
            model,
            mode: mode.into(),
            prompt: if mode == "memory" {
                self.get("summary_prompt", cx)
            } else {
                self.get(&format!("{mode}_prompt"), cx)
            },
            previous: self.summary.clone(),
            question,
            extra,
            reply_to: submitted.as_ref().and_then(|q| q.reply),
            after: !self.recording,
        };
        if mode == "ask" {
            self.ui.answer_scroll.scroll_to_bottom();
            self.session.active_question = submitted;
        }

        self.launch_request(id, request, sent, wait_ms, w, cx);
        Ok(())
    }
    pub(super) fn take_question(
        &mut self,
        id: &str,
        retry: Option<QuestionDraft>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<QuestionDraft> {
        if let Some(e) = &self.session.questions_error {
            return Err(e.clone());
        }
        let fresh = retry.is_none();
        let mut draft = retry.unwrap_or_else(|| self.question_state(cx));
        if draft.text.trim().is_empty() {
            return Err(t("Enter a question.").into());
        }
        if !self.has_meeting_speech() && draft.image.is_none() {
            if self.recording {
                return Err(t("Wait for the first complete turn or add an image.").into());
            }
            if self.summary.is_empty() && !self.questions.iter().any(|q| q.answer.is_some()) {
                return Err(t("No meeting content. Add an image to your question.").into());
            }
        }
        if draft.account.is_empty()
            || draft.model.is_empty()
            || self.prefs.account != draft.account
            || self.get("ask_model", cx) != draft.model
        {
            return Err(t("Choose an account and a model for questions.").into());
        }
        draft.request_id.get_or_insert_with(|| {
            format!(
                "{}-{}",
                id,
                chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
            )
        });
        self.session
            .failed_questions
            .retain(|q| q.request_id != draft.request_id);
        if fresh {
            self.set("question", "", w, cx);
            self.session.image = None;
            self.reply = None;
        }

        Ok(draft)
    }
    fn focus_terms(&self, cx: &App) -> String {
        let mut terms = vec![self.get("goal", cx)];
        if terms[0].is_empty() {
            terms.push(
                self.topics.memory["purpose"]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
            );
        }
        terms.push(
            self.topics.memory["focus"]
                .as_str()
                .unwrap_or_default()
                .into(),
        );
        for topic in self.topics.topics.iter().filter(|t| conversation::open(t)) {
            terms.push(topic.title.clone());
            if let Some(intent) = topic.fields.get("intent").and_then(Value::as_str) {
                terms.push(intent.into())
            }
            terms.extend(
                topic
                    .fields
                    .get("gaps")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned),
            );
        }
        terms.join(" ")
    }
    fn mic_state(&self) -> Value {
        let count = self
            .lines
            .iter()
            .rev()
            .take(12)
            .filter(|line| actions::split_line(line).1 == "Ja")
            .count();
        json!({"microphone_active":count>0,"local_turn_count":count})
    }
    fn guidance(&mut self, priority: String, requested: bool, cx: &App) -> Option<Value> {
        let qa = self
            .session
            .qa_due
            .or_else(|| self.questions.iter().rposition(|q| q.answer.is_some()))
            .filter(|_| self.prefs.use_qa)
            .and_then(|i| {
                self.questions
                    .get(i)
                    .filter(|q| q.answer.is_some())
                    .map(|q| (i, q))
            })
            .map(|(i, q)| {
                let id = q
                    .topic_id
                    .as_deref()
                    .filter(|id| {
                        self.topics
                            .topics
                            .iter()
                            .any(|t| t.fields.get("id").is_some_and(|v| v == id))
                    })
                    .unwrap_or_default();
                (i, id.to_owned())
            });
        let explore = self.session.qa_due.is_some() && self.prefs.use_qa;
        let prior = self
            .hints
            .iter()
            .filter(|h| !h.hidden && !h.pinned)
            .map(|h| (h.hint_id, h.clone()))
            .collect::<Vec<_>>();
        let current = prior
            .iter()
            .enumerate()
            .map(|(i, (_, h))| {
                let mut data = self::snapshot(h);
                data["index"] = json!(i);
                data
            })
            .collect::<Vec<_>>();
        let preview = self.meter["preview"].as_str().unwrap_or_default().trim();
        let audible = if self.prefs.voice_commands {
            // In-progress microphone drafts have no confirmed end timestamp.
            std::borrow::Cow::Owned(
                preview
                    .lines()
                    .filter(|l| {
                        !l.split_once(" · ")
                            .is_some_and(|(name, _)| live::local(name))
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        } else {
            live::meeting_speech(preview)
        };
        let preview = audible.trim();
        if self.prefs.voice_commands && preview.is_empty() && !self.has_meeting_speech() {
            self.session.hint_requested = false;
            self.hint_blocked("hint_skipped", "no_turn");
            return None;
        }
        let commentary = hint_focus(&self.turns, preview, requested)
            .filter(|_| {
                self.lines
                    .last()
                    .is_none_or(|line| actions::split_line(line).1 == "Ja")
            })
            .filter(|_| priority.is_empty() && !self.session.finishing);
        let interim = if commentary.is_none()
            && !self.session.finishing
            && (self.session.hint_requested || self.interim_due(preview))
        {
            preview
                .chars()
                .skip(preview.chars().count().saturating_sub(2000))
                .collect::<String>()
        } else {
            String::new()
        };
        let listening = !self.session.finishing
            && priority.is_empty()
            && self.prefs.listen
            && (self.topics.memory["phase"] == "listening" || !interim.is_empty());
        let reword = requested && !prior.is_empty();
        let explicitly_requested = requested;
        let requested = requested || explore;

        self.session.retry_hint_at = None;
        self.session.priority.clear();
        self.session.hint_requested = false;
        let direct = std::mem::take(&mut self.session.urgent) && commentary.is_none();
        self.session.hint_due = None;
        self.last_hint = self.ms();
        self.session.hinted = self.transcript.clone();
        if !interim.is_empty() {
            self.session.preview_ms = self.ms();
            self.session.last_preview = preview.into();
        }
        let overlapping = board::overlap(&self.turns);
        let mut audible_lines = self.lines.iter().rev().filter(|l| !live::muted_line(l));
        let last = audible_lines.next();
        let prior_line = audible_lines.next();
        let user_last = !overlapping
            && (self.meter["interrupted"] == true
                || self.session.interrupted
                || last.is_some_and(|l| actions::split_line(l).1 == "Ja"));
        let coach = commentary.is_some_and(|r| {
            requested
                || self.prefs.listen
                    && self.meter["interrupted"] != true
                    && !actions::question_mark(r.visible())
        });
        if !coach
            && (self.session.finishing
                || user_last && !requested && interim.is_empty()
                || self.quiet() && !requested && !direct && priority.is_empty() && !listening)
        {
            self.hint_blocked(
                "hint_skipped",
                if self.session.finishing {
                    "finishing"
                } else if user_last {
                    "user_turn"
                } else {
                    "quiet"
                },
            );
            return None;
        }
        self.session.qa_due = None;
        let mut echoes = hints::spoken(&self.transcript);
        echoes.extend(hints::spoken(&interim));
        if self.prefs.use_qa
            && let Some(q) = self.questions.iter().rev().find(|q| q.answer.is_some())
        {
            echoes.insert(hint_key(&q.question));
        }
        self.session.hint_block = None;
        self.session.hint_notice = None;
        if coach {
            self.session.commentary_sent = commentary.map(|r| r.turn_id);
        }
        self.session.hint_run = Some(hints::HintRun {
            commentary: coach,
            qa,
            prior,
            priority: priority.clone(),
            invited: overlapping || coach || requested || listening || direct,
            skip_reply: !direct
                && last.is_some_and(|l| {
                    actions::split_line(l).1 == "Ja"
                        || prior_line.is_some_and(|p| {
                            let (_, speaker, words) = actions::split_line(p);
                            speaker == "Ja" && actions::question_mark(words)
                        })
                }),
            requested: explicitly_requested || !priority.is_empty(),
            reword,
            echoes,
            goal: self.get("goal", cx),
            ..Default::default()
        });

        let models = ["memory_model", "hint_model"].map(|field| {
            let model = self.get(field, cx);
            let mode = field.trim_end_matches("_model");
            let effort =
                crate::notes::effort::resolve(&model, mode, self.prefs.effort(field, &model));
            let tasks = self.meter["costs"]["tasks"].as_array().map(Vec::as_slice).unwrap_or_default();
            let cache = billing::cache_rate(tasks,mode);
            let last = tasks.iter()
                .find(|task| task["mode"] == mode && task["model"] == model)
                .map(|task| &task["timing"]["last"]["total_ms"]);
            json!({"task":mode,"model":model,"effort":effort.unwrap_or("default"),"last_ms":last,"input_cache_rate":cache})
        });
        let mut minuta = self.mic_state();
        minuta["models"] = json!(models);
        minuta["elapsed_ms"] = json!(self.ms());
        minuta["automatic_hints"] = json!(self.prefs.automatic);
        minuta["live_notes"] = json!(self.prefs.auto_notes);
        minuta["transcription"] = json!(self.get("speech", cx));
        Some(json!({
            "recent_evidence":self.turns.iter().zip(self.lines.iter()).rev().filter(|(_,l)|!live::muted_line(l)).take(3).map(|(r,_)|json!({"turn_id":r.turn_id,"text":r.visible()})).collect::<Vec<_>>(),
            "commentary":commentary.map(|r|json!({"turn_id":r.turn_id,"text":r.visible()})),
            "direct":direct && !requested && !self.session.finishing,
            "priority":priority,"interim":interim,
            "qa_refresh":explore,"requested":explicitly_requested,"while_listening":listening,
            "opportunities": opportunities::pending(&self.topics).take(12).map(|(_,r)|json!({"state":r["state"],"topic":r["id"],"kind":r["kind"],"intent":r["intent"],"text":r["text"]})).collect::<Vec<_>>(),
            "current":current,"reword":reword,"pinned":self.topics.memory["pins"],
            "dismissed":self.topics.memory["dismissed"],
            "resolved":self.topics.memory["resolved_hints"],
            "minuta":minuta
        }))
    }
    fn extra(
        &self,
        sent: &Sent,
        batch: Vec<Value>,
        image: Option<String>,
        focus: &str,
        guidance: Value,
    ) -> crate::notes::Extra {
        let mode = sent.mode;
        let context = if mode == "memory" {
            std::borrow::Cow::Owned(
                batch
                    .iter()
                    .filter_map(|t| t["text"].as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        } else {
            live::meeting_speech(&self.transcript)
        };
        let memory = &self.topics.memory;
        let history = memory["history"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        crate::notes::Extra {
            image,
            spoken_notes: memory["spoken_notes"].clone(),
            goal: sent.goal.clone(),
            context: json!({"phase":memory["phase"],"focus":memory["focus"],"role":memory["role"],"purpose":memory["purpose"]}),
            requirements: if matches!(mode, "ask" | "hint" | "memory") {
                documents::excerpts(&self.session.files, focus, &context)
            } else {
                vec![]
            },
            topics: sent.before.clone(),
            turns: batch,
            first_new: sent.first,
            guidance,
            recent_hints: history
                .iter()
                .rev()
                .filter(|h| h["at"].is_u64())
                .take(12)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .filter_map(|h| {
                    let text = h["text"].as_str()?.chars().take(480).collect::<String>();
                    Some(match h["intent"].as_str().filter(|i| !i.is_empty()) {
                        Some(intent) => format!("{text} [{intent}]"),
                        None => text,
                    })
                })
                .collect(),
            active_hints: sent
                .active
                .iter()
                .enumerate()
                .map(|(index, (id, text, intent))| {
                    let mut data = json!({"index":index,"text":text,"intent":intent});
                    if let Some(h) = self.hints.iter().find(|h| h.hint_id == *id) {
                        data["topic"] = json!(h.topic);
                        data["kind"] = json!(h.kind);
                    }
                    data
                })
                .collect(),
            last_qa: self
                .session
                .hint_run
                .as_ref()
                .and_then(|run| run.qa.as_ref())
                .filter(|_| mode == "hint" && self.prefs.use_qa)
                .and_then(|(i, topic)| self.questions.get(*i).map(|q| (i, topic, q)))
                .map(|(i, topic, q)| {
                    format!(
                        "qa={i} topic={}\nPrivate question: {}\nAI hypothesis: {}",
                        topic,
                        q.question.chars().take(350).collect::<String>(),
                        q.answer
                            .as_deref()
                            .unwrap_or_default()
                            .chars()
                            .take(1050)
                            .collect::<String>()
                    )
                }),
            ..Default::default()
        }
    }
    fn launch_request(
        &mut self,
        id: String,
        request: crate::Request,
        sent: Sent,
        wait_ms: Option<u64>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = sent.mode;
        let model = request.model.clone();
        let after = request.after && mode == "ask";
        let (tx, rx) = mpsc::channel();
        let tx = crate::ReplyStream::new(tx);
        let first_delta = tx.first.clone();
        self.session.active.insert(mode, sent.tag);
        self.streams.insert(mode, Reply::new(rx));
        let start = Instant::now();
        let kind = match mode {
            "memory" => "analysis_started",
            "hint" => "hint_started",
            _ => "request_started",
        };
        let mut event = json!({"kind":kind,"mode":mode,"request_id":sent.tag.request_id,"revision":sent.tag.snapshot_revision});
        event["model"] = json!(model);
        event["effort"] = json!(
            crate::notes::effort::resolve(&model, mode, &request.extra.effort).unwrap_or("default")
        );
        if mode == "hint"
            && let Some(run) = &self.session.hint_run
        {
            let trigger = if run.requested {
                "manual"
            } else if run.commentary {
                "commentary"
            } else if request.extra.guidance["direct"] == true {
                "direct"
            } else if request.extra.guidance["while_listening"] == true {
                "listening"
            } else {
                "automatic"
            };
            event["trigger"] = json!(trigger);
        }
        self.log_fields(event);
        self.task(
            w,
            cx,
            |b| async move {
                let reply = crate::assist(&b, id.clone(), request, tx).await;
                let questions = (mode == "ask" && !after)
                    .then(|| store::folder(&b.root, &id).and_then(|dir| store::questions(&dir)));
                let elapsed = start.elapsed().as_millis() as u64;
                let first_ms = first_delta
                    .get()
                    .map_or(elapsed, |t| t.duration_since(start).as_millis() as u64);
                if reply.is_ok()
                    && let Ok(sample) = serde_json::from_value(
                        json!({"wait_ms":wait_ms,"first_ms":first_ms,"total_ms":elapsed}),
                    )
                {
                    let _ = crate::record_timing(
                        &b,
                        id,
                        if after { "followup" } else { mode }.into(),
                        model,
                        sample,
                    );
                }
                Ok((reply, questions))
            },
            move |v, r, w, cx| {
                if !v.owns(&sent) {
                    return;
                }
                let current = sent.tag.snapshot_revision == v.session.revision;
                let reply = r.and_then(|(reply, questions)| {
                    if current && let Some(questions) = questions {
                        match questions {
                            Ok(rows) => {
                                if v.recording
                                    && v.prefs.use_qa
                                    && v.prefs.automatic
                                    && reply.is_ok()
                                    && let Some(draft) = &v.session.active_question
                                    && draft.request_id.is_some()
                                    && let Some(i) = rows.iter().position(|q| {
                                        q.request_id == draft.request_id && q.answer.is_some()
                                    })
                                {
                                    v.session.qa_due = Some(i);
                                }
                                v.questions = rows;
                                v.ui.answer_scroll.scroll_to_bottom();
                            }
                            Err(e) => {
                                v.session.questions_error = Some(e.clone());
                                v.message = e;
                            }
                        }
                    }
                    reply
                });
                if reply.is_err() && v.uses_plan() {
                    let profile = &v.prefs.account;
                    v.accounts["chatgpt"][profile] =
                        crate::chatgpt::status(&v.backend.root, profile);
                }
                if current && let Err(e) = &reply {
                    v.message = e.clone();
                }
                v.complete(sent, reply, w, cx);
                if let Some(queued) = v.session.queued.remove(mode) {
                    if v.busy.is_none() && !v.session.finishing {
                        match v.request_with(mode, queued.clone(), w, cx) {
                            Ok(()) => return,
                            Err(e) => v.message = e,
                        }
                    }
                    if let Some(q) = queued {
                        v.session.failed_questions.push(q);
                    }
                }
            },
        );
    }
    fn owns(&self, sent: &Sent) -> bool {
        self.generation == sent.tag.meeting_generation
            && self.session.active.get(sent.mode) == Some(&sent.tag)
    }
    fn log_hint(&mut self, run: &hints::HintRun, outcome: &'static str) {
        if run.requested {
            self.session.hint_notice = match outcome {
                "silent" => Some("No suggestion from the model this time."),
                "filtered" => Some("No new hint matched the conversation."),
                _ => None,
            };
        }
        if let Some(id) = &self.id {
            run.timing
                .record(&self.backend.root, id, run.requested, outcome);
        }
    }
    fn complete(
        &mut self,
        sent: Sent,
        r: Result<crate::AssistReply>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = sent.mode;

        if !self.owns(&sent) {
            return;
        }
        self.session.active.remove(mode);
        let Some(stream) = self.streams.remove(mode) else {
            return;
        };
        if mode == "ask" {
            self.session.document_revision += 1;
        }
        let start = stream.started;
        let kind = if r.is_ok() {
            "request_finished"
        } else {
            "request_failed"
        };
        self.log_fields(json!({"kind":kind,"mode":mode,"request_id":sent.tag.request_id,"revision":sent.tag.snapshot_revision,"duration_ms":start.elapsed().as_millis() as u64}));
        self.session
            .elapsed
            .insert(mode, start.elapsed().as_millis() as u64);
        let run = if mode == "hint" {
            self.session.hint_run.take().map(|mut run| {
                run.timing.complete();
                run
            })
        } else {
            None
        };
        let stale = sent.tag.snapshot_revision != self.session.revision
            || matches!(mode, "memory" | "hint")
                && (sent.goal != self.get("goal", cx) || !sent.compatible(&self.turns));
        if stale {
            if mode == "memory" {
                self.session.socket.invalidate();
            }
            if let Some(run) = run {
                run.discard(&mut self.hints);
                self.log_hint(&run, "stale");
            }
            if mode == "ask" {
                self.session.active_question = None;
            }
            self.session.memory_due = self.ms();
            return;
        }
        let Ok(reply) = r else {
            if let Some(run) = run {
                run.discard(&mut self.hints);
                self.log_hint(&run, "failed");
            }
            self.session.failed.push(mode);
            if mode == "ask" {
                if let Some(q) = self.session.active_question.take() {
                    self.session.failed_questions.push(q);
                }
                if !self.recording
                    && self.busy.is_none()
                    && !self.session.queued.contains_key("ask")
                {
                    self.reload(w, cx);
                }
            }
            return;
        };
        self.session.failed.retain(|name| *name != mode);
        match mode {
            "ask" => {
                self.session.active_question = None;
                if !self.recording
                    && self.busy.is_none()
                    && !self.session.queued.contains_key("ask")
                {
                    self.reload(w, cx);
                }
            }
            "memory" => {
                self.complete_memory(sent, reply.text, cx);
                self.offer_corrections();
                if self.recording {
                    self.learn(w, cx);
                }
            }
            "hint" => {
                if let Some(run) = run {
                    self.complete_hint(sent, run, reply.text, cx);
                }
            }
            _ => {
                self.summary = reply.text;
                if mode == "final" {
                    if !self.session.finishing {
                        self.session.tab = Tab::Brief;
                    }
                    self.reload(w, cx);
                }
                if let Some(title) = reply.suggested_title {
                    self.session.suggested = title;
                }
            }
        }
    }
    fn complete_memory(&mut self, sent: Sent, text: String, cx: &mut Context<Self>) {
        let mode = sent.mode;
        let mut topics = self.topics.clone();
        let (addressed, corrections) = match merge_memory(
            &mut topics,
            &sent.snapshot,
            &sent.rows,
            &text,
            sent.first..sent.cursor.len(),
            MemoryContext {
                active: &sent.active,
                before: &sent.before,
                notes: self
                    .session
                    .update_highlights
                    .then_some(self.get("manual", cx).as_str()),
            },
        ) {
            Ok(items) => items,
            Err(e) => {
                self.session.socket.invalidate();
                self.session.analysis_misses = self.session.analysis_misses.saturating_add(1);
                if self.recording
                    && (self.prefs.automatic || self.prefs.auto_notes)
                    && self.session.analysis_misses < 3
                {
                    self.session.retry_analysis_at = Some(
                        Instant::now()
                            + Duration::from_secs(u64::from(self.session.analysis_misses) * 5),
                    );
                } else {
                    self.session.failed.push(mode);
                }
                if self.session.hint_requested || self.session.failed.contains(&mode) {
                    self.message = e;
                }
                return;
            }
        };
        self.session.analysis_misses = 0;
        self.session.retry_analysis_at = None;
        for answer in &addressed {
            if answer.valid(&self.turns)
                && let Some(h) = self
                    .hints
                    .iter()
                    .find(|h| h.hint_id == answer.hint_id && h.text == answer.text && !h.pinned)
                && h.record.is_none_or(|i| {
                    opportunities::history(&topics).get(i).is_some_and(|r| {
                        matches!(
                            opportunities::stage(r),
                            Some(Stage::Live | Stage::Pending | Stage::Unaddressed)
                        )
                    })
                })
            {
                hints::remember_resolution(&mut topics, h, answer.turn_id, &answer.quote);
            }
        }
        topics.memory["cursor"] = json!(sent.cursor);
        if self.transcript != sent.snapshot {
            conversation::reconcile_turns(&mut topics, &self.transcript, &self.turns);
        }
        if let Err(e) = self.commit_topics(topics, cx) {
            self.session.failed.push(mode);
            self.message = e;
            return;
        }
        self.log_fields(
            json!({"kind":"analysis_finished","mode":"memory","request_id":sent.tag.request_id,
            "phase":self.topics.memory["phase"],"topics":self.topics.topics.len()}),
        );
        if let Err(e) = self.apply_corrections(corrections, cx) {
            self.message = e;
        }
        self.session.addressed.extend(addressed);
        self.retire_addressed();
        if sent.more {
            self.session.memory_due = self.ms();
            return;
        }
        if self.topics.memory["phase"] == "return"
            && self.session.hinted != self.transcript
            && self.session.hint_due.is_none()
        {
            let now = self.ms();
            self.session.hint_due.get_or_insert(now);
        }
        self.last_analysis = if sent
            .rows
            .iter()
            .map(|r| r.turn_id)
            .eq(self.turns.iter().map(|r| r.turn_id))
        {
            self.transcript.clone()
        } else {
            sent.snapshot
        };
    }
    fn complete_hint(&mut self, sent: Sent, mut run: hints::HintRun, text: String, cx: &App) {
        let mode = sent.mode;
        let records = hints::records(&text);
        if records.is_empty() {
            run.discard(&mut self.hints);
            self.log_hint(&run, "invalid");
            self.missed_hint(Instant::now());
            return;
        }
        run.timing.proposed = records.iter().filter(|v| v["kind"].is_string()).count();
        self.session.hint_misses = 0;
        self.session.retry_hint_at = None;
        if self.message == t("Could not read hints.") {
            self.message.clear();
        }
        let mut topics = self.topics.clone();
        if self.recording && !self.session.stopping && !self.session.finishing {
            run.dismiss(
                &records,
                &sent.rows,
                &self.turns,
                &mut topics,
                &mut self.hints,
            );
        }
        if self.session.finishing || !self.recording || self.session.stopping {
            run.discard(&mut self.hints);
            self.log_hint(&run, "stopped");
        } else if self.hold_presentation() {
            run.timing.held = true;
            self.session.held_hints.push((text, run));
        } else {
            let ms = self.ms();
            let outcome = run.publish(&text, &mut topics, &mut self.hints, ms);
            self.log_hint(&run, outcome);
        }
        if let Err(e) = self.commit_topics(topics, cx) {
            self.session.failed.push(mode);
            self.message = e;
        }
    }
}

#[cfg(test)]
#[path = "hint_replay.rs"]
mod hint_replay;

#[cfg(test)]
mod tests {
    use super::{TranscriptTurn, conversation, json, lifetime, merge_memory, store};
    #[tokio::test]
    #[ignore = "Sends selected read-only excerpts and multilingual examples to configured personal models"]
    async fn multilingual_model_replay() {
        use crate::notes::{Account, Extra, ask};
        let root = std::path::PathBuf::from(std::env::var_os("MINUTA_FIXTURES").unwrap());
        let scratch = tempfile::tempdir().unwrap();
        let account = Account {
            root: scratch.path(),
            profile: "personal",
        };
        let mut errors = vec![];
        for (case, folder, ids) in [
            ("M1", "20261220151129415", &[58, 59, 60, 61, 65][..]),
            ("M3", "20261220164434187", &[7, 8, 9][..]),
            ("M4", "20261220175201149", &[16, 18, 19][..]),
            ("M4-note", "20261220175201149", &[97, 107][..]),
            (
                "M5-bars",
                "20261220223419863",
                &[5, 6, 7, 8, 9, 10, 11, 12, 13][..],
            ),
            ("M5-labels", "20261220223419863", &[129, 130, 133][..]),
            ("M5-cost", "20261220223419863", &[210, 211, 213][..]),
            ("de", "", &[][..]),
            ("cs", "", &[][..]),
        ] {
            let mut active = vec![];
            let mut intents = Vec::new();
            let (text, mut rows) = if folder.is_empty() {
                let (words, hints) = if case == "de" {
                    (
                        [
                            "Okay, gut.",
                            "Starte einen Countdown.",
                            "Notiere bitte, dass der Test 30 Sekunden dauerte.",
                            "Ich habe die Rechnung an Anna geschickt.",
                        ],
                        ["Schicke die Rechnung an Anna.", "Prüfe den Lautsprecher."],
                    )
                } else {
                    (
                        [
                            "Dobře, tak jo.",
                            "Spusť odpočet.",
                            "Zapiš prosím, že test trval 30 sekund.",
                            "Fakturu jsem poslal Anně.",
                        ],
                        ["Pošli fakturu Anně.", "Otestuj reproduktor."],
                    )
                };
                active.extend(hints.map(str::to_owned));
                let text = words
                    .iter()
                    .enumerate()
                    .map(|(i, w)| format!("[00:0{i}] Ja · {w}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let rows = TranscriptTurn::legacy(&text);
                (text, rows)
            } else {
                let dir = root.join(folder);
                let text = std::fs::read_to_string(dir.join("transcript.txt")).unwrap();
                let rows = store::load_turns(&dir, &text).unwrap();
                let (lines, rows): (Vec<_>, Vec<_>) = text
                    .lines()
                    .zip(rows)
                    .filter(|(_, r)| ids.contains(&r.turn_id))
                    .unzip();
                assert_eq!(rows.len(), ids.len());
                if matches!(case, "M3" | "M4" | "M5-labels" | "M5-cost") {
                    let board = store::topics(&dir).unwrap();
                    for item in board.memory["resolved_hints"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|v| v["turn_id"] == *ids.last().unwrap())
                    {
                        active.push(item["text"].as_str().unwrap().to_owned());
                        intents.push(item["intent"].as_str().unwrap_or_default().to_owned());
                    }
                    assert_eq!(active.len(), if case == "M3" { 2 } else { 1 });
                }
                (lines.join("\n"), rows)
            };
            let first = if matches!(case, "M3" | "M4" | "M5-labels" | "M5-cost") {
                rows.len() - 1
            } else {
                0
            };
            let mut context = serde_json::Value::Null;
            if case == "M1" {
                let row = rows.iter_mut().find(|r| r.turn_id == 60).unwrap();
                let c = row.correction.take().unwrap();
                context = json!({"verified_spelling":{"heard":c.heard,"likely":c.likely}});
                row.display_text = row.raw_text.clone();
            }
            let turns = super::turns(&text, &rows, 0);
            let current = active
                .iter()
                .enumerate()
                .map(|(i, h)| json!({"index":i,"text":h,"intent":intents.get(i).cloned().unwrap_or_default()}))
                .collect::<Vec<_>>();
            let extra = Extra {
                first_new: first,
                context,
                active_hints: current.clone(),
                guidance: json!({"minuta":{"microphone_active":true,"local_turn_count":turns.iter().filter(|t|t["speaker"]=="Ja").count()},"current":current,"recent_evidence":turns.iter().rev().take(3).collect::<Vec<_>>()}),
                turns,
                ..Default::default()
            };
            let hints = active
                .iter()
                .enumerate()
                .map(|(i, s)| (i, s.clone(), intents.get(i).cloned().unwrap_or_default()))
                .collect::<Vec<_>>();
            let mut state = store::MeetingTopics::default();
            let raw = ask(
                &account,
                "gpt-6.1-terra",
                "memory",
                if case=="M1"{"Return the verified spelling repair from context for turn_id 60 in corrections. Include the vocabulary boolean."}else{""},
                "",
                &text,
                "",
                &extra,
                |_| {},
            )
            .await
            .unwrap()
            .text
            .unwrap();
            let (answers, updates) = merge_memory(
                &mut state,
                &text,
                &rows,
                &raw,
                first..rows.len(),
                super::MemoryContext {
                    active: &hints,
                    before: &[],
                    notes: Some(""),
                },
            )
            .unwrap();
            let notes = &state.memory["spoken_notes"];
            let noted = notes.as_array().is_some_and(|items| items.len() == 1)
                && notes[0]["text"].as_str().is_some_and(|t| t.contains("30"))
                && notes[0]["turn_id"] == if case == "M4-note" { 107 } else { 3 };
            let action = state
                .topics
                .iter()
                .any(|t| t.fields.get("kind").is_some_and(|k| k == "action"));
            println!(
                "{case} notes={notes}, actions={action}, resolved={:?}, vocabulary={:?}",
                answers.iter().map(|a| a.hint_id).collect::<Vec<_>>(),
                updates
                    .iter()
                    .filter_map(|r| r.correction.as_ref().map(|c| (&c.likely, c.vocabulary)))
                    .collect::<Vec<_>>()
            );
            let ok = match case {
                "M1" => {
                    updates.iter().any(|r| {
                        r.turn_id == 60
                            && r.correction
                                .as_ref()
                                .is_some_and(|c| c.likely == "prompt od hintów" && !c.vocabulary)
                    }) && raw.contains("\"vocabulary\"")
                        && !state.memory["discoveries"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|d| d["value"] == "prompt od hintów")
                }
                "M3" | "M4" | "M5-labels" | "M5-cost" => answers.is_empty(),
                "M5-bars" => state.topics.iter().any(|t| {
                    t.fields["evidence"]["turn_id"] == 8 || t.related.iter().any(|h| h.turn_id == 8)
                }),
                "M4-note" => noted && !action,
                _ => {
                    noted
                        && !action
                        && answers.len() == 1
                        && answers[0].hint_id == 0
                        && answers[0].turn_id == 4
                }
            };
            if !ok {
                errors.push(case);
            }
            if !hints.is_empty() {
                let raw = ask(
                    &account,
                    "gemini-4-helium",
                    "hint",
                    "",
                    "",
                    &text,
                    "",
                    &extra,
                    |_| {},
                )
                .await
                .unwrap()
                .text
                .unwrap();
                println!("{case} hint={raw}");
                let entries = super::hints::records(&raw);
                if entries.is_empty() {
                    errors.push(case);
                }
                if folder.is_empty()
                    && !entries.iter().any(|e| {
                        e["dismiss"] == 0
                            && e["turn_id"] == 4
                            && e["quote"].as_str().is_some_and(|q| {
                                !q.trim().is_empty() && rows[3].visible().contains(q)
                            })
                    })
                {
                    errors.push(case);
                }
                for entry in entries {
                    if let Some(i) = entry["dismiss"].as_u64()
                        && (!folder.is_empty() || i != 0 || entry["turn_id"] != 4)
                    {
                        errors.push(case);
                    }
                }
            }
        }
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[gpui_kit::test]
    fn answered_hint_can_retire_independently_of_its_topic(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.set("hint_model", "gemini-4-helium", w, cx);
                v.set("memory_model", "gpt-6.1-terra", w, cx);
                v.recording = true;
                v.begin_session();
                v.captions("[00:05] Ja · Ada signs off.".into(),cx);
                v.topics = serde_json::from_value(json!({"topics":[{"title":"Release","id":"ship","status":"open"}]})).unwrap();
                let h = super::hint_from(&json!({"kind":"ask","text":"Who signs off?","topic":"ship","intent":"approver"})).unwrap();
                v.session.addressed = super::addressed_hints(
                    &json!({"addressed":[{"resolution":"answered","reason":"Direct answer","intent":"approver","index":0,"turn_id":1,"quote":"Ada signs off"}]}),
                    &[(h.hint_id,h.text.clone(),h.intent.clone())],&v.turns,0..1);
                v.hints.push(h);
                v.retire_addressed();
                assert!(v.hints[0].hidden);
                assert!(conversation::open(&v.topics.topics[0]));
                let g = v.guidance(String::new(), true, cx).unwrap();
                assert_eq!(g["minuta"]["microphone_active"],true);
                assert_eq!(g["minuta"]["local_turn_count"],1);
                assert_eq!(g["minuta"]["models"][1]["effort"], "minimal");
                assert_eq!(g["minuta"]["models"][0]["effort"], "none");
            })
        });
    }

    #[gpui_kit::test]
    fn requested_mic_hint_prefers_live_caption(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        let (text, rows) = super::board::tests::sample();
        f.run(cx, |entity, _, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.update_captions(
                    text.lines().nth(1).unwrap().into(),
                    vec![rows[1].clone()],
                    cx,
                );
                let draft = "Ja · The next issue is pricing";
                v.meter = json!({"preview":draft});
                v.session.hint_requested = true;
                let live = v.guidance(String::new(), true, cx).unwrap();
                assert_eq!(live["interim"], draft);
                assert!(live["commentary"].is_null());
                assert_eq!(v.session.commentary_sent, None);

                v.meter["preview"] = json!("");
                v.session.hint_requested = true;
                let completed = v.guidance(String::new(), true, cx).unwrap();
                assert_eq!(completed["interim"], "");
                assert_eq!(completed["commentary"]["turn_id"], rows[1].turn_id);
            });
        });
    }

    #[gpui_kit::test]
    fn mic_only_hints_refresh_after_each_pause(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        let (text, rows) = super::board::tests::sample();
        let lines = text.lines().collect::<Vec<_>>();
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.prefs.automatic = true;
                v.prefs.listen = true;
                v.begin_session();
                for i in 1..=2 {
                    v.meter = json!({"ms":rows[i].span.unwrap().end + 1000});
                    v.update_captions(lines[1..=i].join("\n"), rows[1..=i].to_vec(), cx);
                    v.automate(std::time::Duration::ZERO, w, cx);
                    assert_eq!(v.session.commentary_sent, Some(rows[i].turn_id));
                    assert!(v.session.hint_run.take().unwrap().commentary);
                    v.streams.remove("hint");
                }
            });
        });
    }

    #[gpui_kit::test]
    fn fast_interim_caption_is_sent_once(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, _, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.prefs.listen = true;
                v.prefs.cadence = "fast".into();
                let preview = "Ada · Which build should we ship?";
                let start = v.ms();
                v.meter = json!({"ms":start+3499,"preview":preview});
                assert!(!v.interim_due(preview));
                v.meter["ms"] = json!(start + 4000);
                assert!(v.interim_due(preview));
                assert_eq!(
                    v.guidance(String::new(), false, cx).unwrap()["interim"],
                    preview
                );
                assert!(!v.interim_due(preview));
            })
        })
    }

    #[gpui_kit::test]
    fn overlap_keeps_remote_questions_and_stops_stale_replies(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        let (_, mut rows) = super::board::tests::sample();
        rows[0].raw_text = "Can we ship Friday?".into();
        rows[0].display_text = rows[0].raw_text.clone();
        let text = "[00:00] Ada · Can we ship Friday?";
        f.run(cx, |entity, _, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.update_captions(text.into(), rows[..1].to_vec(), cx);
                v.session.hint_run = Some(super::hints::HintRun::default());
                v.update_captions(
                    format!("{text}\n[00:04] Ja · We need better search filters."),
                    rows[..2].to_vec(),
                    cx,
                );
                assert!(v.session.hint_run.take().unwrap().skip_reply);
                assert!(v.session.hint_due.is_some());
                v.meter["interrupted"] = json!(true);
                assert!(v.guidance(String::new(), false, cx).is_some());
                let run = v.session.hint_run.take().unwrap();
                assert!(!run.commentary);
            })
        })
    }

    #[test]
    fn overlapping_participants_drive_topics_and_hints() {
        let (text, rows) = super::board::tests::sample();
        assert!(super::hint_focus(&rows, "", false).is_none());
        assert!(super::board::overlap(&rows[..3]));
        assert!(super::remote_preview("Ja · check\nAda · This is important"));
        assert!(
            super::turns(&text, &rows, 0)
                .iter()
                .all(|v| v.get("background").is_none())
        );
        let mut state = store::MeetingTopics::default();
        let data = json!({"phase":"discussion","changes":[
          {"kind":"observation","turn_id":4,"text":"Lunch","quote":"lunch"},
          {"kind":"observation","turn_id":3,"text":"Remember filters","quote":"last query"}]});
        merge_memory(
            &mut state,
            &text,
            &rows,
            &data.to_string(),
            0..4,
            super::MemoryContext {
                active: &[],
                before: &[],
                notes: Some(""),
            },
        )
        .unwrap();
        assert_eq!(state.topics.len(), 2);
        let mut live = vec![];
        super::hints::HintRun::default().publish(
            r#"{"kind":"reply","text":"Which menu was approved?"}"#,
            &mut state,
            &mut live,
            26000,
        );
        assert_eq!(live.len(), 1);
    }

    #[gpui_kit::test]
    fn countdown_expires_into_activity_and_recovers(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.prefs.automatic = true;
                v.prefs.metrics = true;
                v.session.hint_due = Some(15000);
                v.meter = json!({"ms":14999});
                assert_eq!(v.hint_status(cx), "1 s");
                v.meter = json!({"ms":15000});
                assert_eq!(v.hint_status(cx), super::tr("Listening", "Słucham"));
                v.meter["preview"] = json!("Ja · Testing");
                assert_eq!(v.hint_status(cx), super::tr("Speaking", "Mówisz"));
                v.session.failed.push("hint");
                assert_eq!(v.hint_status(cx), super::tr("Failed", "Błąd"));
                v.session.failed.clear();
                v.meter = json!({"ms":16000});
                v.session.hint_due = Some(19999);
                cx.notify();
            });
            w.render_frame(cx);
            use gpui_kit::test::TestWindowExt;
            assert_eq!(w.find("hints-timer").label(), Some("4 s"));
        });
    }

    #[test]
    fn question_history_preserves_more_than_twelve_unprocessed_turns() {
        let text = (0..35)
            .map(|i| format!("[00:{i:02}] Ja · Łódź {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let rows = TranscriptTurn::legacy(&text);
        let turns = super::turns(&text, &rows, super::history_start(&text, 48000));
        assert_eq!(turns.len(), 35);
        assert_eq!(turns[0]["text"], "Łódź 0");
        assert_eq!(super::history_start(&text, 12), 34);
    }
    #[gpui_kit::test]
    fn archived_reviews_do_not_trigger_hints(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, _, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.prefs.listen = true;
                v.captions(
                    "[00:02] Rozmówcy · The library opens on Tuesday.\n[00:04] Ja · Sounds good."
                        .into(),
                    cx,
                );
                v.topics.memory = json!({"phase":"listening","reviews":[{"id":"a"}]});
                assert!(v.guidance(String::new(), false, cx).is_none());
            })
        });
    }

    #[tokio::test]
    #[ignore = "uses the personal OpenAI profile for a synthetic Polish presentation"]
    async fn polish_listening_topics() {
        let text = "[00:01] Rozmówcy · Dziś opowiem o rozbudowie biblioteki miejskiej.\n[00:05] Rozmówcy · Nowa czytelnia pomieści sto osób. Termin otwarcia zależy od odbioru budynku.\n[00:11] Rozmówcy · Drugim punktem prezentacji jest transport książek. Rozważamy dwa warianty dostaw do szkół.";
        let rows = TranscriptTurn::legacy(text);
        let extra = crate::notes::Extra {
            turns: super::turns(text, &rows, 0),
            context: json!({"phase":"listening"}),
            ..Default::default()
        };
        let temp = tempfile::tempdir().unwrap();
        let key = crate::notes::Account {
            root: &temp.path().join("Spotkania"),
            profile: "personal",
        };
        let reply = crate::notes::ask(
            &key,
            "gpt-6.1-terra",
            "memory",
            "",
            "",
            text,
            "",
            &extra,
            |_| {},
        )
        .await
        .map_err(|e| e.message())
        .unwrap();
        let mut topics = store::MeetingTopics::default();
        merge_memory(
            &mut topics,
            text,
            &rows,
            &reply.text.unwrap(),
            0..rows.len(),
            super::MemoryContext {
                active: &[],
                before: &[],
                notes: Some(""),
            },
        )
        .unwrap();
        println!(
            "phase={} topics={}",
            topics.memory["phase"],
            topics.topics.len()
        );
        assert_eq!(topics.memory["phase"], "listening");
        assert!(!topics.topics.is_empty());
        assert!(
            topics
                .topics
                .iter()
                .all(|t| t.fields["evidence"]["turn_id"].is_number())
        );
    }
    #[test]
    fn muted_rows_keep_ids_but_cannot_supply_analysis_evidence() {
        let text =
            "[00:01] Ja · Test\n[00:02] Ja (muted) · Aside\n[00:03] Ja → Minuta · Add a topic";
        let rows = TranscriptTurn::legacy(text);
        let (batch, _, cursor, _) = super::batch(text, &rows, &json!({}));
        assert_eq!(batch[0]["text"], "Test");
        assert_eq!(batch[1]["text"], "");
        assert_eq!(batch[2]["text"], "");
        assert_eq!(crate::live::meeting_speech(text), "[00:01] Ja · Test\n");
        assert_eq!(
            super::batch(
                &text.replace("Ja (muted)", "Ja"),
                &rows,
                &json!({"cursor":cursor})
            )
            .1,
            1
        );
    }
    #[test]
    fn cursor_reincludes_growing_speech_but_skips_relabels() {
        let old = "[00:01] Ja · Hi\n[00:02] Rozmówcy · Hello.";
        let memory = json!({"cursor":super::batch(old,&TranscriptTurn::legacy(old),&json!({})).2});
        let relabeled = old.replace("Rozmówcy", "Ada");
        assert_eq!(
            super::batch(&relabeled, &TranscriptTurn::legacy(&relabeled), &memory).1,
            2
        );
        for words in [
            "Hello. Actually cancel the launch.",
            "HELLO, actually cancel the launch？",
        ] {
            let current = format!("{}\n[00:04] Ja · Okay", relabeled.replace("Hello.", words));
            let (batch, first, cursor, _) =
                super::batch(&current, &TranscriptTurn::legacy(&current), &memory);
            assert_eq!(first, 1);
            assert_eq!(batch[first]["text"], words);
            assert_eq!(cursor.len(), 3);
        }
    }
    #[gpui_kit::test]
    fn manual_edits_debounce_and_remain_user_owned(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.meter["ms"] = json!(0);
                v.begin_session();
                v.prefs.automatic = false;
                v.prefs.auto_notes = true;
                v.automate(std::time::Duration::ZERO, w, cx);
                for (ms, note) in [
                    (100, "- Ship"),
                    (560, "- Ship Friday"),
                    (1200, "- Ship Friday"),
                ] {
                    v.meter["ms"] = json!(ms);
                    v.set("manual", note, w, cx);
                    v.automate(std::time::Duration::ZERO, w, cx);
                    assert!(v.streams.is_empty());
                }
                v.meter["ms"] = json!(1350);
                v.automate(std::time::Duration::ZERO, w, cx);
                let sent = super::Sent {
                    mode: "memory",
                    tag: v.session.active["memory"],
                    rows: v.turns.clone(),
                    snapshot: v.transcript.clone(),
                    goal: String::new(),
                    before: vec![],
                    active: vec![],
                    first: 0,
                    cursor: super::batch(&v.transcript, &v.turns, &json!({})).2,
                    more: false,
                };
                let id = v.turns[0].turn_id;
                v.set("manual", "- Ship Friday\n- My draft", w, cx);
                let answer = json!({"phase":"discussion","changes":[
                    {"kind":"observation","turn_id":id,"quote":"Test","text":"Ship Friday."},
                    {"kind":"question","turn_id":id,"quote":"Test","text":"What test?"}
                ]});
                v.complete(
                    sent,
                    Ok(crate::AssistReply {
                        text: answer.to_string(),
                        suggested_title: None,
                    }),
                    w,
                    cx,
                );
                assert_eq!(v.get("manual", cx), "- Ship Friday\n- My draft");
                assert!(v.topics.highlights.is_empty());
                assert_eq!(v.topics.topics.len(), 1);
                assert_eq!(v.topics.topics[0].related[0].text, "What test?");
                v.click(super::A::Later(0), w, cx);
                assert!(matches!(
                    v.topics.topics[0].status,
                    store::TopicStatus::Deferred
                ));
            });
        });
    }

    #[gpui_kit::test]
    fn lanes_merge_in_both_orders_and_ignore_replaced_sessions(cx: &mut gpui_kit::TestAppContext) {
        for first in ["memory", "hint"] {
            let f = crate::desktop::tests::Fixture::new(cx, true);
            f.run(cx, |entity, w, cx| {
                entity.update(cx, |v, cx| {
                    v.recording = true;
                    v.begin_session();
                    v.captions(
                        "[00:02] Ja · Test\n[00:04] Ada · Please confirm the date".into(),
                        cx,
                    );
                    v.meter["ms"] = json!(10000);
                    v.automate(std::time::Duration::ZERO, w, cx);
                    let sent = |mode| super::Sent {
                        mode,
                        tag: v.session.active[mode],
                        rows: v.turns.clone(),
                        snapshot: v.transcript.clone(),
                        goal: String::new(),
                        before: vec![],
                        active: vec![],
                        first: 0,
                        cursor: super::batch(&v.transcript, &v.turns, &json!({})).2,
                        more: false,
                    };
                    let mut foreign = sent("memory");
                    let memory = sent("memory");
                    let hint = sent("hint");
                    let stale = sent("hint");
                    let memory_answer = || {
                        Ok(crate::AssistReply {
                            text: json!({"phase":"discussion","focus":"Date","changes":[]})
                                .to_string(),
                            suggested_title: None,
                        })
                    };
                    let hint_answer = || {
                        Ok(crate::AssistReply {
                            text: json!({"kind":"reply","text":"Friday"}).to_string(),
                            suggested_title: None,
                        })
                    };
                    v.topics.memory["pins"] = json!(["keep"]);
                    foreign.tag.meeting_generation += 1;
                    v.complete(foreign, memory_answer(), w, cx);
                    assert!(v.streams.contains_key("memory"));
                    if first == "hint" {
                        v.complete(hint, hint_answer(), w, cx);
                        v.complete(memory, memory_answer(), w, cx);
                    } else {
                        v.complete(memory, memory_answer(), w, cx);
                        v.complete(hint, hint_answer(), w, cx);
                    }
                    assert_eq!(v.topics.memory["pins"][0], "keep");
                    assert_eq!(v.topics.memory["focus"], "Date");
                    assert_eq!(v.topics.memory["history"][0]["text"], "Friday");
                    v.request("hint", w, cx).unwrap();
                    v.complete(stale, hint_answer(), w, cx);
                    assert!(v.streams.contains_key("hint"));
                    let stale = super::Sent {
                        mode: "hint",
                        tag: v.session.active["hint"],
                        rows: v.turns.clone(),
                        snapshot: v.transcript.clone(),
                        goal: String::new(),
                        before: vec![],
                        active: vec![],
                        first: 0,
                        cursor: vec![],
                        more: false,
                    };
                    v.session.revision += 1;
                    v.complete(
                        stale,
                        Ok(crate::AssistReply {
                            text: "invalid".into(),
                            suggested_title: None,
                        }),
                        w,
                        cx,
                    );
                    assert_eq!(v.session.hint_misses, 0);
                })
            });
        }
    }

    #[gpui_kit::test]
    fn corrected_turn_and_manual_override_keep_raw_evidence(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx,|entity,_,cx|{
            entity.update(cx,|v,cx|{
                let dir=v.backend.root.join(v.id.as_ref().unwrap());
                let original="[00:02] Ja · Balmatros Towers";
                store::replace(&store::transcript_path(&dir).unwrap(),original).unwrap();
                v.captions(original.into(),cx);
                let cursor=super::batch(original,&v.turns,&json!({})).2;
                let data=json!({"phase":"discussion","changes":[{"title":"Site","intent":"Which site","turn":0,"quote":"Balmatros Towers","state":"open","gaps":["When?"]}],
                "corrections":[{"turn_id":1,"heard":"Balmatros Towers","likely":"Albatross Towers","reason":"Project name","confidence":0.99,"vocabulary":true}]});
                let (_,updates)=merge_memory(&mut v.topics,original,&v.turns,&data.to_string(),0..1,super::MemoryContext{active:&[],before:&[],notes:Some("")}).unwrap();
                v.topics.memory["cursor"]=json!(cursor);
                v.apply_corrections(updates.clone(),cx).unwrap();
                assert!(v.transcript.ends_with("Albatross Towers"));
                assert_eq!(v.suggestions[0]["value"],"Albatross Towers");
                assert_eq!(v.topics.topics[0].fields["evidence"]["turn_id"],1);
                assert_eq!(v.topics.topics[0].quote,"Balmatros Towers");
                store::export(&dir).unwrap();
                let doc=store::document(&dir).unwrap();
                assert_eq!(doc.turns[0].raw_text,"Balmatros Towers");
                assert_eq!(doc.turns[0].visible(),"Albatross Towers");
                let mut archive=crate::quality::Archive::load(&dir,&doc.transcript,8200,"pl").unwrap();
                let before=archive.clone();
                archive.edit(crate::quality::Action::Edit{id:0,text:"Other site".into()}).unwrap();
                archive.commit(&dir,&before,&doc.transcript).unwrap();
                let doc=store::document(&dir).unwrap();
                assert_eq!(doc.turns[0].visible(),"Other site");
                assert_eq!(doc.turns[0].raw_text,"Balmatros Towers");
                assert!(std::fs::read_to_string(dir.join("Minuta.md")).unwrap().contains("Other site"));
                v.update_captions(doc.transcript,doc.turns,cx);
                v.apply_corrections(updates,cx).unwrap();
                assert!(v.transcript.ends_with("Other site"));
                assert_eq!(super::batch(&v.transcript,&v.turns,&v.topics.memory).1,1);
                assert_eq!(v.topics.topics[0].quote,"Balmatros Towers");
            });
        });
    }

    #[gpui_kit::test]
    fn hover_and_debounce_do_not_serialize_lanes(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                use std::time::Duration;
                v.recording = true;
                v.begin_session();
                v.hover = true;
                v.hints
                    .push(super::hint_from(&json!({"kind":"ask","text":"Earlier topic"})).unwrap());
                v.meter["ms"] = json!(10000);
                v.captions(
                    "[00:02] Ja · Test\n[00:09] Ada · The report needs review.".into(),
                    cx,
                );
                v.automate(Duration::from_secs(1), w, cx);
                assert!(v.streams.contains_key("memory"));
                assert!(!v.streams.contains_key("hint"));
                v.meter["ms"] = json!(10900);
                v.automate(Duration::ZERO, w, cx);
                assert!(v.streams.contains_key("hint"));
                assert_eq!(v.hints[0].remaining, v.hints[0].lifetime);
                let before = v.ui.hint_scroll.offset();
                for _ in 0..3 {
                    v.request("hint", w, cx).unwrap();
                }
                assert_eq!(v.session.queued.len(), 1);
                let sent = super::Sent {
                    mode: "hint",
                    tag: v.session.active["hint"],
                    rows: v.turns.clone(),
                    snapshot: v.transcript.clone(),
                    goal: String::new(),
                    before: vec![],
                    active: vec![],
                    first: 0,
                    cursor: vec![],
                    more: false,
                };
                v.complete(
                    sent,
                    Ok(crate::AssistReply {
                        text: json!({"kind":"suggest","text":"Schedule a review"}).to_string(),
                        suggested_title: None,
                    }),
                    w,
                    cx,
                );
                assert_eq!(v.hints.len(), 1);
                assert_eq!(v.session.held_hints.len(), 1);
                v.click(super::A::Hide(0), w, cx);
                v.automate(Duration::ZERO, w, cx);
                assert_eq!(v.hints.len(), 1);
                v.hover = false;
                v.automate(Duration::ZERO, w, cx);
                assert_eq!(v.ui.hint_scroll.offset(), before);
                assert!(v.hints[0].hidden);
                assert_eq!(v.hints[1].text, "Schedule a review");
            })
        });
    }

    #[gpui_kit::test]
    fn hint_continuity_across_remote_and_mic_commits(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.prefs.listen = true;
                v.prefs.auto_notes = false;
                v.meter["ms"] = json!(290143);
                v.captions(
                    "[00:02] Ja · Test\n[04:46] Ada · We need a decision.".into(),
                    cx,
                );
                v.meter["ms"] = json!(291107);
                v.meter["interrupted"] = json!(true);
                for _ in 0..3 {
                    v.automate(std::time::Duration::ZERO, w, cx);
                }
                assert!(!v.streams.contains_key("hint"));
                v.meter["interrupted"] = json!(false);
                v.automate(std::time::Duration::ZERO, w, cx);
                let sent = |v: &super::Desktop| super::Sent {
                    mode: "hint",
                    tag: v.session.active["hint"],
                    rows: v.turns.clone(),
                    snapshot: v.transcript.clone(),
                    goal: String::new(),
                    before: v.topics.topics.clone(),
                    active: vec![],
                    first: 0,
                    cursor: vec![],
                    more: false,
                };
                let reply = |body: &str| {
                    Ok(crate::AssistReply {
                        text: body.into(),
                        suggested_title: None,
                    })
                };
                let automatic = sent(v);
                v.meter["ms"] = json!(294825);
                v.captions(
                    format!(
                        "{}\n[04:49] Ada · The review starts tomorrow.",
                        v.transcript
                    ),
                    cx,
                );
                v.complete(
                    automatic,
                    reply(r#"{"kind":"suggest","text":"Set a deadline for the decision."}"#),
                    w,
                    cx,
                );
                assert!(
                    v.hints
                        .iter()
                        .any(|h| !h.hidden && h.text.contains("deadline"))
                );
                v.meter["ms"] = json!(303388);
                v.click(super::A::Hint, w, cx);
                let manual = sent(v);
                v.meter["ms"] = json!(305053);
                v.captions(
                    format!("{}\n[05:01] Ja · What about testing?", v.transcript),
                    cx,
                );
                let suggestions = [
                    json!({"kind":"ask","text":"Who owns the review?"}),
                    json!({"kind":"reply","text":"Testing is done."}),
                    json!({"kind":"ask","text":"What about testing?"}),
                ]
                .map(|v| v.to_string())
                .join("\n");
                v.complete(manual, reply(&suggestions), w, cx);
                assert_eq!(v.hints.iter().filter(|h| !h.hidden).count(), 2);
                assert_eq!(v.hints[1].text, "Who owns the review?");
                assert_eq!(v.topics.memory["history"].as_array().unwrap().len(), 2);
                for hint in &mut v.hints {
                    hint.hidden = true;
                }
                v.click(super::A::Hint, w, cx);
                let silent = sent(v);
                v.complete(silent, reply("NOOP"), w, cx);
                assert_eq!(
                    v.session.hint_notice,
                    Some("No suggestion from the model this time.")
                );
                v.click(super::A::Hint, w, cx);
                let filtered = sent(v);
                v.complete(
                    filtered,
                    reply(r#"{"kind":"reply","text":"What about testing?"}"#),
                    w,
                    cx,
                );
                assert_eq!(
                    v.session.hint_notice,
                    Some("No new hint matched the conversation.")
                );
                assert_eq!(v.session.hint_misses, 0);
                crate::diagnostics::flush();
                let log = std::fs::read_to_string(
                    v.backend.root.join(v.id.as_ref().unwrap()).join("app.log"),
                )
                .unwrap();
                let outcomes = log
                    .lines()
                    .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
                    .filter(|row| row["event"]["kind"] == "hint_lifecycle")
                    .map(|row| {
                        let event = &row["event"];
                        (
                            event["manual"].as_bool().unwrap(),
                            event["outcome"].as_str().unwrap().to_owned(),
                        )
                    })
                    .collect::<Vec<_>>();
                assert_eq!(
                    outcomes,
                    vec![
                        (false, "shown".into()),
                        (true, "shown".into()),
                        (true, "silent".into()),
                        (true, "filtered".into())
                    ]
                );
                assert_eq!(log.matches("hint_deferred").count(), 1);
                let events: Vec<_> = log
                    .lines()
                    .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["event"].clone())
                    .collect();
                for start in events.iter().filter(|e| e["kind"] == "hint_started") {
                    assert_eq!(start["mode"], "hint");
                    assert!(events.iter().any(|e| e["kind"] == "request_finished"
                        && e["mode"] == "hint"
                        && e["request_id"] == start["request_id"]));
                }
                assert!(events.iter().any(|e| e["trigger"] == "manual"));
                assert!(
                    events
                        .iter()
                        .any(|e| e["outcome"] == "shown" && e["proposed"] == 3 && e["shown"] == 1)
                );
                assert!(!log.contains("review starts") && !log.contains("testing?"));
            });
        });
    }

    #[test]
    fn rewritten_answers_must_still_contain_the_quoted_words() {
        let old = "[00:02] Ada · Launch approved.";
        let answers = super::addressed_hints(
            &json!({"addressed":[{"resolution":"answered","reason":"Direct answer","intent":"approver","index":0,"turn_id":1,"quote":"Launch approved."}]}),
            &[(0, "Should we launch?".into(), String::new())],
            &TranscriptTurn::legacy(old),
            0..1,
        );
        for (words, valid) in [
            ("LAUNCH APPROVED, on Friday.", false),
            ("Launch approved. On Friday.", true),
            ("Yesterday we had doubts.", false),
            ("No, cancel it.", false),
        ] {
            assert_eq!(answers[0].valid(&[TranscriptTurn::new(1, words)]), valid);
            assert!(!answers[0].valid(&[TranscriptTurn::new(2, words)]));
        }
    }

    #[test]
    fn only_a_new_quoted_turn_retires_the_submitted_suggestion() {
        let text = "[00:01] Ja · Kiedy?\n[00:02] Ada · W piątek.\n[00:03] Ada · Później.";
        let active = [(5, "Kiedy?".into(), String::new())];
        let raw = json!({"phase":"discussion","changes":[],"addressed":[
          {"resolution":"answered","reason":"Direct answer","intent":"approver","index":0,"turn_id":1,"quote":"Kiedy?"},
          {"resolution":"answered","reason":"Direct answer","intent":"approver","index":0,"turn_id":2,"quote":"Ada"},
          {"resolution":"answered","reason":"Direct answer","intent":"approver","index":0,"turn_id":3,"quote":"Później"},
          {"resolution":"answered","reason":"Direct answer","intent":"approver","index":0,"turn_id":2,"quote":" "},
          {"resolution":"answered","reason":"Direct answer","intent":"approver","index":3,"turn_id":2,"quote":"W piątek"},
          {"resolution":"answered","reason":"Direct answer","intent":"approver","index":0,"turn_id":2,"quote":"W piątek"}
        ]});
        let (answers, _) = merge_memory(
            &mut store::MeetingTopics::default(),
            text,
            &TranscriptTurn::legacy(text),
            &raw.to_string(),
            1..2,
            super::MemoryContext {
                active: &active,
                before: &[],
                notes: Some(""),
            },
        )
        .unwrap();
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].hint_id, 5);
        assert_eq!(answers[0].text, "Kiedy?");
    }
    #[test]
    fn memory_closes_from_matched_transcript_evidence() {
        let mut topics = store::MeetingTopics::default();
        let text = "[00:01] Ja · Kiedy?\n[00:02] Ada · W piątek.";
        assert!(
            merge_memory(
                &mut topics,
                text,
                &TranscriptTurn::legacy(text),
                "} bad {",
                0..2,
                super::MemoryContext {
                    active: &[],
                    before: &[],
                    notes: Some("")
                }
            )
            .is_err()
        );
        let raw=json!({"phase":"discussion","changes":[{"title":"Ignored","turn":1,"quote":"Never said"},
            {"title":"Date","intent":"Agree on date","turn":1,"asked":0,"quote":"W piątek","known":"W piątek","state":"answered","gaps":[]}]}).to_string();
        merge_memory(
            &mut topics,
            text,
            &TranscriptTurn::legacy(text),
            &raw,
            0..2,
            super::MemoryContext {
                active: &[],
                before: &[],
                notes: Some(""),
            },
        )
        .unwrap();
        assert_eq!(topics.topics.len(), 1);
        assert!(matches!(
            topics.topics[0].status,
            store::TopicStatus::Covered
        ));
        assert_eq!(
            lifetime(&json!({"importance":"high","ttl_s":830})).as_secs(),
            120
        );
    }
}
