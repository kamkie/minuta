//! Meeting assistant. Model replies are matched against the transcript and audio channel sent.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

#[derive(Clone, Debug)]
pub(super) struct Hint {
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

fn turns(text: &str) -> Vec<Value> {
    text.lines()
        .enumerate()
        .map(|(index, line)| {
            let (time, speaker, words) = actions::split_line(line);
            json!({"index":index,"time":time,"speaker":speaker,"text":words})
        })
        .collect()
}

// The model sees a dense index into standalone suggestions. UI indices also
// include pinned and historical entries, so keep the mapping from request time.
pub(super) struct Addressed {
    index: usize,
    text: String,
    turn: usize,
    line: String,
    quote: String,
}
impl Addressed {
    pub(super) fn remap(&mut self, positions: &[usize], lines: &[String]) -> bool {
        let Some(&index) = positions.get(self.turn) else {
            return false;
        };
        let line = &lines[index];
        // Whisper can replace a short answer completely. Keep the original
        // evidence only if its words survive, allowing punctuation and case changes.
        if self.line != *line {
            let words = hint_key(actions::split_line(line).2);
            if !format!(" {words} ").contains(&format!(" {} ", self.quote)) {
                return false;
            }
            self.line.clone_from(line);
        }
        self.turn = index;
        true
    }
}

pub(super) fn addressed_hints(
    data: &Value,
    active: &[(usize, String, String)],
    transcript: &str,
    new: std::ops::Range<usize>,
) -> Vec<Addressed> {
    let lines = transcript.lines().collect::<Vec<_>>();
    data["addressed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let (index, text, _) = active.get(usize::try_from(entry["index"].as_u64()?).ok()?)?;
            let turn = usize::try_from(entry["turn"].as_u64()?).ok()?;
            let quote = entry["quote"].as_str()?.trim();
            let line = *lines.get(turn)?;
            let key = hint_key(quote);
            if !new.contains(&turn)
                || key.is_empty()
                || !actions::split_line(line).2.contains(quote)
            {
                return None;
            }
            Some(Addressed {
                index: *index,
                text: text.clone(),
                turn,
                line: line.to_owned(),
                quote: key,
            })
        })
        .collect()
}
fn merge_memory(
    topics: &mut store::MeetingTopics,
    transcript: &str,
    raw: &str,
    new: std::ops::Range<usize>,
    active: &[(usize, String, String)],
    before: &[store::Topic],
) -> Result<Vec<Addressed>> {
    let bad = tr(
        "Invalid conversation analysis.",
        "Nieprawidłowa analiza rozmowy.",
    );
    let data: Value = serde_json::from_str(
        raw.get(raw.find('{').ok_or(bad)?..=raw.rfind('}').ok_or(bad)?)
            .ok_or(bad)?,
    )
    .map_err(|_| bad)?;
    conversation::merge(topics, before, &turns(transcript), new.clone(), &data).ok_or(bad)?;
    Ok(addressed_hints(&data, active, transcript, new))
}

