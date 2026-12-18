use super::*;
use crate::quality::Action as Edit;

pub(super) fn entries(s: &str) -> Vec<String> {
    let mut list = Vec::new();
    for word in s
        .split([',', '\n', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !list.iter().any(|v: &String| v.eq_ignore_ascii_case(word)) {
            list.push(word.to_owned())
        }
    }
    list
}

pub(super) fn split_line(s: &str) -> (&str, &str, &str) {
    if let Some((stamp, body)) = s.strip_prefix('[').and_then(|s| s.split_once("] "))
        && let Some((speaker, text)) = body.split_once(" · ")
    {
        (stamp, speaker, text)
    } else {
        ("", "", s)
    }
}

// The audio streams complete independently. Match old utterances in order,
// allowing insertions and remote speaker identification without treating either as an edit.
pub(super) fn turn_positions<'a>(
    old: impl Iterator<Item = &'a str>,
    current: &[String],
) -> Option<Vec<usize>> {
    let mut available = current.iter().enumerate();
    old.map(|line| {
        let (time, speaker, text) = split_line(line);
        available.find_map(|(i, candidate)| {
            let (t, s, words) = split_line(candidate);
            (time == t && (speaker == "Ja") == (s == "Ja") && text == words).then_some(i)
        })
    })
    .collect()
}

