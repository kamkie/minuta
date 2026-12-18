//! Meeting assistant. Model replies are matched against the exact transcript snapshot sent.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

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
    let changes = data["changes"].as_array().ok_or(bad)?;
    let snapshot = turns(transcript);
    let mut reviews = vec![];
    for change in changes {
        let Some(turn) = change["turn"]
            .as_u64()
            .filter(|i| new.contains(&(*i as usize)))
            .and_then(|i| snapshot.get(i as usize))
        else {
            continue;
        };
        let quote = change["quote"].as_str().unwrap_or("").trim();
        if quote.is_empty() || !turn["text"].as_str().unwrap_or("").contains(quote) {
            continue;
        }
        let title = change["title"].as_str().unwrap_or_default().trim();
        let topic = topics.topics.iter_mut().find(|t| {
            change["id"].is_string() && t.fields.get("id") == Some(&change["id"])
                || !title.is_empty() && hint_key(&t.title) == hint_key(title)
        });
        let item = if let Some(item) = topic {
            item
        } else {
            if title.is_empty()
                || topics.memory["removed"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|v| v.as_str() == Some(&hint_key(title))))
            {
                continue;
            }
            let mut fields = serde_json::Map::new();
            let mut number = topics.topics.len() + 1;
            while topics.topics.iter().any(|t| {
                t.fields
                    .get("id")
                    .is_some_and(|v| *v == format!("item-{number}"))
            }) {
                number += 1;
            }
            fields.insert("id".into(), json!(format!("item-{number}")));
            topics.topics.push(store::Topic {
                title: title.into(),
                status: store::TopicStatus::Open,
                detail: String::new(),
                quote: String::new(),
                fields,
            });
            topics.topics.last_mut().unwrap()
        };
        if item.fields.get("manual") == Some(&Value::Bool(true))
            && !matches!(item.status, store::TopicStatus::Open)
        {
            continue;
        }
        let evidence = json!({"index":turn["index"],"time":turn["time"],"speaker":turn["speaker"],"quote":quote});
        item.fields.insert("evidence".into(), evidence.clone());
        item.detail = change["known"].as_str().unwrap_or("").to_string();
        item.quote = quote.into();
        item.fields.insert("gaps".into(), change["gaps"].clone());
        item.fields
            .insert("intent".into(), change["intent"].clone());
        if let Some(question) = change["asked"]
            .as_u64()
            .filter(|i| {
                (*i as usize) >= new.start.saturating_sub(3)
                    && *i <= turn["index"].as_u64().unwrap_or_default()
            })
            .and_then(|i| snapshot.get(i as usize))
        {
            let asked = json!({"index":question["index"],"time":question["time"],"speaker":question["speaker"],"quote":question["text"]});
            item.fields.insert("asked".into(), asked.clone());
            item.fields.entry("question").or_insert(asked);
        }
        if matches!(
            change["state"].as_str(),
            Some("negative" | "answered" | "deferred")
        ) && change["gaps"].as_array().is_some_and(Vec::is_empty)
            && !turn["speaker"].as_str().unwrap_or("").ends_with("(?)")
        {
            reviews.push(json!({"id":item.fields.get("id"),"title":item.title,"question":item.fields.get("question"),
                    "quote":quote,"evidence":evidence,"known":item.detail,"state":change["state"],"speaker":turn["speaker"]}));
        }
    }
    if !topics.memory.is_object() {
        topics.memory = json!({});
    }
    for key in ["phase", "focus", "role", "purpose"] {
        topics.memory[key] = data[key].clone();
    }
    topics.memory["reviews"] = json!(reviews);
    Ok(addressed_hints(&data, active, transcript, new))
}