fn lifetime(item: &Value) -> Duration {
    let seconds = item["ttl_s"]
        .as_f64()
        .or_else(|| item["ttl_s"].as_str()?.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .map(|v| v.round() as u64);
    let (min, max) = match item["importance"].as_str() {
        Some("high") => (180, 600),
        Some("low") => (60, 119),
        Some("normal") => (120, 179),
        _ => match seconds {
            Some(0..=119) => (60, 119),
            Some(180..) => (180, 600),
            _ => (120, 179),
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
    Some(Hint {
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
    json!({"kind":h.kind,"text":h.text,"id":h.topic,"why":h.why,"intent":h.intent,"ttl_s":h.lifetime.as_secs(),"remaining_s":h.remaining.as_secs()})
}

fn turn_hash(line: &str) -> i32 {
    let (time, speaker, words) = actions::split_line(line);
    let channel = if speaker == "Ja" { " mic " } else { " remote " };
    time.encode_utf16()
        .chain(channel.encode_utf16())
        .chain(words.encode_utf16())
        .fold(2166136261u32, |h, v| {
            (h ^ u32::from(v)).wrapping_mul(16777619)
        }) as i32
}
// Hash only what the model received. A longer decode re-enters the new-turn range.
fn batch(text: &str, memory: &Value) -> (Vec<Value>, usize, Vec<i32>, bool) {
    let turns = turns(text);
    let hashes = text.lines().map(turn_hash).collect::<Vec<_>>();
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
struct Sent {
    mode: &'static str,
    snapshot: String,
    goal: String,
    before: Vec<store::Topic>,
    active: Vec<(usize, String, String)>,
    first: usize,
    cursor: Vec<i32>,
    more: bool,
}
impl Desktop {
    pub(super) fn restore_hints(&mut self) {
        self.hints.clear();
        let m = &self.topics.memory;
        for data in m["history"].as_array().into_iter().flatten().rev() {
            if let Some(mut hint) = hint_from(data) {
                hint.hidden = true;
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
        if !self.recording || self.reading_hints() || self.busy.is_some() {
            return;
        }
        let goal = self.get("goal", cx);
        if let Some(stream) = self.streams.get("hint")
            && let Some(run) = self.session.hint_run.as_mut()
            && run.goal == goal
        {
            run.preview(&stream.output, &self.topics, &mut self.hints);
        }
    }
    pub(super) fn hint_placeholder(&self) -> &'static str {
        if self.analyzing() {
            return tr("Preparing a hint…", "Przygotowuję podpowiedź…");
        }
        if !self.prefs.listen
            && self.ms().saturating_sub(self.session.preview_ms) >= 15000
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
    fn analyzing(&self) -> bool {
        self.streams.contains_key("memory") || self.streams.contains_key("hint")
    }
    pub(super) fn output(&self, mode: &str) -> &str {
        self.streams.get(mode).map_or("", |s| &s.output)
    }
    pub(super) fn can_ask(&self) -> bool {
        !self.streams.contains_key("ask")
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
        self.hover && self.hints.iter().any(|h| !h.hidden && !h.pinned)
    }

    pub(super) fn retire_addressed(&mut self) {
        if self.reading_hints() {
            return;
        }
        for answer in self.session.addressed.drain(..) {
            if self.lines.get(answer.turn) == Some(&answer.line)
                && let Some(h) = self.hints.get_mut(answer.index)
                && !h.pinned
                && h.topic.is_empty()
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

    fn has_reviews(&self) -> bool {
        self.topics.memory["reviews"]
            .as_array()
            .is_some_and(|r| !r.is_empty())
    }
    fn hints_ready(&self) -> bool {
        !self.session.failed.contains(&"hint")
            && self
                .session
                .retry_hint_at
                .is_none_or(|at| Instant::now() >= at)
    }

    pub(super) fn automate(&mut self, dt: Duration, w: &mut Window, cx: &mut Context<Self>) {
        if !self.reading_hints() && !self.session.addressed.is_empty() {
            self.retire_addressed();
            cx.notify();
        }
        if !self.reading_hints() && !self.session.held_hints.is_empty() {
            let mut topics = self.topics.clone();
            let ms = self.ms();
            for (raw, run) in std::mem::take(&mut self.session.held_hints) {
                if run.goal == self.get("goal", cx) && self.recording && self.busy.is_none() {
                    run.publish(&raw, &mut topics, &mut self.hints, ms);
                } else {
                    run.discard(&mut self.hints);
                }
            }
            if let Err(e) = self.commit_topics(topics, cx) {
                self.message = e;
            }
            cx.notify();
        }
        if !self.reading_hints() && !self.paused && self.recording {
            for h in &mut self.hints {
                if !h.hidden && !h.pinned {
                    h.remaining = h.remaining.saturating_sub(dt);
                    h.hidden = h.remaining.is_zero();
                }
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
                && self.prefs.automatic
                && !self.transcript.is_empty()
                && (self.last_analysis != self.transcript
                    || (!self.session.failed.contains(&"hint") && self.has_reviews()))
                && !self.session.failed.contains(&"memory")
            {
                mode = Some("memory");
            } else if std::mem::take(&mut self.end_after)
                && !self.transcript.is_empty()
                && (self.meter["revision"].as_u64().unwrap_or_default() > 0
                    || self.transcript != self.session.initial_text)
            {
                mode = Some("final");
            } else {
                self.session.finishing = false;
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
            if preview.is_empty() {
                self.session.preview_ms = ms;
                self.session.last_preview.clear();
            }
            let every = |k: &str, default: u64| {
                self.get(k, cx)
                    .parse::<u64>()
                    .unwrap_or(default)
                    .clamp(3, 3600)
                    * 1000
            };
            let interim = !self.quiet()
                && self.prefs.listen
                && !preview.is_empty()
                && ms.saturating_sub(self.session.preview_ms) >= 15000
                && self.session.last_preview != preview;
            let due = ms.saturating_sub(self.last_hint) >= every("hint_seconds", 15)
                || self.session.urgent
                || self.session.hint_requested;
            let changed = !self.transcript.is_empty() && self.last_analysis != self.transcript;
            if self.prefs.auto_notes
                && !self.transcript.is_empty()
                && self.session.last_summary != self.transcript
                && !self.session.failed.contains(&"summary")
                && ms.saturating_sub(self.last_summary) >= every("summary_seconds", 180)
            {
                self.automatic_request("summary", w, cx);
            }
            if (self.prefs.automatic || self.session.hint_requested)
                && !self.analyzing()
                && !self.session.failed.contains(&"memory")
                && self
                    .session
                    .retry_analysis_at
                    .is_none_or(|t| Instant::now() >= t)
            {
                if changed && ms >= self.session.memory_due {
                    self.session.memory_due = ms + 5000;
                    mode = Some("memory");
                } else if (due || self.session.retry_hint_at.is_some())
                    && self.hints_ready()
                    && !self.reading_hints()
                    && (interim
                        || self.session.retry_hint_at.is_some()
                        || self.session.urgent
                        || self.session.hint_requested
                        || self.session.hinted != self.transcript)
                    && (!self.transcript.is_empty() || interim)
                {
                    mode = Some("hint");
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
        if matches!(mode, "hint" | "summary")
            && self.transcript.trim().is_empty()
            && !(mode == "hint"
                && self.meter["preview"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty()))
        {
            self.session.hint_requested = false;
            return Err(t("Wait for the first complete turn.").into());
        }
        let id = self
            .id
            .clone()
            .ok_or(tr("Open a meeting.", "Otwórz spotkanie."))?;
        if self.busy.is_some()
            || self.streams.contains_key(mode)
            || matches!(mode, "memory" | "hint") && self.analyzing()
            || mode == "final" && !self.streams.is_empty()
            || self.streams.contains_key("final")
        {
            return Ok(());
        }
        if mode == "ask" && !self.can_ask() {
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
        let (batch, first, cursor, more) = if matches!(mode, "memory" | "hint") {
            batch(&snapshot, &self.topics.memory)
        } else {
            (vec![], 0, vec![], false)
        };
        if mode == "memory" && first == cursor.len() {
            self.last_analysis = snapshot.clone();
            if self.session.failed.contains(&"hint")
                || !self.session.hint_requested && !(self.session.finishing && self.has_reviews())
            {
                return Ok(());
            }
        }
        let mode = if first < cursor.len() {
            "memory"
        } else if mode == "memory" {
            "hint"
        } else {
            mode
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
        if mode == "summary" {
            self.last_summary = self.ms();
            self.session.last_summary = snapshot.clone();
        }

        let guidance = if mode == "hint" {
            let Some(data) = self.guidance(priority, requested, cx) else {
                return Ok(());
            };
            data
        } else {
            Value::Null
        };
        let active = self
            .hints
            .iter()
            .enumerate()
            .filter(|(index, h)| {
                !h.hidden
                    && !h.pinned
                    && h.topic.is_empty()
                    && !self.session.addressed.iter().any(|a| a.index == *index)
            })
            .map(|(index, h)| (index, h.text.clone(), h.intent.clone()))
            .collect::<Vec<_>>();
        let sent = Sent {
            mode,
            snapshot,
            before: self.topics.topics.clone(),
            goal: self.get("goal", cx),
            active,
            first,
            cursor,
            more,
        };
        let extra = self.extra(&sent, batch, image, &focus, guidance);
        let model = self.get(&format!("{mode}_model"), cx);
        let request = crate::Request {
            request_id: submitted.as_ref().and_then(|q| q.request_id.clone()),
            glossary: actions::entries(&self.get("words", cx)),
            account: self.prefs.account.clone(),
            model,
            mode: mode.into(),
            prompt: if mode == "memory" {
                String::new()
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
        if self.transcript.is_empty() && draft.image.is_none() {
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
    fn guidance(&mut self, priority: String, requested: bool, cx: &App) -> Option<Value> {
        let prior = self
            .hints
            .iter()
            .enumerate()
            .filter(|(_, h)| !h.hidden && !h.pinned)
            .map(|(i, h)| (i, h.clone()))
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
        let interim = if !self.session.finishing
            && (self.session.hint_requested
                || (self.prefs.listen
                    && !self.quiet()
                    && self.ms().saturating_sub(self.session.preview_ms) >= 15000
                    && preview != self.session.last_preview))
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

        self.session.retry_hint_at = None;
        self.session.priority.clear();
        self.session.hint_requested = false;
        self.session.urgent = false;
        self.last_hint = self.ms();
        self.session.hinted = self.transcript.clone();
        if !interim.is_empty() {
            self.session.last_preview = preview.into();
        }
        if (self.session.finishing || self.quiet() && !requested && priority.is_empty())
            && !self.has_reviews()
        {
            return None;
        }
        let mut echoes = hints::questions(&self.transcript);
        echoes.extend(hints::questions(&interim));
        if self.prefs.use_qa
            && let Some(q) = self.questions.iter().rev().find(|q| q.answer.is_some())
        {
            echoes.push(hint_key(&q.question));
        }
        self.session.hint_run = Some(hints::HintRun {
            prior,
            priority: priority.clone(),
            invited: requested || listening,
            reword,
            echoes,
            goal: self.get("goal", cx),
            ..Default::default()
        });

        Some(
            json!({"priority":priority,"reviews":self.topics.memory["reviews"],"interim":interim,"requested":requested,"while_listening":listening,"current":current,"reword":reword,"pinned":self.topics.memory["pins"],"dismissed":self.topics.memory["dismissed"]}),
        )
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
            std::borrow::Cow::Borrowed(self.transcript.as_str())
        };
        let memory = &self.topics.memory;
        let history = memory["history"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        crate::notes::Extra {
            image,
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
                .take(12)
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
                .map(
                    |(index, (_, text, intent))| json!({"index":index,"text":text,"intent":intent}),
                )
                .collect(),
            last_qa: self
                .questions
                .iter()
                .rev()
                .find(|q| self.prefs.use_qa && q.answer.is_some())
                .map(|q| {
                    format!(
                        "{} {}",
                        q.question.chars().take(350).collect::<String>(),
                        q.answer
                            .as_deref()
                            .unwrap_or_default()
                            .chars()
                            .take(1100)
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
        self.streams.insert(mode, Reply::new(rx));
        let start = Instant::now();
        self.log(if mode == "memory" {
            "analysis_started"
        } else if mode == "hint" {
            "hint_started"
        } else {
            "request_started"
        });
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
                let reply = r.and_then(|(reply, questions)| {
                    if let Some(questions) = questions {
                        match questions {
                            Ok(rows) => {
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
                if let Err(e) = &reply {
                    v.message = e.clone();
                }
                v.complete(sent, reply, w, cx)
            },
        );
    }
    fn complete(
        &mut self,
        sent: Sent,
        r: Result<crate::AssistReply>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = sent.mode;

        let Some(stream) = self.streams.remove(mode) else {
            return;
        };
        if matches!(mode, "ask" | "summary") {
            self.session.document_revision += 1;
        }
        let start = stream.started;
        self.log(if r.is_ok() {
            "request_finished"
        } else {
            "request_failed"
        });
        self.session
            .elapsed
            .insert(mode, start.elapsed().as_millis() as u64);
        let run = if mode == "hint" {
            self.session.hint_run.take()
        } else {
            None
        };
        let positions = if matches!(mode, "memory" | "hint") {
            let end = if mode == "memory" {
                sent.cursor.len()
            } else {
                usize::MAX
            };
            actions::turn_positions(sent.snapshot.lines().take(end), &self.lines)
        } else {
            Some(Vec::new())
        };
        if matches!(mode, "memory" | "hint")
            && (sent.goal != self.get("goal", cx) || positions.is_none())
        {
            if let Some(run) = run {
                run.discard(&mut self.hints);
            }
            self.last_analysis.clear();
            self.session.hinted.clear();
            self.session.memory_due = self.ms();
            return;
        }
        let Ok(reply) = r else {
            if let Some(run) = run {
                run.discard(&mut self.hints);
            }
            if mode == "memory" {
                self.session.hint_requested = false;
            }
            self.session.failed.push(mode);
            if mode == "ask" {
                if let Some(q) = self.session.active_question.take() {
                    self.session.failed_questions.push(q);
                }
                if !self.recording && self.busy.is_none() {
                    self.reload(w, cx);
                }
            }
            return;
        };
        self.session.failed.retain(|name| *name != mode);
        match mode {
            "ask" => {
                self.session.active_question = None;
                if !self.recording && self.busy.is_none() {
                    self.reload(w, cx);
                }
            }
            "memory" => {
                self.complete_memory(sent, reply.text, positions.unwrap_or_default(), w, cx);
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
    fn complete_memory(
        &mut self,
        sent: Sent,
        text: String,
        positions: Vec<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = sent.mode;
        let mut topics = self.topics.clone();
        let mut addressed = match merge_memory(
            &mut topics,
            &sent.snapshot,
            &text,
            sent.first..sent.cursor.len(),
            &sent.active,
            &sent.before,
        ) {
            Ok(items) => items,
            Err(e) => {
                self.session.analysis_misses = self.session.analysis_misses.saturating_add(1);
                if self.recording && self.prefs.automatic && self.session.analysis_misses < 3 {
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
        topics.memory["cursor"] = json!(sent.cursor);
        if self.transcript != sent.snapshot {
            conversation::reconcile(&mut topics, &self.transcript);
            addressed.retain_mut(|item| item.remap(&positions, &self.lines));
        }
        if let Err(e) = self.commit_topics(topics, cx) {
            self.session.failed.push(mode);
            self.message = e;
            return;
        }
        self.session.addressed.extend(addressed);
        self.retire_addressed();
        if sent.more {
            self.session.memory_due = self.ms();
            return;
        }
        if self.topics.memory["phase"] == "return" {
            self.session.urgent = true;
        }
        self.last_analysis = if actions::same_speech(&sent.snapshot, &self.lines) {
            self.transcript.clone()
        } else {
            sent.snapshot
        };
        if (self.recording || self.session.finishing)
            && (self.session.hint_requested || self.prefs.automatic)
            && (self.session.hint_requested
                || self.session.urgent
                || self.session.finishing
                || self.ms().saturating_sub(self.last_hint)
                    >= self.get("hint_seconds", cx).parse::<u64>().unwrap_or(15) * 1000)
            && (!self.session.finishing || self.has_reviews())
            && !self.reading_hints()
            && self.hints_ready()
            && let Err(e) = self.request("hint", w, cx)
        {
            self.message = e
        }
    }
    fn complete_hint(&mut self, sent: Sent, run: hints::HintRun, text: String, cx: &App) {
        let Sent {
            snapshot,
            before,
            mode,
            ..
        } = sent;
        let records = hints::records(&text);
        if records.is_empty() {
            run.discard(&mut self.hints);
            self.missed_hint(Instant::now());
            return;
        }
        self.session.hint_misses = 0;
        self.session.retry_hint_at = None;
        if self.message == t("Could not read hints.") {
            self.message.clear();
        }
        let mut topics = self.topics.clone();
        let checks = records
            .iter()
            .flat_map(|r| r["checks"].as_array().into_iter().flatten().cloned())
            .collect::<Vec<_>>();
        let mut sent = store::MeetingTopics {
            topics: before,
            ..Default::default()
        };
        if snapshot != self.transcript {
            conversation::reconcile(&mut sent, &self.transcript);
        }
        conversation::verify(&mut topics, &sent.topics, &checks);
        if self.session.finishing || !self.recording || self.session.stopping {
            run.discard(&mut self.hints);
        } else if self.reading_hints() {
            self.session.held_hints.push((text, run));
        } else {
            let ms = self.ms();
            run.publish(&text, &mut topics, &mut self.hints, ms);
        }
        if let Err(e) = self.commit_topics(topics, cx) {
            self.session.failed.push(mode);
            self.message = e;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{conversation, json, lifetime, merge_memory, store};
    #[test]
    fn cursor_reincludes_growing_speech_but_skips_relabels() {
        let old = "[00:01] Ja · Hi\n[00:02] Rozmówcy · Hello.";
        let memory = json!({"cursor":super::batch(old,&json!({})).2});
        let relabeled = old.replace("Rozmówcy", "Ada");
        assert_eq!(super::batch(&relabeled, &memory).1, 2);
        for words in [
            "Hello. Actually cancel the launch.",
            "HELLO, actually cancel the launch？",
        ] {
            let current = format!("{}\n[00:04] Ja · Okay", relabeled.replace("Hello.", words));
            let lines = current.lines().map(String::from).collect::<Vec<_>>();
            assert_eq!(
                super::actions::turn_positions(old.lines(), &lines),
                Some(vec![0, 1])
            );
            let (batch, first, cursor, _) = super::batch(&current, &memory);
            assert_eq!(first, 1);
            assert_eq!(batch[first]["text"], words);
            assert_eq!(cursor.len(), 3);
        }
    }
    #[gpui_kit::test]
    fn in_flight_memory_keeps_its_snapshot_until_growth_is_analyzed(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                let old = "[00:02] Rozmówcy · Hello.";
                v.captions(old.into(), cx);
                v.recording = true;
                v.begin_session();
                v.hints
                    .push(super::hint_from(&json!({"kind":"ask","text":"Which day?"})).unwrap());
                let sent = |snapshot: &str| super::Sent {
                    mode: "memory",
                    snapshot: snapshot.into(),
                    goal: String::new(),
                    before: vec![],
                    active: vec![],
                    first: 0,
                    cursor: super::batch(snapshot, &json!({})).2,
                    more: false,
                };
                let answer = || {
                    Ok(crate::AssistReply {
                        text: json!({"phase":"discussion","changes":[]}).to_string(),
                        suggested_title: None,
                    })
                };
                v.streams
                    .insert("memory", super::Reply::new(std::sync::mpsc::channel().1));
                let grown = "[00:02] Ada · HELLO, actually cancel the launch？";
                v.captions(grown.into(), cx);
                assert!(v.session.urgent);
                v.complete(sent(old), answer(), w, cx);
                assert_eq!(super::batch(grown, &v.topics.memory).1, 0);
                assert_eq!(v.last_analysis, old);
                assert_eq!(v.session.hinted, old);
                assert_eq!(v.session.last_summary, old);
                assert!(!v.hints[0].hidden);
                assert!(v.streams.contains_key("memory"));
                v.complete(sent(grown), answer(), w, cx);
                assert_eq!(super::batch(grown, &v.topics.memory).1, 1);
                assert_eq!(v.last_analysis, grown);
                assert!(v.streams.contains_key("hint"));
                assert!(!v.hints[0].hidden);
            })
        });
    }

    #[test]
    fn rewritten_answers_must_still_contain_the_quoted_words() {
        let old = "[00:02] Ada · Yes.";
        let mut answers = super::addressed_hints(
            &json!({"addressed":[{"index":0,"turn":0,"quote":"Yes."}]}),
            &[(0, "Should we launch?".into(), String::new())],
            old,
            0..1,
        );
        for (words, valid) in [
            ("YES, on Friday.", true),
            ("Yesterday we had doubts.", false),
            ("No, cancel it.", false),
        ] {
            let lines = [format!("[00:02] Ada · {words}")];
            let positions = super::actions::turn_positions(old.lines(), &lines).unwrap();
            assert_eq!(answers[0].remap(&positions, &lines), valid);
        }
    }

    #[test]
    fn only_a_new_quoted_turn_retires_the_submitted_suggestion() {
        let text = "[00:01] Ja · Kiedy?\n[00:02] Ada · W piątek.\n[00:03] Ada · Później.";
        let active = [(5, "Kiedy?".into(), String::new())];
        let raw = json!({"phase":"discussion","changes":[],"addressed":[
          {"index":0,"turn":0,"quote":"Kiedy?"},
          {"index":0,"turn":1,"quote":"Ada"},
          {"index":0,"turn":2,"quote":"Później"},
          {"index":0,"turn":1,"quote":"."},
          {"index":3,"turn":1,"quote":"W piątek"},
          {"index":0,"turn":1,"quote":"W piątek"}
        ]});
        let answers = merge_memory(
            &mut store::MeetingTopics::default(),
            text,
            &raw.to_string(),
            1..2,
            &active,
            &[],
        )
        .unwrap();
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].index, 5);
        assert_eq!(answers[0].text, "Kiedy?");
    }
    #[test]
    fn checks_require_transcript_evidence_and_a_matching_review() {
        let mut topics = store::MeetingTopics::default();
        let text = "[00:01] Ja · Kiedy?\n[00:02] Ada · W piątek.";
        assert!(merge_memory(&mut topics, text, "} bad {", 0..2, &[], &[]).is_err());
        let raw=json!({"phase":"discussion","changes":[{"title":"Ignored","turn":1,"quote":"Never said"},
            {"title":"Date","intent":"Agree on date","turn":1,"asked":0,"quote":"W piątek","known":"W piątek","state":"answered","gaps":[]}]}).to_string();
        merge_memory(&mut topics, text, &raw, 0..2, &[], &[]).unwrap();
        assert_eq!(topics.topics.len(), 1);
        let mut check = json!({"reason":"Direct answer","id":"item-1","complete":true,"relevant":true,"proof":"Wrong"});
        let before = topics.topics.clone();
        let pending = topics.memory.clone();
        conversation::verify(&mut topics, &before, &[check.clone()]);
        assert!(matches!(topics.topics[0].status, store::TopicStatus::Open));
        check["proof"] = json!("piątek");
        topics.memory = pending;
        conversation::verify(&mut topics, &before, &[check]);
        assert!(matches!(
            topics.topics[0].status,
            store::TopicStatus::Covered
        ));
        assert_eq!(
            lifetime(&json!({"importance":"high","ttl_s":830})).as_secs(),
            600
        );
    }
}