impl Desktop {
    pub(super) fn persist(&mut self, cx: &App) -> Result<()> {
        self.prefs.fields = SETTINGS
            .iter()
            .filter_map(|(k, _)| {
                let value = self.get(k, cx);
                (!k.ends_with("_prompt") || value != prompt(k)).then(|| (k.to_string(), value))
            })
            .collect();
        self.prefs
            .glossary
            .insert(self.prefs.account.clone(), self.get("words", cx));
        self.prefs.remember_profile();
        self.prefs.save(&self.backend.root)
    }
    pub(super) fn config(&self, cx: &App) -> live::Settings {
        live::Settings {
            account: self.prefs.account.clone(),
            model: self.get("speech", cx).trim().into(),
            languages: entries(&self.get("languages", cx).to_lowercase()),
            keywords: entries(&self.get("words", cx))
                .into_iter()
                .take(if self.get("speech", cx).starts_with("gemini-") {
                    1000
                } else {
                    usize::MAX
                })
                .collect(),
            delay: self.get("delay", cx),
            context: self.get("context", cx),
            adaptive: self.prefs.adaptive,
            polish_context: self.prefs.polish_context,
            voices: self.prefs.voices && self.accounts["voices"] == true,
        }
    }
    pub(super) fn captions(&mut self, text: String, cx: &mut Context<Self>) {
        if self.recording
            && self.transcript != text
            && text
                .lines()
                .last()
                .is_some_and(|s| s.ends_with(['?', '？']) && !s.contains("] Ja · "))
        {
            self.ui.urgent = true;
        }
        if self.transcript == text {
            return;
        }
        if self.recording && self.transcript != text {
            let ms = self.ms();
            for key in ["summary", "hint", "memory"] {
                self.ui.waiting.entry(key).or_insert(ms);
            }
        }
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        let same = lines
            .iter()
            .zip(self.lines.iter())
            .take_while(|(a, b)| a == b)
            .count();
        if !self.topics.topics.is_empty() || self.topics.memory["reviews"].is_array() {
            conversation::reconcile(&mut self.topics, &text);
        }
        if same < self.lines.len() && self.id.is_some() {
            let positions = turn_positions(self.lines.iter().map(String::as_str), &lines);
            if let Some(mapping) = &positions {
                for item in &mut self.ui.addressed {
                    item.remap(mapping, &lines);
                }
            } else {
                self.ui.addressed.clear();
            }
            if positions.is_some() && self.lines.len() == lines.len() {
                if self.last_analysis == self.transcript {
                    self.last_analysis = text.clone();
                }
                if self.ui.hinted == self.transcript {
                    self.ui.hinted = text.clone();
                }
                if self.ui.last_summary == self.transcript {
                    self.ui.last_summary = text.clone();
                }
            } else if positions.is_none() {
                for h in &mut self.hints {
                    if !h.pinned {
                        h.hidden = true;
                    }
                }
                self.ui.held_hints.clear();
                self.ui.undone = None;
            }
        }
        self.list.splice(same..self.lines.len(), lines.len() - same);
        if same == 0 {
            self.selection = TextSelectionHandle::new("", cx)
        }
        self.lines = std::rc::Rc::new(lines);
        self.transcript = text;
    }
    fn clear(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.ui.quality_filter.clear();
        self.ui.inspect_pending = false;
        self.ui.comparison = Default::default();
        self.ui.tab = Tab::Brief;
        self.ui.rename = false;
        self.ui.suggested.clear();
        self.ui.files.clear();
        self.ui.selected = None;
        self.ui.priority.clear();
        self.ui.held_hints.clear();
        self.ui.hint_run = None;
        self.ui.analysis_misses = 0;
        self.ui.hint_misses = 0;
        self.ui.retry_hint_at = None;
        self.ui.retry_analysis_at = None;
        self.ui.addressed.clear();
        self.ui.waiting.clear();
        self.ui.expanded = Default::default();
        self.ui.undo_topic = None;
        self.ui.ignored.clear();
        self.ui.learned.clear();
        self.ui.image = None;
        self.ui.queued = None;
        self.ui.queued_question = None;
        self.ui.active_question = None;
        self.ui.failed_questions.clear();
        self.ui.questions_error = None;
        self.ui.hinted.clear();
        self.ui.hint_requested = false;
        self.ui.urgent = false;
        self.ui.last_preview.clear();
        self.ui.last_summary.clear();
        self.ui.failed.clear();
        self.ui.undone = None;
        self.ui.pending_repair = false;
        self.ui.finishing = false;
        self.id = None;
        self.end_after = false;
        self.speaker_target = None;
        self.reply = None;
        self.summary.clear();
        self.questions.clear();
        self.topics = Default::default();
        self.topic_error = None;
        self.editing = None;
        self.review = Value::Null;
        self.hints.clear();
        self.suggestions.clear();
        self.output.clear();
        self.last_analysis.clear();
        self.last_hint = 0;
        self.last_summary = 0;
        self.meter = json!({});
        self.peaks.fill(0.);
        self.captions(String::new(), cx);
        self.list.set_follow_mode(FollowMode::Tail);
        for k in [
            "title",
            "goal",
            "context",
            "pair",
            "manual",
            "question",
            "topic",
            "speaker",
            "edit",
            "hint_filter",
        ] {
            self.set(k, "", w, cx);
        }
        self.page = Page::Setup;
    }
    fn open(&mut self, id: String, w: &mut Window, cx: &mut Context<Self>) {
        self.busy = Some(tr("Opening…", "Otwieranie…"));
        self.task(
            w,
            cx,
            |b| async move {
                let m = store::read(&store::folder(&b.root, &id)?)?;
                let saved = crate::open_meeting(&b, id.clone())?;
                Ok((id, m, saved))
            },
            |v, r, w, cx| {
                v.busy = None;
                if let Ok((id, m, saved)) = r {
                    if v.id.is_none() {
                        v.topics.goal = v.get("goal", cx);
                        v.ui.prepared = Some((
                            v.topics.clone(),
                            std::mem::take(&mut v.ui.files),
                            v.get("topic", cx),
                        ));
                    }
                    v.clear(w, cx);
                    v.id = Some(id);
                    v.meter = json!({"ms":m.duration,"costs":saved.document.costs});
                    v.set("title", m.title, w, cx);
                    v.set("context", m.context, w, cx);
                    v.set("manual", m.manual, w, cx);
                    v.set("goal", saved.topics.goal.clone(), w, cx);
                    v.topic_error = saved.topics_error;
                    v.ui.questions_error = saved.questions_error.clone();
                    v.message = saved
                        .questions_error
                        .or_else(|| v.topic_error.clone())
                        .unwrap_or_default();
                    v.topics = saved.topics;
                    v.questions = saved.questions;
                    v.summary = saved.document.summary;
                    v.captions(saved.document.transcript, cx);
                    v.list.set_follow_mode(FollowMode::Normal);
                    if !v.lines.is_empty() {
                        v.list.scroll_to_reveal_item(0);
                    }
                    v.restore_hints();
                }
            },
        );
    }
    fn start(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        if self.recording || self.busy.is_some() || self.processing.is_some() {
            return Ok(());
        }
        if self.prefs.ids.is_empty() {
            if !self.ui.visible(Page::Audio) {
                self.select_panel(Page::Audio, w, cx);
            }
            return Err(t("Choose an audio source.").into());
        }
        if let Some(reason) = self.needs(cx) {
            if !self.ui.visible(Page::Models) {
                self.select_panel(Page::Models, w, cx);
            }
            return Err(reason);
        }
        self.persist(cx)?;
        let ids = self.prefs.ids.clone();
        let cfg = self.config(cx);
        if cfg.model != "whisper" && !live::speech_model(&cfg.model) {
            return Err(tr("Select a speech model.", "Wybierz model transkrypcji.").into());
        }
        let title = self.get("title", cx);
        let pair = self.get("pair", cx);
        let pair = self.ui.pair.then_some(pair);
        let teams = self.prefs.teams;
        let resume = self.id.clone();
        self.busy = Some(tr("Connecting…", "Łączenie…"));
        self.task(
            w,
            cx,
            |b| async move { crate::start(&b, title, cfg, ids, teams, pair, resume).await },
            |v, r, w, cx| {
                v.busy = None;
                if let Ok(id) = r {
                    let resume = v.id.is_some();
                    v.id = Some(id);
                    v.editing = None;
                    v.speaker_target = None;
                    v.recording = true;
                    v.paused = false;
                    v.ui.dismissed_meter_error = None;
                    v.ui.saved_sidebar = v.sidebar;
                    v.sidebar = false;
                    v.ui.rename = false;
                    v.ui.remove(Page::Costs);
                    v.ui.picker.clear();
                    v.ui.undone = None;
                    v.hints.retain(|h| h.pinned && !h.hidden);
                    v.ui.held_hints.clear();
                    v.ui.addressed.clear();
                    v.ui.priority.clear();
                    v.ui.why = false;
                    v.ui.last_summary.clear();
                    v.ui.failed.clear();
                    v.ui.analysis_misses = 0;
                    v.ui.hint_misses = 0;
                    v.ui.retry_hint_at = None;
                    v.ui.retry_analysis_at = None;
                    v.ui.hint_requested = false;
                    v.ui.urgent = false;
                    v.ui.waiting.clear();
                    v.ui.last_preview.clear();
                    v.ui.elapsed.clear();
                    v.ui.last_tick_save = None;
                    v.ui.memory_due = v.ms();
                    v.ui.hinted.clear();
                    v.ui.preview_ms = v.ms();
                    v.last_signal = [v.ms(); 2];
                    v.last_hint = v.ms();
                    v.last_summary = v.ms();
                    v.review = Value::Null;
                    v.ui.inspect_pending = false;
                    v.list.set_follow_mode(FollowMode::Tail);
                    v.ui.initial_text = v.transcript.clone();
                    v.meter["revision"] = Value::Null;
                    v.log(if resume { "resume" } else { "start" });
                    if let Err(e) = v.save_topics(cx) {
                        v.message = e
                    }
                    v.refresh(w, cx);
                }
            },
        );
        Ok(())
    }
    fn stop(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.recording || self.busy.is_some() {
            return;
        }
        let manual = self.get("manual", cx);
        self.busy = Some(tr("Saving…", "Zapisywanie…"));
        self.ui.stopping = true;
        self.ui.work_started = Some(Instant::now());
        self.ui.work_seconds = 0;
        self.ui.queued = None;
        if let Some(q) = self.ui.queued_question.take() {
            self.ui.failed_questions.push(q);
        }
        self.ui.remove(Page::Notes);
        self.ui.remove(Page::Ask);
        self.ui.image = None;
        self.hover = false;
        self.ui.files.clear();
        self.log("stop");
        self.task(
            w,
            cx,
            |b| async move { crate::stop(&b, manual).await },
            |v, r, w, cx| {
                v.editing = None;
                v.speaker_target = None;
                v.recording = false;
                v.ui.stopping = false;
                v.paused = false;
                v.busy = None;
                v.sidebar = v.ui.saved_sidebar;
                v.ui.tab = Tab::Brief;
                v.ui.pair = false;
                v.meter["preview"] = Value::Null;
                if let Ok(status) = r {
                    v.ui.pending_repair = status["quality"] == true
                        && v.prefs.auto_repair
                        && v.get("speech", cx).starts_with("gpt-");
                    v.message = status["error"].as_str().unwrap_or_default().into();
                    if let Some(data) = status["suggestions"].as_array() {
                        v.suggestions = data.clone();
                        v.learn(w, cx);
                    }
                }
                v.end_after = v.prefs.analysis && v.prefs.final_notes;
                v.ui.finishing = true;
                v.reload(w, cx);
                v.refresh(w, cx);
            },
        );
    }
    pub(super) fn reload(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else { return };
        self.busy = Some(tr("Reading…", "Wczytywanie…"));
        self.task(
            w,
            cx,
            |b| async move { crate::open_meeting(&b, id) },
            |v, r, _, cx| {
                v.busy = None;
                if let Ok(saved) = r {
                    v.questions = saved.questions;
                    v.ui.answer_scroll.scroll_to_bottom();
                    v.ui.questions_error = saved.questions_error;
                    v.ui.failed_questions.retain(|failed| {
                        !v.questions
                            .iter()
                            .any(|q| q.answer.is_some() && q.request_id == failed.request_id)
                    });
                    if let Some(err) = v.ui.questions_error.clone() {
                        v.message = err;
                    }
                    v.summary = saved.document.summary;
                    if !v.recording {
                        v.meter["costs"] = json!(saved.document.costs);
                        v.captions(saved.document.transcript, cx);
                    }
                }
            },
        );
    }
    pub(super) fn log(&self, kind: &'static str) {
        if let Some(id) = self.id.clone() {
            let b = self.backend.clone();
            let event = json!({"kind":kind,"ms":self.ms(),"turns":self.lines.len()});
            self.runtime.spawn(async move {
                let _ = crate::diagnostics::log_event(&b, id, event).await;
            });
        }
    }
    pub(super) fn ms(&self) -> u64 {
        self.meter["ms"].as_u64().unwrap_or(0)
    }
    pub(super) fn tick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick);
        self.last_tick = now;
        self.update_activity(now, cx);
        if let Some(rx) = &self.stream {
            let previous = self.output.len();
            self.output.extend(rx.try_iter());
            if self.output.len() != previous {
                if self.processing == Some("ask") {
                    self.ui.answer_scroll.scroll_to_bottom();
                } else {
                    self.stream_hints(cx);
                }
                cx.notify();
            }
        }
        if let Some(rx) = &self.progress
            && let Some((i, n)) = rx.try_iter().last()
        {
            self.ui.progress_count = Some((i, n));
            cx.notify();
        }
        if self.probe.is_some() && self.page == Page::Tools {
            match crate::teams_test(&self.backend, "poll".into(), self.get("phrase", cx)) {
                Ok(data) => self.probe = Some(data),
                Err(e) => {
                    self.probe = None;
                    self.message = e
                }
            }
            cx.notify();
        }
        if self.recording && !self.sampling && self.busy.is_none() {
            self.sampling = true;
            let revision = self.meter["revision"].as_u64().unwrap_or(u64::MAX);
            let voices = self.meter["voiceRevision"].as_u64().unwrap_or(u64::MAX);
            self.task(
                w,
                cx,
                |b| async move { Ok(crate::meter(&b, revision, voices)) },
                |v, r, w, cx| {
                    v.sampling = false;
                    if !v.recording || v.busy.is_some() {
                        return;
                    }
                    if let Ok(Some(mut data)) = r {
                        if let Some(text) = data["text"].take().as_str() {
                            v.captions(text.into(), cx)
                        }
                        if let Some(items) = data["suggestions"].take().as_array() {
                            v.suggestions = items.clone();
                            v.learn(w, cx);
                        }
                        if data["error"].as_str() != v.ui.dismissed_meter_error.as_deref() {
                            v.ui.dismissed_meter_error = None;
                        }
                        v.meter = data;
                        let mut peak = 0f32;
                        for i in 0..2 {
                            let level = v.level(i);
                            if level > 0.001 {
                                v.last_signal[i] = v.ms();
                            }
                            peak = peak.max(level);
                        }
                        v.peaks.rotate_left(1);
                        v.peaks[91] = peak.sqrt();
                    }
                },
            );
        }
        if !cfg!(test)
            && !self.recording
            && self.busy.is_none()
            && self
                .ui
                .update_checked
                .is_some_and(|t| t.elapsed() >= Duration::from_secs(21600))
        {
            self.click("check", w, cx);
        }
        if self.ui.goal
            && self.get("goal", cx) != self.topics.goal
            && self
                .ui
                .last_tick_save
                .is_none_or(|t| t.elapsed() > Duration::from_millis(650))
        {
            self.ui.last_tick_save = Some(now);
            if let Err(e) = self.save_topics(cx) {
                self.message = e
            }
        }
        if !cfg!(test)
            && !self.recording
            && self.busy.is_none()
            && !self.accounts.is_null()
            && self
                .ui
                .catalog_checked
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(3600))
        {
            self.sync_models(w, cx);
        }
        self.automate(dt, w, cx);
        self.inspect_if_ready(w, cx);
    }
    pub(super) fn level(&self, i: usize) -> f32 {
        (self.meter["levels"][i].as_f64().unwrap_or_default() as f32).clamp(0., 1.)
    }
    fn toggle_device(&mut self, n: usize) {
        let mut ids = self.ui.devices.clone();
        let Some((key, _, _)) = self.devices.get(n) else {
            return;
        };
        if ids.contains(key) {
            ids.retain(|v| v != key)
        } else {
            ids.push(key.clone())
        }
        self.ui.devices = ids;
    }
    fn devices_changed(
        &mut self,
        ids: Vec<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if !self.recording {
            self.prefs.ids = ids;
            self.ui.remove(Page::Audio);
            return self.persist(cx);
        }
        let id = self.id.clone().unwrap();
        self.busy = Some(tr("Switching…", "Przełączanie…"));
        self.task(
            w,
            cx,
            |b| async move {
                crate::switch_audio(&b, id, ids.clone()).await?;
                Ok(ids)
            },
            |v, r, _, cx| {
                v.busy = None;
                if let Ok(ids) = r {
                    v.ui.remove(Page::Audio);
                    v.prefs.ids = ids;
                    v.last_signal = [v.ms(); 2];
                    if let Err(e) = v.persist(cx) {
                        v.message = e;
                    }
                }
            },
        );
        Ok(())
    }
    pub(super) fn learn(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let mut changed = false;
        for i in 0..self.suggestions.len() {
            let value = &self.suggestions[i];
            let auto = if value["kind"] == "language" {
                self.prefs.lang_mode == "auto"
            } else {
                self.prefs.term_mode == "auto"
            };
            let term = value["value"].as_str().unwrap_or_default();
            if term.is_empty() || self.ui.ignored.iter().any(|v| v == term) {
                continue;
            }
            let langs = entries(&self.get("languages", cx));
            let unexpected = value["kind"] == "language"
                && langs.iter().any(|s| s == "pl")
                && langs.iter().any(|s| s == "en")
                && matches!(
                    term,
                    "ru" | "uk" | "be" | "sr" | "bg" | "mk" | "kk" | "mn" | "ky" | "tg"
                );
            if auto && !unexpected && value["confident"] == true {
                changed |= self.adopt(i, w, cx);
            }
        }
        if changed && let Err(e) = self.apply(cx) {
            self.message = e
        }
    }
    fn adopt(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(item) = self.suggestions.get(i) else {
            return false;
        };
        let key = if item["kind"] == "language" {
            "languages"
        } else {
            "words"
        };
        let mut list = entries(&self.get(key, cx));
        let Some(term) = item["value"].as_str() else {
            return false;
        };
        if list.iter().any(|s| s.eq_ignore_ascii_case(term)) {
            return false;
        }
        self.ui.learned.insert(0, (key, term.into()));
        self.ui.learned.truncate(4);
        list.push(term.into());
        self.set(key, list.join(", "), w, cx);
        true
    }
    pub(super) fn apply(&mut self, cx: &App) -> Result<()> {
        self.persist(cx)?;
        if self.recording {
            let config = self.config(cx);
            crate::vocabulary(
                &self.backend,
                self.id.clone().unwrap(),
                config.languages,
                config.keywords,
                config.polish_context,
            )?;
        }
        Ok(())
    }
    pub(super) fn save_topics(&mut self, cx: &App) -> Result<()> {
        self.commit_topics(self.topics.clone(), cx)
    }
    pub(super) fn commit_topics(
        &mut self,
        mut topics: store::MeetingTopics,
        cx: &App,
    ) -> Result<()> {
        if let Some(error) = &self.topic_error {
            return Err(error.clone());
        }
        topics.goal = self.get("goal", cx);
        let goal_changed = topics.goal != self.topics.goal;
        if goal_changed {
            if !topics.memory.is_object() {
                topics.memory = json!({});
            }
            topics.memory["purpose"] = json!("");
            topics.memory["phase"] = json!("discussion");
            topics.memory["reviews"] = json!([]);
        }
        for (i, t) in topics.topics.iter_mut().enumerate() {
            if t.fields
                .get("id")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
            {
                t.fields.insert(
                    "id".into(),
                    json!(format!(
                        "manual-{}-{i}",
                        chrono::Utc::now().timestamp_micros()
                    )),
                );
            }
        }
        if let Some(id) = self.id.clone() {
            crate::save_topics(&self.backend, id, topics.clone())?;
        }
        self.topics = topics;
        if goal_changed {
            for h in &mut self.hints {
                if !h.pinned {
                    h.hidden = true;
                }
            }
            self.ui.hinted.clear();
            self.ui.held_hints.clear();
            self.ui.undone = None;
            self.ui.priority.clear();
        }
        self.sync_hints();
        Ok(())
    }
    pub(super) fn inspect_if_ready(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.ui.inspect_pending && !self.working() {
            self.ui.inspect_pending = false;
            if self.ui.tab == Tab::Quality && !self.recording && self.review.is_null() {
                self.review(Edit::Inspect, w, cx);
            }
        }
    }

    pub(super) fn review(&mut self, action: Edit, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else { return };
        let text = self.transcript.clone();
        let (tx, rx) = mpsc::channel();
        self.progress = Some(rx);
        self.ui.progress_count = None;
        self.busy = Some(match &action {
            Edit::Repair { .. } => tr("Repairing the transcript…", "Poprawiam transkrypcję…"),
            Edit::Inspect => tr("Checking the transcript…", "Sprawdzam transkrypcję…"),
            _ => tr(
                "Saving transcript changes…",
                "Zapisuję zmiany w transkrypcji…",
            ),
        });
        self.task(
            w,
            cx,
            |b| async move {
                let data =
                    crate::quality_check(&b, id.clone(), text, action, crate::ReplyStream::new(tx))
                        .await?;
                let saved = crate::open_meeting(&b, id)?;
                Ok((data, saved.document.transcript, saved.document.costs))
            },
            |v, r, _, cx| {
                v.busy = None;
                v.progress = None;
                v.ui.progress_count = None;
                if let Ok((data, text, costs)) = r {
                    v.meter["costs"] = json!(costs);
                    if let Some(warning) = data["warning"].as_str().filter(|s| !s.is_empty()) {
                        if !v.message.is_empty() {
                            v.message.push(' ');
                        }
                        v.message.push_str(warning);
                    }
                    if v.ui.quality_filter.is_empty() {
                        v.ui.quality_filter = if data["issues"] != 0 {
                            "issues"
                        } else if data["unknown"] != 0 {
                            "unknown"
                        } else {
                            "all"
                        }
                        .into();
                    }
                    v.ui.comparison.align(&data);
                    v.review = data;
                    v.editing = None;
                    v.speaker_target = None;
                    let changed = text != v.transcript;
                    v.captions(text, cx);
                    if changed
                        && !v.topics.topics.is_empty()
                        && let Err(e) = v.save_topics(cx)
                    {
                        v.message = e;
                    }
                }
            },
        );
    }
    pub(super) fn navigate(&mut self, page: Page, w: &mut Window, cx: &mut Context<Self>) {
        if self.probe.take().is_some() {
            let _ = crate::teams_test(&self.backend, "stop".into(), String::new());
        }
        self.page = page;
        self.ui.menu.clear();
        match page {
            Page::Audio => {
                self.ui.devices = self.prefs.ids.clone();
                self.refresh(w, cx);
            }
            Page::Keys => {
                self.ui.key_profile = if self.prefs.account.is_empty() {
                    "personal".into()
                } else {
                    self.prefs.account.clone()
                };
                self.clear_keys(w, cx);
            }
            Page::Models => self.ui.picker.clear(),
            Page::Notes => self.areas["manual"].update(cx, |e, cx| e.focus(w, cx)),
            Page::Ask => {
                self.ui.answer_scroll.scroll_to_bottom();
                self.areas["question"].update(cx, |e, cx| e.focus(w, cx));
            }
            Page::History => {
                self.set("hint_filter", "", w, cx);
                self.fields["hint_filter"].update(cx, |field, cx| field.focus(w, cx));
            }
            _ => {}
        }
        if page == Page::Costs {
            self.task(
                w,
                cx,
                |b| async move { crate::spending(&b) },
                |v, r, _, _| {
                    if let Ok(rows) = r {
                        v.spending = rows
                    }
                },
            );
        }
    }
}