fn apply_check(topics: &mut store::MeetingTopics, check: &Value) {
    if check["complete"] != true || check["relevant"] != true || !check["id"].is_string() {
        return;
    }
    let proof = check["proof"].as_str().unwrap_or("").trim();
    if proof.is_empty() {
        return;
    }
    let Some(review) = topics.memory["reviews"]
        .as_array()
        .and_then(|rs| rs.iter().find(|r| r["id"] == check["id"]))
    else {
        return;
    };
    if let Some(item) = topics
        .topics
        .iter_mut()
        .find(|t| t.fields.get("id") == Some(&check["id"]))
        && review["quote"] == item.quote
        && item.quote.contains(proof)
    {
        item.status = if review["state"] == "deferred" {
            store::TopicStatus::Deferred
        } else {
            store::TopicStatus::Covered
        };
    }
}
fn lifetime(item: &Value) -> Duration {
    let (min, max) = match item["importance"].as_str() {
        Some("high") => (180, 600),
        Some("low") => (60, 119),
        _ => (120, 179),
    };
    Duration::from_secs(item["ttl_s"].as_u64().unwrap_or(min).clamp(min, max))
}

fn hint_from(item: &Value) -> Option<Hint> {
    let text = item["text"].as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    Some(Hint {
        text: text.into(),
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
fn snapshot(h: &Hint) -> Value {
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
    fn hints_from(&mut self, raw: &str, topics: &mut store::MeetingTopics, previous: &[String]) {
        let mut history = topics.memory["history"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mut added = Vec::new();
        for line in raw.lines() {
            let Ok(item) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if let Some(checks) = item["checks"].as_array() {
                for check in checks {
                    apply_check(topics, check);
                }
            }
            if self.ui.finishing {
                continue;
            }
            let Some(h) = hint_from(&item) else { continue };
            let update = item["update"]
                .as_u64()
                .and_then(|i| previous.get(i as usize));
            if let Some(old) = self.hints.iter_mut().find(|old| {
                update == Some(&old.text)
                    || old.text.eq_ignore_ascii_case(&h.text)
                    || (!h.intent.is_empty() && h.intent == old.intent && !old.hidden)
            }) {
                if old.pinned || old.hidden {
                    continue;
                }
                old.hidden = true;
            }
            if topics.memory["dismissed"].as_array().is_some_and(|items| {
                items
                    .iter()
                    .any(|d| d.as_str().is_some_and(|s| hint_key(s) == hint_key(&h.text)))
            }) {
                continue;
            }
            let mut stored = snapshot(&h);
            stored["at"] = self.ms().into();
            history.push(stored);
            added.push(h);
        }
        if !topics.memory.is_object() {
            topics.memory = json!({});
        }
        topics.memory["history"] = Value::Array(history);
        if !added.is_empty() {
            self.ui.undone = None;
            self.hints.extend(added);
        }
        for h in &mut self.hints {
            if !h.pinned
                && !h.topic.is_empty()
                && topics.topics.iter().any(|v| {
                    v.fields.get("id").is_some_and(|id| *id == h.topic)
                        && !matches!(v.status, store::TopicStatus::Open)
                })
            {
                h.hidden = true;
            }
        }
    }
    fn question_state(&self, cx: &App) -> workspace::QueuedQuestion {
        workspace::QueuedQuestion {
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
    pub(super) fn automate(&mut self, dt: Duration, w: &mut Window, cx: &mut Context<Self>) {
        if !self.reading_hints() && !self.ui.addressed.is_empty() {
            self.retire_addressed();
            cx.notify();
        }
        if !self.reading_hints() && !self.ui.held_hints.is_empty() {
            let mut topics = self.topics.clone();
            for (raw, shown) in std::mem::take(&mut self.ui.held_hints) {
                self.hints_from(&raw, &mut topics, &shown);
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
            if key == "ask" && self.ui.queued_question.take() != Some(self.question_state(cx)) {
                self.message = tr(
                    "Question changed. Send it again.",
                    "Pytanie zmieniono. Wyślij je ponownie.",
                )
                .into();
                cx.notify();
                return;
            }
            if let Err(e) = self.request(key, w, cx) {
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
                && self.last_analysis != self.transcript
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
            }
            let every = |k: &str, default: u64| {
                self.get(k, cx)
                    .parse::<u64>()
                    .unwrap_or(default)
                    .clamp(3, 3600)
                    * 1000
            };
            let interim = self.prefs.listen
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
                && !self.ui.failed.contains(&"hint")
                && !self.reading_hints()
            {
                if changed && ms >= self.ui.memory_due {
                    self.ui.memory_due = ms + 5000;
                    mode = Some("memory");
                } else if due
                    && (interim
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
        if !self.prefs.analysis && mode != "final" {
            return Err(t(
                "Analysis is off. Enable it in Models and account to ask questions via the API.",
            )
            .into());
        }
        if mode == "ask" {
            if self.processing == Some("ask") {
                return Ok(());
            }
            let text = self.get("question", cx);
            if text.trim().is_empty() {
                return Err(t("Enter a question.").into());
            }
            if self.transcript.is_empty() && self.ui.image.is_none() {
                if self.recording {
                    return Err(t("Wait for the first complete turn or add an image.").into());
                }
                if self.summary.is_empty() && !self.questions.iter().any(|q| q.answer.is_some()) {
                    return Err(t("No meeting content. Add an image to your question.").into());
                }
            }
            if self.ui.ask_retry.as_ref().is_some_and(|q| q != &text) {
                self.ui.request_id = None;
                self.ui.ask_retry = None;
            }
        }
        if self.processing.is_some() || self.busy.is_some() {
            if mode == "ask" {
                self.ui.queued_question = Some(self.question_state(cx));
            }
            if self.processing != Some(mode) && (mode == "ask" || self.ui.queued != Some("ask")) {
                self.ui.queued = Some(mode);
            }
            return Ok(());
        }
        let id = self
            .id
            .clone()
            .ok_or(tr("Open a meeting.", "Otwórz spotkanie."))?;
        let question = self.get("question", cx);
        let sent_image = (mode == "ask").then(|| self.ui.image.clone()).flatten();
        let image = if mode == "ask" {
            self.ui.image.as_ref().map(|img| STANDARD.encode(img))
        } else {
            None
        };
        if matches!(mode, "memory" | "hint") {
            self.save_topics(cx)?;
        }
        let snapshot = self.transcript.clone();
        let (batch, first, cursor, more) = if matches!(mode, "memory" | "hint") {
            batch(&snapshot, &self.topics.memory)
        } else {
            (vec![], 0, vec![], false)
        };
        let auto = mode == "memory" || mode == "hint" && first < cursor.len();
        let mode = if auto { "memory" } else { mode };
        let shown = self
            .hints
            .iter()
            .filter(|h| !h.hidden && !h.pinned)
            .map(|h| h.text.clone())
            .collect::<Vec<_>>();
        let current = self
            .hints
            .iter()
            .filter(|h| !h.hidden && !h.pinned)
            .map(self::snapshot)
            .collect::<Vec<_>>();
        let focus = if mode == "ask" {
            question.clone()
        } else {
            format!(
                "{} {} {}",
                self.get("goal", cx),
                self.topics.memory["focus"],
                self.topics
                    .topics
                    .iter()
                    .filter(|topic| matches!(topic.status, store::TopicStatus::Open))
                    .map(|topic| topic.title.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        };
        let priority = self.ui.priority.clone();
        let requested = self.ui.hint_requested && priority.is_empty();
        let wait_ms = self
            .ui
            .waiting
            .remove(mode)
            .filter(|_| !requested)
            .map(|from| self.ms().saturating_sub(from));
        if mode == "hint" {
            self.ui.priority.clear();
            self.ui.hint_requested = false;
            self.ui.urgent = false;
            self.last_hint = self.ms();
            self.ui.hinted = snapshot.clone();
            self.ui.last_preview = self.meter["preview"].as_str().unwrap_or_default().into();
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
        let extra = crate::notes::Extra {
            image,
            goal: self.get("goal", cx),
            context: json!({"phase":self.topics.memory["phase"],"focus":self.topics.memory["focus"],"role":self.topics.memory["role"],"purpose":self.topics.memory["purpose"]}),
            requirements: super::documents::excerpts(&self.ui.files, &focus, &snapshot),
            topics: self.topics.topics.clone(),
            turns: batch,
            first_new: first,
            guidance: json!({"priority":priority,"reviews":self.topics.memory["reviews"],"interim":self.meter["preview"],"requested":requested,"while_listening":self.prefs.listen,"current":current,"reword":requested&&!shown.is_empty(),"pinned":self.topics.memory["pins"],"dismissed":self.topics.memory["dismissed"]}),
            recent_hints: self.hints.iter().take(20).map(|h| h.text.clone()).collect(),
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
            request_id: (mode == "ask").then(|| {
                self.ui
                    .request_id
                    .get_or_insert_with(|| {
                        format!(
                            "{}-{}",
                            id,
                            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
                        )
                    })
                    .clone()
            }),
            glossary: self.config(cx).keywords,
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
            reply_to: self.reply,
            after: !self.recording,
        };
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
                let Ok(reply) = r else {
                    v.ui.failed.push(mode);
                    if mode == "ask" {
                        v.ui.ask_retry = Some(question);
                    }
                    return;
                };
                v.ui.failed.retain(|name| *name != mode);
                match mode {
                    "ask" => {
                        if v.get("question", cx) == question {
                            v.set("question", "", w, cx);
                        }
                        if v.ui.image == sent_image {
                            v.ui.image = None;
                        }
                        v.ui.request_id = None;
                        v.ui.ask_retry = None;
                        v.reply = None;
                        if v.busy.is_none() {
                            v.reload(w, cx);
                        }
                    }
                    "memory" => {
                        let mut topics = v.topics.clone();
                        let addressed = match merge_memory(
                            &mut topics,
                            &snapshot,
                            &reply.text,
                            first..cursor.len(),
                            &active,
                        ) {
                            Ok(items) => items,
                            Err(e) => {
                                v.ui.failed.push(mode);
                                v.message = e;
                                return;
                            }
                        };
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
                        v.last_analysis = snapshot;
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
                            && (v.ui.hint_requested
                                || v.prefs.listen
                                || v.topics.memory["phase"] != "listening")
                            && let Err(e) = v.request("hint", w, cx)
                        {
                            v.message = e
                        }
                    }
                    "hint" => {
                        if v.reading_hints() && v.recording {
                            v.ui.held_hints.push((reply.text, shown));
                            return;
                        }
                        let mut topics = v.topics.clone();
                        v.hints_from(&reply.text, &mut topics, &shown);
                        if let Err(e) = v.commit_topics(topics, cx) {
                            v.ui.failed.push(mode);
                            v.message = e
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
    use super::{apply_check, json, lifetime, merge_memory, store};
    #[test]
    fn only_a_new_quoted_turn_retires_the_submitted_suggestion() {
        let text = "[00:01] Ja · Kiedy?\n[00:02] Ada · W piątek.\n[00:03] Ada · Później.";
        let active = [(5, "Kiedy?".into(), String::new())];
        let raw = json!({"changes":[],"addressed":[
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
        assert!(merge_memory(&mut topics, text, "} bad {", 0..2, &[]).is_err());
        let raw=json!({"changes":[{"title":"Ignored","turn":1,"quote":"Never said"},
            {"title":"Date","turn":1,"asked":0,"quote":"W piątek","known":"W piątek","state":"answered","gaps":[]}]}).to_string();
        merge_memory(&mut topics, text, &raw, 0..2, &[]).unwrap();
        assert_eq!(topics.topics.len(), 1);
        let mut check = json!({"id":"item-1","complete":true,"relevant":true,"proof":"Wrong"});
        apply_check(&mut topics, &check);
        assert!(matches!(topics.topics[0].status, store::TopicStatus::Open));
        check["proof"] = json!("piątek");
        apply_check(&mut topics, &check);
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
