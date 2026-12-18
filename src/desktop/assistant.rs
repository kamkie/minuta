//! Meeting assistant. Model replies are matched against the exact transcript snapshot sent.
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
}
impl Addressed {
    pub(super) fn remap(&mut self, positions: &[usize], lines: &[String]) {
        if let Some(&index) = positions.get(self.turn) {
            self.turn = index;
            self.line.clone_from(&lines[index]);
        }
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
            if !new.contains(&turn)
                || hint_key(quote).is_empty()
                || !actions::split_line(line).2.contains(quote)
            {
                return None;
            }
            Some(Addressed {
                index: *index,
                text: text.clone(),
                turn,
                line: line.to_owned(),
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

fn turn_hash(turn: &Value) -> i32 {
    let text = format!(
        "{}{}{}",
        turn["time"].as_str().unwrap_or_default(),
        if turn["speaker"] == "Ja" {
            " mic "
        } else {
            " remote "
        },
        turn["text"].as_str().unwrap_or_default()
    );
    text.encode_utf16().fold(2166136261u32, |h, v| {
        (h ^ u32::from(v)).wrapping_mul(16777619)
    }) as i32
}
fn batch(text: &str, memory: &Value) -> (Vec<Value>, usize, Vec<i32>, bool) {
    let turns = turns(text);
    let hashes = turns.iter().map(turn_hash).collect::<Vec<_>>();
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
        if let Some(run) = self.ui.hint_run.as_mut()
            && run.goal == goal
        {
            run.preview(&self.output, &self.topics, &mut self.hints);
        }
    }
    pub(super) fn hint_placeholder(&self) -> &'static str {
        if matches!(self.processing, Some("hint" | "memory")) {
            return tr("Preparing a hint…", "Przygotowuję podpowiedź…");
        }
        if !self.prefs.listen
            && self.ms().saturating_sub(self.ui.preview_ms) >= 15000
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
        if !self.ui.priority.is_empty()
            && !self.topics.topics.iter().any(|t| {
                t.fields.get("id").is_some_and(|id| *id == self.ui.priority)
                    && conversation::open(t)
            })
        {
            self.ui.priority.clear();
        }
    }
    pub(super) fn can_ask(&self) -> bool {
        self.processing != Some("ask")
            && self.ui.queued_question.is_none()
            && self.busy.is_none()
            && !self.ui.finishing
    }
    pub(super) fn question_state(&self, cx: &App) -> workspace::QueuedQuestion {
        workspace::QueuedQuestion {
            request_id: None,
            text: self.get("question", cx),
            image: self.ui.image.clone(),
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
        for answer in self.ui.addressed.drain(..) {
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
        self.ui.hint_misses = self.ui.hint_misses.saturating_add(1);
        if self.recording && self.prefs.automatic && self.ui.hint_misses < 3 {
            self.ui.retry_hint_at =
                Some(now + Duration::from_secs(u64::from(self.ui.hint_misses) * 5));
        } else {
            self.ui.retry_hint_at = None;
            self.ui.failed.push("hint");
        }
        self.message = t("Could not read hints.").into();
    }

    fn hints_ready(&self) -> bool {
        !self.ui.failed.contains(&"hint")
            && self.ui.retry_hint_at.is_none_or(|at| Instant::now() >= at)
    }

    pub(super) fn automate(&mut self, dt: Duration, w: &mut Window, cx: &mut Context<Self>) {
        if !self.reading_hints() && !self.ui.addressed.is_empty() {
            self.retire_addressed();
            cx.notify();
        }
        if !self.reading_hints() && !self.ui.held_hints.is_empty() {
            let mut topics = self.topics.clone();
            let ms = self.ms();
            for (raw, run) in std::mem::take(&mut self.ui.held_hints) {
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
        if self.processing.is_some() || self.busy.is_some() {
            return;
        }
        if let Some(key) = self.ui.queued.take()
            && (self.recording || key == "ask")
        {
            let queued = self.ui.queued_question.take();
            if let Err(e) = self.request_with(key, queued.clone(), w, cx) {
                if let Some(q) = queued {
                    self.ui.failed_questions.push(q);
                }
                self.message = e;
                cx.notify();
            }
            return;
        }
        let mut mode = None;
        if self.ui.finishing {
            if std::mem::take(&mut self.ui.pending_repair) {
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
                && self.prefs.automatic
                && !self.transcript.is_empty()
                && (self.last_analysis != self.transcript
                    || (!self.ui.failed.contains(&"hint")
                        && self.topics.memory["reviews"]
                            .as_array()
                            .is_some_and(|r| !r.is_empty())))
                && !self.ui.failed.contains(&"memory")
            {
                mode = Some("memory");
            } else if std::mem::take(&mut self.end_after)
                && !self.transcript.is_empty()
                && (self.meter["revision"].as_u64().unwrap_or_default() > 0
                    || self.transcript != self.ui.initial_text)
            {
                mode = Some("final");
            } else {
                self.ui.finishing = false;
                self.set("pair", "", w, cx);
                let mut title = self.get("title", cx);
                if title.is_empty() && !self.ui.suggested.is_empty() {
                    let new = self.ui.suggested.clone();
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
                if title.is_empty() {
                    title = self
                        .history
                        .iter()
                        .find(|m| Some(&m.id) == self.id.as_ref())
                        .map(|m| m.title.clone())
                        .unwrap_or_else(|| t("Meeting").into())
                }
                self.set("title", title.clone(), w, cx);
                self.set("title_edit", title, w, cx);
                self.ui.rename = true;
                cx.notify();
                return;
            }
        } else if self.recording && !self.paused && self.prefs.analysis {
            let ms = self.ms();
            let preview = self.meter["preview"].as_str().unwrap_or_default();
            if preview.is_empty() {
                self.ui.preview_ms = ms;
                self.ui.last_preview.clear();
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
                && ms.saturating_sub(self.ui.preview_ms) >= 15000
                && self.ui.last_preview != preview;
            let due = ms.saturating_sub(self.last_hint) >= every("hint_seconds", 15)
                || self.ui.urgent
                || self.ui.hint_requested;
            let changed = !self.transcript.is_empty() && self.last_analysis != self.transcript;
            if self.prefs.auto_notes
                && !self.transcript.is_empty()
                && self.ui.last_summary != self.transcript
                && !self.ui.failed.contains(&"summary")
                && ms.saturating_sub(self.last_summary) >= every("summary_seconds", 180)
            {
                mode = Some("summary");
            } else if self.prefs.automatic
                && !self.ui.failed.contains(&"memory")
                && self
                    .ui
                    .retry_analysis_at
                    .is_none_or(|t| Instant::now() >= t)
            {
                if changed && ms >= self.ui.memory_due {
                    self.ui.memory_due = ms + 5000;
                    mode = Some("memory");
                } else if (due || self.ui.retry_hint_at.is_some())
                    && self.hints_ready()
                    && !self.reading_hints()
                    && (interim
                        || self.ui.retry_hint_at.is_some()
                        || self.ui.urgent
                        || self.ui.hint_requested
                        || self.ui.hinted != self.transcript)
                    && (!self.transcript.is_empty() || interim)
                {
                    mode = Some("hint");
                }
            }
        }
        if let Some(mode) = mode
            && let Err(e) = self.request(mode, w, cx)
        {
            self.ui.failed.push(mode);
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
        retry: Option<workspace::QueuedQuestion>,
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
            self.ui.hint_requested = false;
            return Err(t("Wait for the first complete turn.").into());
        }
        let id = self
            .id
            .clone()
            .ok_or(tr("Open a meeting.", "Otwórz spotkanie."))?;
        let mut submitted = None;
        if mode == "ask" {
            if !self.can_ask() {
                return Ok(());
            }
            if let Some(e) = &self.ui.questions_error {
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
            self.ui
                .failed_questions
                .retain(|q| q.request_id != draft.request_id);
            if fresh {
                self.set("question", "", w, cx);
                self.ui.image = None;
                self.reply = None;
            }
            submitted = Some(draft);
        }
        if self.processing.is_some() || self.busy.is_some() {
            if mode == "ask" {
                self.ui.queued_question = submitted;
            }
            if self.processing != Some(mode) && (mode == "ask" || self.ui.queued != Some("ask")) {
                self.ui.queued = Some(mode);
            }
            return Ok(());
        }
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
            if !self.ui.hint_requested
                && !(self.ui.finishing
                    && self.topics.memory["reviews"]
                        .as_array()
                        .is_some_and(|r| !r.is_empty()))
            {
                return Ok(());
            }
        }
        let auto = matches!(mode, "memory" | "hint") && first < cursor.len();
        let mode = if auto {
            "memory"
        } else if mode == "memory" {
            "hint"
        } else {
            mode
        };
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
        let focus = if mode == "ask" {
            question.clone()
        } else {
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
        };
        let priority = self.ui.priority.clone();
        let requested = self.ui.hint_requested && priority.is_empty();
        let wait_ms = self
            .ui
            .waiting
            .remove(mode)
            .filter(|_| !requested)
            .map(|from| self.ms().saturating_sub(from));
        let preview = self.meter["preview"].as_str().unwrap_or_default().trim();
        let interim = if !self.ui.finishing
            && (self.ui.hint_requested
                || (self.prefs.listen
                    && !self.quiet()
                    && self.ms().saturating_sub(self.ui.preview_ms) >= 15000
                    && preview != self.ui.last_preview))
        {
            preview
                .chars()
                .skip(preview.chars().count().saturating_sub(2000))
                .collect::<String>()
        } else {
            String::new()
        };
        let listening = !self.ui.finishing
            && priority.is_empty()
            && self.prefs.listen
            && (self.topics.memory["phase"] == "listening" || !interim.is_empty());
        let reword = requested && !prior.is_empty();
        if mode == "hint" {
            self.ui.retry_hint_at = None;
            self.ui.priority.clear();
            self.ui.hint_requested = false;
            self.ui.urgent = false;
            self.last_hint = self.ms();
            self.ui.hinted = snapshot.clone();
            if !interim.is_empty() {
                self.ui.last_preview = preview.into();
            }
            if (self.ui.finishing || self.quiet() && !requested && priority.is_empty())
                && !self.topics.memory["reviews"]
                    .as_array()
                    .is_some_and(|r| !r.is_empty())
            {
                return Ok(());
            }
            let mut echoes = hints::questions(&snapshot);
            echoes.extend(hints::questions(&interim));
            if self.prefs.use_qa
                && let Some(q) = self.questions.iter().rev().find(|q| q.answer.is_some())
            {
                echoes.push(hint_key(&q.question));
            }
            self.ui.hint_run = Some(hints::HintRun {
                prior,
                priority: priority.clone(),
                invited: requested || listening,
                reword,
                echoes,
                goal: self.get("goal", cx),
                ..Default::default()
            });
        }
        if mode == "summary" {
            self.last_summary = self.ms();
            self.ui.last_summary = snapshot.clone();
        }
        let active = self
            .hints
            .iter()
            .enumerate()
            .filter(|(index, h)| {
                !h.hidden
                    && !h.pinned
                    && h.topic.is_empty()
                    && !self.ui.addressed.iter().any(|a| a.index == *index)
            })
            .map(|(index, h)| (index, h.text.clone(), h.intent.clone()))
            .collect::<Vec<_>>();
        let before = self.topics.topics.clone();
        let sent_goal = self.get("goal", cx);
        let context = if mode == "memory" {
            batch
                .iter()
                .filter_map(|t| t["text"].as_str())
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            String::new()
        };
        let history = self.topics.memory["history"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let extra = crate::notes::Extra {
            image,
            goal: self.get("goal", cx),
            context: json!({"phase":self.topics.memory["phase"],"focus":self.topics.memory["focus"],"role":self.topics.memory["role"],"purpose":self.topics.memory["purpose"]}),
            requirements: if matches!(mode, "ask" | "hint" | "memory") {
                super::documents::excerpts(
                    &self.ui.files,
                    &focus,
                    if mode == "memory" {
                        &context
                    } else {
                        &snapshot
                    },
                )
            } else {
                vec![]
            },
            topics: self.topics.topics.clone(),
            turns: batch,
            first_new: first,
            guidance: json!({"priority":priority,"reviews":self.topics.memory["reviews"],"interim":interim,"requested":requested,"while_listening":listening,"current":current,"reword":reword,"pinned":self.topics.memory["pins"],"dismissed":self.topics.memory["dismissed"]}),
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
            active_hints: active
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
        };
        let model = self.get(&format!("{mode}_model"), cx);
        let request = crate::Request {
            request_id: submitted.as_ref().and_then(|q| q.request_id.clone()),
            glossary: actions::entries(&self.get("words", cx)),
            account: self.prefs.account.clone(),
            model: model.clone(),
            mode: mode.into(),
            prompt: if mode == "memory" {
                String::new()
            } else {
                self.get(&format!("{mode}_prompt"), cx)
            },
            previous: self.summary.clone(),
            question: question.clone(),
            extra,
            reply_to: submitted.as_ref().and_then(|q| q.reply),
            after: !self.recording,
        };
        if submitted.is_some() {
            self.ui.answer_scroll.scroll_to_bottom();
        }
        self.ui.active_question = submitted;
        let after = request.after && mode == "ask";
        let (tx, rx) = mpsc::channel();
        let tx = crate::ReplyStream::new(tx);
        let first_delta = tx.first.clone();
        self.stream = Some(rx);
        self.processing = Some(mode);
        self.output.clear();
        let start = Instant::now();
        self.log(if auto {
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
                let reply = crate::assist(&b, id.clone(), request, tx).await?;
                let elapsed = start.elapsed().as_millis() as u64;
                let first_ms = first_delta
                    .get()
                    .map_or(elapsed, |t| t.duration_since(start).as_millis() as u64);
                if let Ok(sample) = serde_json::from_value(
                    json!({"wait_ms":wait_ms,"first_ms":first_ms,"total_ms":elapsed}),
                ) {
                    let _ = crate::record_timing(
                        &b,
                        id,
                        if after { "followup" } else { mode }.into(),
                        model,
                        sample,
                    );
                }
                Ok(reply)
            },
            move |v, r, w, cx| {
                v.processing = None;
                v.stream = None;
                v.output.clear();
                v.log(if r.is_ok() {
                    "request_finished"
                } else {
                    "request_failed"
                });
                v.ui.elapsed
                    .insert(mode, start.elapsed().as_millis() as u64);
                let run = if mode == "hint" {
                    v.ui.hint_run.take()
                } else {
                    None
                };
                let positions = if matches!(mode, "memory" | "hint") {
                    let end = if mode == "memory" {
                        cursor.len()
                    } else {
                        usize::MAX
                    };
                    actions::turn_positions(snapshot.lines().take(end), &v.lines)
                } else {
                    Some(Vec::new())
                };
                if matches!(mode, "memory" | "hint")
                    && (sent_goal != v.get("goal", cx) || positions.is_none())
                {
                    if let Some(run) = run {
                        run.discard(&mut v.hints);
                    }
                    v.last_analysis.clear();
                    v.ui.hinted.clear();
                    v.ui.memory_due = v.ms();
                    return;
                }
                let Ok(reply) = r else {
                    if let Some(run) = run {
                        run.discard(&mut v.hints);
                    }
                    if mode == "memory" {
                        v.ui.hint_requested = false;
                    }
                    v.ui.failed.push(mode);
                    if mode == "ask" {
                        if let Some(q) = v.ui.active_question.take() {
                            v.ui.failed_questions.push(q);
                        }
                        if v.busy.is_none() {
                            v.reload(w, cx);
                        }
                    }
                    return;
                };
                v.ui.failed.retain(|name| *name != mode);
                match mode {
                    "ask" => {
                        v.ui.active_question = None;
                        if v.busy.is_none() {
                            v.reload(w, cx);
                        }
                    }
                    "memory" => {
                        let mut topics = v.topics.clone();
                        let mut addressed = match merge_memory(
                            &mut topics,
                            &snapshot,
                            &reply.text,
                            first..cursor.len(),
                            &active,
                            &before,
                        ) {
                            Ok(items) => items,
                            Err(e) => {
                                v.ui.analysis_misses = v.ui.analysis_misses.saturating_add(1);
                                if v.recording && v.prefs.automatic && v.ui.analysis_misses < 3 {
                                    v.ui.retry_analysis_at = Some(
                                        Instant::now()
                                            + Duration::from_secs(
                                                u64::from(v.ui.analysis_misses) * 5,
                                            ),
                                    );
                                } else {
                                    v.ui.failed.push(mode);
                                }
                                if v.ui.hint_requested || v.ui.failed.contains(&mode) {
                                    v.message = e;
                                }
                                return;
                            }
                        };
                        v.ui.analysis_misses = 0;
                        v.ui.retry_analysis_at = None;
                        if v.transcript != snapshot {
                            conversation::reconcile(&mut topics, &v.transcript);
                            for item in &mut addressed {
                                item.remap(positions.as_deref().unwrap_or_default(), &v.lines);
                            }
                        }
                        topics.memory["cursor"] = json!(cursor);
                        if let Err(e) = v.commit_topics(topics, cx) {
                            v.ui.failed.push(mode);
                            v.message = e;
                            return;
                        }
                        v.ui.addressed.extend(addressed);
                        v.retire_addressed();
                        if more {
                            v.ui.memory_due = v.ms();
                            if v.ui.hint_requested && v.recording && v.ui.queued.is_none() {
                                v.ui.queued = Some("hint");
                            }
                            return;
                        }
                        if v.topics.memory["phase"] == "return" {
                            v.ui.urgent = true;
                        }
                        v.last_analysis = if v.lines.len() == snapshot.lines().count() {
                            v.transcript.clone()
                        } else {
                            snapshot
                        };
                        if (v.recording || v.ui.finishing)
                            && (v.ui.hint_requested || v.prefs.automatic)
                            && (v.ui.hint_requested
                                || v.ui.urgent
                                || v.ui.finishing
                                || v.ms().saturating_sub(v.last_hint)
                                    >= v.get("hint_seconds", cx).parse::<u64>().unwrap_or(15)
                                        * 1000)
                            && (!v.ui.finishing
                                || v.topics.memory["reviews"]
                                    .as_array()
                                    .is_some_and(|r| !r.is_empty()))
                            && !v.reading_hints()
                            && (v.ui.finishing || v.hints_ready())
                            && let Err(e) = v.request("hint", w, cx)
                        {
                            v.message = e
                        }
                    }
                    "hint" => {
                        let Some(run) = run else {
                            return;
                        };
                        let records = hints::records(&reply.text);
                        if records.is_empty() {
                            run.discard(&mut v.hints);
                            v.missed_hint(Instant::now());
                            return;
                        }
                        v.ui.hint_misses = 0;
                        v.ui.retry_hint_at = None;
                        if v.message == t("Could not read hints.") {
                            v.message.clear();
                        }
                        let mut topics = v.topics.clone();
                        let checks = records
                            .iter()
                            .flat_map(|r| r["checks"].as_array().into_iter().flatten().cloned())
                            .collect::<Vec<_>>();
                        let mut sent = store::MeetingTopics {
                            topics: before,
                            ..Default::default()
                        };
                        if snapshot != v.transcript {
                            conversation::reconcile(&mut sent, &v.transcript);
                        }
                        conversation::verify(&mut topics, &sent.topics, &checks);
                        if v.ui.finishing || !v.recording || v.busy.is_some() {
                            run.discard(&mut v.hints);
                        } else if v.reading_hints() {
                            v.ui.held_hints.push((reply.text, run));
                        } else {
                            let ms = v.ms();
                            run.publish(&reply.text, &mut topics, &mut v.hints, ms);
                        }
                        if let Err(e) = v.commit_topics(topics, cx) {
                            v.ui.failed.push(mode);
                            v.message = e;
                        }
                    }
                    _ => {
                        v.summary = reply.text;
                        if mode == "final" {
                            v.ui.tab = Tab::Brief;
                            v.close_modal(w, cx);
                            v.reload(w, cx);
                        }
                        if let Some(title) = reply.suggested_title {
                            v.ui.suggested = title;
                        }
                    }
                }
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{conversation, json, lifetime, merge_memory, store};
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