impl Desktop {
    pub(super) fn click(&mut self, action: &str, w: &mut Window, cx: &mut Context<Self>) {
        let (key, arg) = action.split_once('/').unwrap_or((action, ""));
        if key == "dismiss" && self.ui.blocked_close {
            self.ui.blocked_close = false;
            cx.notify();
            return;
        }
        if key == "dismiss" && self.message.is_empty() && self.recording {
            self.ui.dismissed_meter_error = self.meter["error"].as_str().map(str::to_owned);
        }
        self.message.clear();
        self.ui.notice = None;
        self.ui.blocked_close = false;
        if let Err(e) = self.command(key, arg, w, cx) {
            self.message = e
        }
        cx.notify();
    }
    fn command(
        &mut self,
        key: &str,
        arg: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let idle = !self.recording
            && !self.ui.finishing
            && self.busy.is_none()
            && self.processing.is_none();
        let index = arg.parse::<usize>().unwrap_or_default();
        let id = self.id.clone().unwrap_or_default();
        if self.menu_action(key, arg, w, cx)? || self.settings_action(key, arg, w, cx)? {
            return Ok(());
        }
        match key {
            "sidebar" => {
                if self.ui.sidebar(f32::from(w.viewport_size().width)) == 0. {
                    self.ui.hidden = true;
                    self.sidebar = true;
                    self.clear_keys(w, cx);
                } else {
                    self.sidebar = !self.sidebar;
                }
            }
            "follow" => {
                self.list.set_follow_mode(FollowMode::Tail);
                self.list.scroll_to_end();
            }
            "dismiss" => {}
            "refresh" => self.refresh(w, cx),
            "folder" => crate::show_files(&self.backend, self.id.clone())?,
            "new" if idle => {
                self.navigate(Page::Setup, w, cx);
                self.clear(w, cx);
                if let Some((topics, files, draft)) = self.ui.prepared.take() {
                    self.set("goal", topics.goal.clone(), w, cx);
                    self.topics = topics;
                    self.ui.files = files;
                    self.set("topic", draft, w, cx);
                }
                self.refresh(w, cx);
            }
            "open" if idle => {
                self.navigate(Page::Setup, w, cx);
                self.open(arg.into(), w, cx);
            }
            "rename" if idle => {
                let title = self.get("title_edit", cx);
                crate::rename_meeting(&self.backend, id, title.clone())?;
                self.set("title", title, w, cx);
                self.ui.rename = false;
                self.refresh(w, cx);
            }
            "start" if idle => {
                self.navigate(Page::Setup, w, cx);
                self.start(w, cx)?;
            }
            "pause" if self.recording && self.busy.is_none() => {
                self.paused = !self.paused;
                crate::pause(&self.backend, self.paused);
                self.log(if self.paused { "pause" } else { "continue" });
            }
            "stop" => self.stop(w, cx),
            "apply-audio" if self.busy.is_none() => {
                self.ui
                    .devices
                    .retain(|id| self.devices.iter().any(|d| &d.0 == id));
                if self.ui.devices.is_empty() {
                    return Err(t("Choose at least one device.").into());
                }
                self.devices_changed(self.ui.devices.clone(), w, cx)?;
            }
            "device" if self.busy.is_none() => self.toggle_device(index),
            "speech" if idle => {
                self.ui.menu.clear();
                self.set("speech", arg, w, cx);
                self.update_rates(cx);
                self.sync_models(w, cx);
                self.persist(cx)?;
            }
            "add" => {
                self.adopt(index, w, cx);
                self.apply(cx)?;
            }
            "toggle" => {
                let flag = match arg {
                    "theme" => &mut self.prefs.light,
                    "ui" => &mut self.prefs.polish,
                    "teams" => &mut self.prefs.teams,
                    "voices" => &mut self.prefs.voices,
                    "adaptive" => &mut self.prefs.adaptive,
                    "polish" => &mut self.prefs.polish_context,
                    "analysis" if idle => &mut self.prefs.analysis,
                    "metrics" => &mut self.prefs.metrics,
                    "use-qa" => &mut self.prefs.use_qa,
                    "auto-repair" if idle => &mut self.prefs.auto_repair,
                    "listen" => &mut self.prefs.listen,
                    "final" => &mut self.prefs.final_notes,
                    _ => return Ok(()),
                };
                *flag = !*flag;
                if arg == "theme" {
                    Theme::change(
                        if self.prefs.light {
                            ThemeMode::Light
                        } else {
                            ThemeMode::Dark
                        },
                        Some(w),
                        cx,
                    );
                }
                if arg == "analysis" {
                    self.sync_models(w, cx);
                }
                if arg == "ui" {
                    let defaults = SETTINGS
                        .iter()
                        .map(|(k, _)| *k)
                        .filter(|k| k.ends_with("_prompt") && self.get(k, cx) == prompt(k))
                        .collect::<Vec<_>>();
                    crate::i18n::set_ui_language(if self.prefs.polish { "pl" } else { "en" });
                    for key in defaults {
                        self.set(key, prompt(key), w, cx);
                    }
                }
                self.apply(cx)?;
            }
            "teams" if idle => {
                let start = self.probe.is_none();
                let result = crate::teams_test(
                    &self.backend,
                    if start { "start" } else { "stop" }.into(),
                    self.get("phrase", cx),
                )?;
                self.probe = start.then_some(result);
            }
            "topic" => {
                let mut topics = self.topics.clone();
                let title = self.get("topic", cx).trim().to_owned();
                let normalized = hint_key(&title);
                if normalized.is_empty() {
                    return Ok(());
                }
                if let Some(at) = topics
                    .topics
                    .iter()
                    .position(|topic| hint_key(&topic.title) == normalized)
                {
                    if !matches!(topics.topics[at].status, store::TopicStatus::Open) {
                        self.command("reopen", &at.to_string(), w, cx)?;
                    }
                } else {
                    if let Some(removed) = topics.memory["removed"].as_array_mut() {
                        removed.retain(|key| key.as_str() != Some(&normalized));
                    }
                    topics.topics.push(store::Topic {
                        title,
                        status: store::TopicStatus::Open,
                        detail: String::new(),
                        quote: String::new(),
                        fields: Default::default(),
                    });
                    self.commit_topics(topics, cx)?;
                    self.ui.undo_topic = None;
                }
                self.ui.add_topic = false;
                self.set("topic", "", w, cx);
            }
            "cover" | "later" | "reopen" => {
                use store::TopicStatus::*;
                let mut topics = self.topics.clone();
                if let Some(item) = topics.topics.get_mut(index) {
                    item.status = match key {
                        "cover" => Covered,
                        "later" => Deferred,
                        _ => Open,
                    };
                    item.fields.insert("manual".into(), json!(true));
                    let previous = self.topics.topics[index].clone();
                    self.commit_topics(topics, cx)?;
                    self.ui.undo_topic = Some((index, previous, false));
                }
            }
            "edit" => {
                let Some(line) = self.lines.get(index) else {
                    return Ok(());
                };
                let (_, speaker, text) = split_line(line);
                self.set("speaker", speaker, w, cx);
                self.set("edit", text, w, cx);
                self.editing = Some(index);
                self.speaker_target = Some((index, line.clone()));
                self.ui.modal = Some(Page::Speaker);
            }
            "speaker" | "channel" if self.busy.is_none() => {
                let name = self.get("speaker", cx);
                if key == "channel" && !self.recording {
                    self.review(Edit::Channel { name }, w, cx);
                } else {
                    let (n, expected) = if key == "channel" {
                        (0, String::new())
                    } else {
                        self.speaker_target
                            .clone()
                            .ok_or(tr("Select a turn", "Wybierz wypowiedź"))?
                    };
                    let result = crate::correct_speaker(
                        &self.backend,
                        id,
                        n,
                        expected,
                        name,
                        self.recording,
                        Some(key == "channel"),
                    )?;
                    if let Some(updated) = result {
                        self.captions(updated, cx);
                        if !self.topics.topics.is_empty() {
                            self.save_topics(cx)?;
                        }
                        if !self.recording {
                            self.review = Value::Null;
                            if self.ui.tab == Tab::Quality {
                                self.review(Edit::Inspect, w, cx);
                            }
                        }
                    }
                    if self.ui.modal == Some(Page::Speaker) {
                        self.close_modal(w, cx);
                    }
                    self.editing = None;
                }
            }
            "row" if idle => {
                let data = &self.review["rows"][index];
                self.speaker_target = data["line_index"]
                    .as_u64()
                    .filter(|_| data["source"] == 1)
                    .and_then(|n| self.lines.get(n as usize).map(|s| (n as usize, s.clone())));
                self.set("edit", data["text"].as_str().unwrap_or_default(), w, cx);
                self.set(
                    "speaker",
                    data["speaker"].as_str().unwrap_or_default(),
                    w,
                    cx,
                );
                self.editing = Some(index);
            }
            "text" | "repair" | "repair-all" | "undo" if idle => {
                let turn = self
                    .editing
                    .and_then(|n| self.review["rows"][n]["id"].as_u64())
                    .map(|n| n as usize);
                let edit = match key {
                    "text" => Edit::Edit {
                        id: turn.ok_or(tr("Select a turn", "Wybierz wypowiedź"))?,
                        text: self.get("edit", cx),
                    },
                    "undo" => Edit::Undo,
                    _ => Edit::Repair {
                        settings: self.config(cx),
                        latest: false,
                        id: if key == "repair-all" {
                            None
                        } else {
                            Some(turn.ok_or(tr("Select a turn", "Wybierz wypowiedź"))?)
                        },
                    },
                };
                self.review(edit, w, cx);
            }
            "reply" => {
                self.reply = arg.parse().ok();
            }
            "include-q" | "include-a" => {
                let Some(q) = self.questions.get_mut(index) else {
                    return Ok(());
                };
                let (part, flag) = if key == "include-q" {
                    (store::NotePart::Question, &mut q.question_in_note)
                } else {
                    (store::NotePart::Answer, &mut q.in_note)
                };
                crate::set_note_selection(&self.backend, id, index, part, !*flag)?;
                *flag = !*flag;
            }
            "ask" | "hint" | "summary" | "final" | "memory" => {
                if key == "hint" {
                    self.ui.hint_requested = true;
                    self.ui.analysis_misses = 0;
                    self.ui.hint_misses = 0;
                    self.ui.retry_hint_at = None;
                    self.ui.retry_analysis_at = None;
                }
                self.ui
                    .failed
                    .retain(|v| *v != key && !(key == "hint" && *v == "memory"));
                self.request(
                    match key {
                        "ask" => "ask",
                        "hint" => "hint",
                        "summary" => "summary",
                        "memory" => "memory",
                        _ => "final",
                    },
                    w,
                    cx,
                )?;
            }
            "pin" | "hide" => {
                if key == "hide" {
                    self.ui.undone = Some(index);
                }
                let ms = self.ms();
                let mut preview = false;
                for run in self
                    .ui
                    .hint_run
                    .iter_mut()
                    .chain(self.ui.held_hints.iter_mut().map(|(_, r)| r))
                {
                    if run.preview.contains(&index) {
                        preview = true;
                        run.preview.retain(|i| *i != index);
                    }
                }
                if let Some(h) = self.hints.get_mut(index) {
                    if key == "pin" {
                        h.pinned = !h.pinned;
                        if !h.pinned {
                            h.remaining = h.lifetime;
                        }
                        h.hidden = false;
                    } else {
                        h.hidden = !h.hidden;
                    }
                    if key == "pin" && h.pinned && h.topic.is_empty() {
                        let title = h.text.clone();
                        let new_id = format!("pin-{}", chrono::Utc::now().timestamp_micros());
                        let item = if let Some(item) = self.topics.topics.iter_mut().find(|t| {
                            conversation::open(t) && hint_key(&t.title) == hint_key(&title)
                        }) {
                            item
                        } else {
                            self.topics.topics.push(store::Topic {
                                title,
                                status: store::TopicStatus::Open,
                                detail: h.why.clone(),
                                quote: String::new(),
                                fields: Default::default(),
                            });
                            self.topics.topics.last_mut().unwrap()
                        };
                        h.topic = item
                            .fields
                            .entry("id")
                            .or_insert(json!(new_id))
                            .as_str()
                            .unwrap_or_default()
                            .into();
                    }
                    if key == "hide" {
                        if !self.topics.memory.is_object() {
                            self.topics.memory = json!({});
                        }
                        let mut dismissed = self.topics.memory["dismissed"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default();
                        let text = hint_key(&h.text);
                        dismissed.retain(|d| *d != text);
                        if h.hidden {
                            dismissed.push(json!(text));
                        }
                        self.topics.memory["dismissed"] = json!(dismissed);
                    }
                    if preview {
                        hints::remember(&mut self.topics, h, ms);
                    }
                    if !h.hidden && h.remaining.is_zero() {
                        h.remaining = h.lifetime;
                    }
                }
                self.persist_pins(cx)?;
            }
            "check" if !self.recording && self.busy.is_none() => {
                self.ui.update_checked = Some(Instant::now());
                self.task(
                    w,
                    cx,
                    |_| async { Ok(crate::updates::check_update().await) },
                    |v, r, _, _| {
                        if let Ok(info) = r {
                            v.update = info
                        }
                    },
                );
            }
            "releases" => crate::updates::open_releases()?,
            "install" if idle => {
                let version = self.update["available"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                self.persist(cx)?;
                self.save_topics(cx)?;
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                self.busy = Some(tr("Updating…", "Aktualizacja…"));
                self.task(
                    w,
                    cx,
                    |b| async move { crate::updates::install_update(&b, version).await },
                    move |v, r, _, cx| {
                        v.busy = None;
                        if r.is_ok() {
                            v.update = Value::Null;
                            if std::process::Command::new(exe)
                                .arg(format!("--updated-from={}", std::process::id()))
                                .spawn()
                                .is_ok()
                            {
                                cx.quit();
                                return;
                            }
                            v.message = tr(
                                "Update installed. Restart Minuta.",
                                "Aktualizacja gotowa. Uruchom Minutę ponownie.",
                            )
                            .into();
                        }
                    },
                );
            }
            "prices" if idle => {
                self.task(
                    w,
                    cx,
                    |b| async move { crate::catalog::refresh_prices(&b, true).await },
                    |v, r, _, cx| {
                        if matches!(r, Ok(Some(true))) {
                            v.ui.notice = Some(tr("Prices updated", "Cennik odświeżony"));
                            v.update_rates(cx);
                        } else {
                            v.message =
                                tr("Price update unavailable", "Nie udało się odświeżyć cen")
                                    .into();
                        }
                    },
                );
            }
            _ => {}
        }
        Ok(())
    }
}
