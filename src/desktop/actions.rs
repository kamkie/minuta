use super::*;
use crate::quality::Action as Edit;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Flag {
    Ui,
    Teams,
    VoiceCommands,
    Voices,
    EchoSuppression,
    Adaptive,
    MicBoost,
    Polish,
    Analysis,
    Metrics,
    UseQa,
    AutoRepair,
    AstraDelta,
    AgentFast,
    AgentPersist,
    Listen,
    Final,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum UiAction {
    Sidebar,
    Follow,
    Dismiss,
    Folder,
    CopyMeetingPath,
    New,
    Open(String),
    Rename,
    Start,
    Pause,
    Stop,
    MoveDevice(usize, String, String),
    AudioEnabled(usize),
    WindowsAudio(usize),
    ForgetDevice(usize, String),
    NoiseReduction(live::NoiseReduction),
    Speech(String),
    MeetingMode(String),
    SaveMode,
    ReviewLogin,
    RunReview,
    ApplyReview,
    DismissReview,
    AstraAfterStop(String),
    AstraNotes(String),
    AgentFolder,
    AgentFolderClear,
    AgentSearch(String),
    AgentAudio(String),
    SkipTurn,
    StopAnswer,
    OpenThread,
    CopyThread,
    Add(usize),
    Toggle(Flag),
    Teams,
    Topic,
    Cover(usize),
    Later(usize),
    Reopen(usize),
    Edit(usize),
    TurnActions(bool),
    CloseTurn,
    Speaker,
    NameVoice(u64),
    MicLabel(&'static str),
    UseTurn(talk::UseTurn),
    Merge(String, String),
    ApplyMerge,
    DeclineMerge,
    RetryAudio,
    RetryAstra,
    ApplyAudio,
    EditVoice(usize),
    VoiceCommand(usize),
    ToggleTask(String),
    ShowTasks,
    ExportOverview,
    SavePersonal,
    RevertPersonal,
    Channel,
    Row(usize),
    Text,
    Repair,
    RepairAll,
    ImproveSpeakers,
    Undo,
    Reply(Option<usize>),
    IncludeQ(usize),
    IncludeA(usize),
    Ask,
    Steer,
    ClearDirection,
    Hint,
    Summary,
    Final,
    Address(usize),
    Promote(usize),
    Compare(usize),
    TopicHistory(usize),
    TopicIssues(usize),
    TopicQuote(String, u64),
    AskPrivately(usize, usize),
    ToggleSubject(usize),
    FilterTopics(usize),
    ToggleQa(String),
    EarlierQa(String),
    FollowUp(usize),
    TraceQa(usize),
    ShowHint(usize),
    Pin(usize),
    Hide(usize),
    Check,
    Releases,
    Install,
    Prices,
    Settings,
    Panel(Page),
    Modal(Page),
    Close,
    Zoom,
    HideTranscript,
    HideHints,
    HideNotes,
    FoldMetrics,
    ToggleNotes(NotesSection),
    TrackNote,
    TrackHighlight(usize),
    ShowWhy,
    UndoHint,
    Tab(Tab),
    EditTitle,
    CancelTitle,
    SuggestTitle,
    All,
    Theme(bool),
    Locale(bool),
    QaPrompt,
    Prompt(&'static str),
    Reset(String),
    Pair,
    AddToggle,
    CancelTopic,
    RestoreTopic,
    SuggestGoal,
    UseGoal,
    EditGoal,
    DismissGoal,
    Goal,
    Refs,
    DeleteRef(usize),
    UndoTopic,
    DeleteTopic(usize),
    ToggleCovered(usize),
    Bring(usize),
    Evidence(usize),
    TurnEvidence(u64),
    TimedEvidence(u64, store::TurnSpan),
    Period(String),
    RetryQuality,
    ReviewFilter(&'static str),
    ClearImage,
    CancelEdit,
    Transcribe(usize),
    Retry(usize),
    RetryFailed(usize),
    Forget(usize),
    Ignore(usize),
    TermPage(usize),
    Profile(String),
    KeyAccount(String),
    ChatLogin(bool),
    CancelLogin,
    ChatLogout,
    ChatPlan(bool),
    ChatUsage,
    SaveKey(&'static str),
    RemoveKey(&'static str),
    Picker(&'static str),
    Provider(&'static str),
    Kind(&'static str),
    Models,
    CustomModel,
    Choose(String),
    ChooseFirst,
    Delay(String),
    Cadence(String),
    CompactAt(String),
    HintTime(String),
    Effort(&'static str, String),
    NoteTime(String),
    LangMode(String),
    TermMode(String),
    TermAdd,
    LanguageAdd(&'static str),
    LangRemove(usize),
    TermRemove(usize),
    FilesRef,
    FolderRef,
    Image,
    ImportTeams,
    ApplyTeams,
    EditGap(usize),
    Gap(usize),
    Unknown,
    Bill,
    ClosePanel(Page),
}

impl UiAction {
    /// Changes the board or the notes that Stop is saving.
    pub(super) fn edits_notes(&self) -> bool {
        matches!(
            self,
            A::Topic
                | A::Cover(_)
                | A::Later(_)
                | A::Reopen(_)
                | A::Merge(..)
                | A::ApplyMerge
                | A::DeclineMerge
                | A::ToggleTask(_)
                | A::SavePersonal
                | A::RevertPersonal
                | A::Summary
                | A::Promote(_)
                | A::Compare(_)
                | A::AskPrivately(..)
                | A::FollowUp(_)
                | A::ShowHint(_)
                | A::TrackNote
                | A::TrackHighlight(_)
                | A::AddToggle
                | A::CancelTopic
                | A::RestoreTopic
                | A::SuggestGoal
                | A::UseGoal
                | A::EditGoal
                | A::DismissGoal
                | A::Goal
                | A::FilesRef
                | A::FolderRef
                | A::DeleteRef(_)
                | A::UndoTopic
                | A::DeleteTopic(_)
                | A::Bring(_)
                | A::IncludeQ(_)
                | A::IncludeA(_)
        )
    }
}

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
        && let Some((speaker, text)) = store::TranscriptTurn::split_body(body)
    {
        (stamp, speaker, text)
    } else {
        ("", "", s)
    }
}

fn speaker_input(name: &str) -> &str {
    crate::i18n::current().speaker(name.trim_end_matches(" (?)"))
}

// A revision may keep a suggestion relevant without having been analyzed yet.
fn extension(old: &str, new: &str) -> bool {
    if old.is_empty() {
        return false;
    }
    new.starts_with(old) || crate::whisper::extends(old, new) || hint_key(old) == hint_key(new)
}

fn speech(line: &str) -> (&str, bool, &str) {
    let (time, speaker, words) = split_line(line);
    (time, crate::live::local(speaker), words)
}

pub(super) fn same_speech(old: &str, current: &[String]) -> bool {
    old.lines()
        .map(speech)
        .eq(current.iter().map(|line| speech(line)))
}

pub(super) fn question_mark(words: &str) -> bool {
    words.contains(['?', '？', '؟', '՞', '፧'])
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum VoiceAction {
    Ask,
    Hint,
    Note,
    AddTopic,
    AddAction,
    DismissHints,
    MergeTopics,
    CoverTopic,
    DeferTopic,
    ReopenTopic,
    Ignore,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Intent {
    pub action: VoiceAction,
    pub text: String,
    #[serde(default)]
    pub topic_ids: Vec<String>,
}
impl Intent {
    pub(super) fn parse(reply: &str) -> Result<Self> {
        let mut intent: Self = serde_json::from_str(reply).map_err(|e| e.to_string())?;
        intent.text = intent.text.trim().to_owned();
        if intent.text.is_empty()
            && matches!(
                intent.action,
                VoiceAction::Ask
                    | VoiceAction::AddTopic
                    | VoiceAction::AddAction
                    | VoiceAction::Note
            )
        {
            intent.action = VoiceAction::Ignore;
        }
        Ok(intent)
    }
}

/// A recording the interface has checked. Devices are chosen off its thread.
pub(super) struct StartRequest {
    title: String,
    settings: live::Settings,
    priorities: devices::Priorities,
    teams: crate::teams::Options,
    pair: Option<String>,
    resume: Option<String>,
    pub clicked: Instant,
    pub prepared: Instant,
}

impl UiAction {
    /// Stage a user status change. Publish the Undo target only after saving.
    pub(super) fn set_topic_status(
        &self,
        topics: &mut store::MeetingTopics,
    ) -> Option<store::Topic> {
        use store::TopicStatus::*;
        let (index, status) = match *self {
            A::Cover(i) => (i, Covered),
            A::Later(i) => (i, Deferred),
            A::Reopen(i) => (i, Open),
            _ => return None,
        };
        let item = topics.topics.get_mut(index)?;
        let previous = item.clone();
        item.status = status;
        item.fields.insert("manual".into(), json!(true));
        Some(previous)
    }
}

impl Desktop {
    fn route_voice(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.session.talk.is_some()
            || !self.prefs.voice_commands
            || self.session.voice_scanned == self.meter["revision"].as_u64()
            || self.session.voice_pending
            || self.paused
            || !self.can_ask()
        {
            return;
        }
        let Some(id) = self.id.clone() else { return };
        let Some(feed) = self
            .backend
            .recording
            .lock()
            .unwrap()
            .as_ref()
            .filter(|s| s.meeting.id == id)
            .map(|s| s.feed.clone())
        else {
            return;
        };
        let Some((turn, text)) = feed.lock().unwrap().next_muted(&self.session.voice_seen) else {
            self.session.voice_scanned = self.meter["revision"].as_u64();
            return;
        };
        self.session.voice_seen.insert(turn);
        if !self.analysis_enabled() {
            return;
        }
        self.session.voice_pending = true;
        let generation = self.generation;
        let model = self.get("memory_model", cx);
        let profile = self.prefs.account.clone();
        let account = profile.clone();
        let dir = self.backend.root.join(&id);
        let path = dir.clone();
        let topics = self.command_topics();
        let extra = crate::notes::Extra {
            context: json!({"topics":topics}),
            ..Default::default()
        };
        self.task(
            w,
            cx,
            move |b| async move {
                let key = crate::notes::Account {
                    root: &b.root,
                    profile: &profile,
                };
                let reply = crate::notes::ask(
                    &key,
                    &model,
                    "voice",
                    "",
                    "",
                    &text,
                    "",
                    &extra,
                    |_| {},
                )
                .await
                .map_err(crate::notes::Failure::message)?;
                crate::update_bill(&b, &path, &id, |report| {
                    report.record("voice", &model, reply.charge, reply.plan);
                    Ok(())
                })?;
                Intent::parse(&reply.text?)
            },
            move |v, result, w, cx| {
                if generation != v.generation {
                    return;
                }
                v.session.voice_pending = false;
                let Ok(intent) = result else { return };
                if matches!(intent.action,VoiceAction::Ignore|VoiceAction::DismissHints){return;}
                if !v.targets_current(&intent,&topics){
                    v.message=tr("The topics have changed. Repeat the command.","Tematy się zmieniły. Powtórz polecenie.").into();
                    return;
                }
                if !v.recording
                    || v.paused
                    || !v.can_ask()
                    || !v.analysis_enabled()
                    || v.prefs.account != account
                    || !feed.lock().unwrap().command_eligible(turn)
                {
                    v.message=tr("Voice command skipped. The meeting, account or turn changed, or the assistant is busy.","Pominięto polecenie głosowe. Zmieniono spotkanie, konto lub wypowiedź albo asystent jest zajęty.").into();
                    return;
                }
                match v.execute_voice(intent, w, cx) {
                    Ok(())=>{ feed.lock().unwrap().mark_command(turn,&dir); }
                    Err(e)=>v.message=e,
                }
            },
        );
    }

    pub(super) fn execute_voice(
        &mut self,
        intent: Intent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        match intent.action {
            VoiceAction::Ask => {
                self.spoken_question(intent.text, self.fresh_voice_question(cx), w, cx)
            }
            VoiceAction::MergeTopics
            | VoiceAction::CoverTopic
            | VoiceAction::DeferTopic
            | VoiceAction::ReopenTopic => self.topic_command(intent, w, cx),
            VoiceAction::AddAction => self.add_task(intent.text, None, cx),
            VoiceAction::DismissHints => self.dismiss_cues(cx),
            VoiceAction::Hint => {
                self.session.priority.clear();
                self.session.voice_hint = (!intent.text.trim().is_empty()).then_some(intent.text);
                let result = self.command(A::Hint, w, cx);
                if result.is_err()
                    || !self.recording
                    || self.session.finishing
                    || self.busy.is_some()
                    || self.streams.contains_key("final")
                {
                    self.session.hint_requested = false;
                    self.session.voice_hint = None;
                }
                result
            }
            VoiceAction::Note => {
                let mut note = self.get("manual", cx);
                if !note.is_empty() && !note.ends_with('\n') {
                    note.push('\n');
                }
                note.push_str(&intent.text);
                self.set("manual", note, w, cx);
                self.save_personal(cx)?;
                self.ui.confirm(tr("Note added", "Dodano notatkę"));
                self.session.recent_status = Some((self.ms(), tr("Note added", "Dodano notatkę")));
                Ok(())
            }
            VoiceAction::AddTopic => self.track_topic(intent.text, w, cx),
            VoiceAction::Ignore => {
                let label = tr("No command recognized.", "Nie rozpoznano polecenia.");
                self.session.recent_status = Some((self.ms(), label));
                Err(label.into())
            }
        }
    }

    pub(super) fn persist(&mut self, cx: &App) -> Result<()> {
        self.prefs.fields = SETTINGS
            .iter()
            .filter_map(|(k, _)| {
                let value = self.saved_field(k, cx);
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
            private_meeting: self.private_meeting(),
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
            mic_boost: self.prefs.mic_boost,
            noise_reduction: self.prefs.noise_reduction,
            polish_context: self.prefs.polish_context,
            voices: self.prefs.voices
                && (self.accounts["voices"] == true || self.cohere_speakers(cx)),
        }
    }
    #[cfg(test)]
    pub(super) fn captions(&mut self, text: String, cx: &mut Context<Self>) {
        let rows = store::TranscriptTurn::legacy(&text);
        self.update_captions(text, rows, cx);
    }
    pub(super) fn update_captions(
        &mut self,
        text: String,
        rows: impl Into<Arc<Vec<store::TranscriptTurn>>>,
        _cx: &mut Context<Self>,
    ) {
        let rows = rows.into();
        if self.transcript == text && self.turns == rows {
            return;
        }
        if self
            .session
            .drafts
            .ready
            .as_ref()
            .is_some_and(|draft| draft.tail(&crate::notes::speech(&text, &rows)).is_none())
        {
            self.session.drafts.ready = None;
        }
        if self.recording || self.session.finishing {
            self.queue_live_repairs(&self.turns.clone(), &rows);
        }
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        let same = lines
            .iter()
            .zip(self.lines.iter())
            .zip(rows.iter().zip(self.turns.iter()))
            .take_while(|((a, b), (r, s))| {
                a == b && r.dialogue == s.dialogue && r.resegment == s.resegment
            })
            .count();
        let ids = self
            .turns
            .iter()
            .map(|r| r.turn_id)
            .eq(rows.iter().map(|r| r.turn_id));
        let changed_mute = ids
            && self
                .lines
                .iter()
                .zip(&lines)
                .any(|(old, new)| live::muted_line(old) != live::muted_line(new));
        let relabeled = !changed_mute && ids && same_speech(&self.transcript, &lines);
        let display_only = !changed_mute
            && ids
            && self
                .turns
                .iter()
                .zip(rows.iter())
                .all(|(a, b)| a.raw_text == b.raw_text && a.manual_edit == b.manual_edit);
        let ms = self.ms();
        let muted_only = lines.len() > self.lines.len()
            && self.lines[same..]
                .iter()
                .filter(|l| !live::muted_line(l))
                .eq(lines[same..].iter().filter(|l| !live::muted_line(l)));
        if self.recording && !relabeled && !display_only && !muted_only && !changed_mute {
            self.session.latest_change_ms = ms;
            self.session.hint_block = None;
            self.session.waiting.entry("memory").or_insert(ms);
            let previous_id = self.turns.iter().map(|r| r.turn_id).max().unwrap_or(0);
            let late_mic = lines
                .iter()
                .zip(rows.iter())
                .any(|(l, r)| r.turn_id > previous_id && !live::muted_line(l) && speech(l).1)
                && rows.last().is_some_and(|last| last.turn_id <= previous_id);
            if let Some((line, row)) = lines
                .iter()
                .zip(rows.iter())
                .rev()
                .find(|(line, _)| !live::muted_line(line))
                && (late_mic
                    || self
                        .lines
                        .iter()
                        .zip(self.turns.iter())
                        .rev()
                        .find(|(l, _)| !live::muted_line(l))
                        .is_none_or(|(_, old)| {
                            old.turn_id != row.turn_id || old.raw_text != row.raw_text
                        }))
            {
                let (_, mic, words) = speech(line);
                self.session.urgent = !mic && !late_mic && question_mark(words);
                if mic || late_mic || self.session.urgent {
                    self.session.listening_due = 0;
                    self.session.remote_batch = false;
                }
                if (late_mic || mic || self.session.urgent)
                    && let Some(run) = &mut self.session.hint_run
                {
                    // A committed answer or a newer question can supersede an in-flight reply.
                    run.skip_reply = true;
                }
                // Coalesce nearby commits, including edits and local speech, in one board request.
                let defer = self.meter["defer_turn"].as_u64() == Some(row.turn_id);
                self.session.deferred_question = defer && self.session.urgent;
                self.session.urgent &= !defer;
                self.session.hint_due =
                    Some(ms + self.prefs.turn_delay() + if defer { 500 } else { 0 });
            }
        }
        if let Some(run) = &mut self.session.hint_run {
            run.echoes.extend(hints::spoken(&text));
        }
        conversation::reconcile_turns(&mut self.topics, &text, &rows);
        self.session.addressed.retain(|a| a.valid(&rows));
        if relabeled || display_only || muted_only {
            for anchor in [
                &mut self.session.initial_text,
                &mut self.last_analysis,
                &mut self.session.hinted,
            ] {
                if *anchor == self.transcript {
                    anchor.clone_from(&text);
                }
            }
        } else if same < self.lines.len() {
            let by_id = rows
                .iter()
                .enumerate()
                .map(|(i, r)| (r.turn_id, i))
                .collect::<BTreeMap<_, _>>();
            let compatible = self.turns.iter().enumerate().all(|(i, old)| {
                by_id.get(&old.turn_id).is_some_and(|&j| {
                    rows[j].raw_text == old.raw_text && rows[j].manual_edit == old.manual_edit
                }) || lines.get(i).is_some_and(|l| {
                    let (stamp, mic, words) = speech(l);
                    let (prior, source, original) = speech(&self.lines[i]);
                    stamp == prior && mic == source && extension(original, words)
                })
            });
            if !compatible || changed_mute {
                self.session.revision += 1;
                self.session.socket.invalidate("transcript_changed");
                self.discard_held_hints();
                self.session.undone = None;
                if !self.reading_hints() {
                    for h in &mut self.hints {
                        if !h.pinned && !h.hidden {
                            opportunities::change(&mut self.topics, h, Stage::Unaddressed);
                            h.hidden = true;
                        }
                    }
                }
            }
        }
        if let Some((id, _)) = &self.session.reinterpret_error {
            let before = self.turns.iter().position(|r| r.turn_id == *id);
            let after = rows.iter().find(|r| r.turn_id == *id);
            if before.is_none_or(|i| after.is_none_or(|r| r.visible() != self.turns[i].visible())) {
                self.session.reinterpret_error = None;
                if let Some(i) = before {
                    self.list.remeasure_items(i..i + 1);
                }
            }
        }
        if let Some(id) = self.session.turn_menu {
            // The other audio channel may insert an earlier turn while a paid
            // retry is in flight. Track the selected utterance across that move.
            let target = rows.iter().position(|row| row.turn_id == id);
            if let Some(i) = target
                && let Some(line) = lines.get(i)
                && let Some((old, previous)) = &self.speaker_target
                && self.turns.get(*old).is_some_and(|row| {
                    row.raw_text == rows[i].raw_text && row.manual_edit == rows[i].manual_edit
                })
                && split_line(previous).2 == split_line(line).2
                && self
                    .session
                    .reinterpret
                    .as_ref()
                    .is_none_or(|retry| retry.row == rows[i])
            {
                self.speaker_target = Some((i, line.clone()));
                self.editing = Some(i);
            } else {
                if self.session.reinterpret.is_some() {
                    self.message = tr(
                        "Audio review closed because the turn changed.",
                        "Zamknięto odsłuch, bo wypowiedź się zmieniła.",
                    )
                    .into();
                }
                self.close_turn_menu();
            }
        }
        let groups = meeting::overlaps(&rows);
        if let Some(changed) = self
            .overlaps
            .iter()
            .zip(&groups)
            .take(same)
            .position(|(a, b)| a != b)
        {
            self.list.remeasure_items(changed..same);
        }
        self.overlaps = std::rc::Rc::new(groups);
        if ids {
            self.list.remeasure_items(same..lines.len());
        } else {
            self.list.splice(same..self.lines.len(), lines.len() - same);
        }
        self.turns = rows;
        self.lines = std::rc::Rc::new(lines);
        self.transcript = text;
    }
    pub(super) fn apply_corrections(
        &mut self,
        changes: Vec<store::TranscriptTurn>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.apply_wording(changes, false, cx)
    }
    // Only the agent tools can replace an earlier correction of their own.
    pub(super) fn apply_wording(
        &mut self,
        changes: Vec<store::TranscriptTurn>,
        revise: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if changes.is_empty() || self.session.stopping {
            return Ok(());
        }
        let mut rows = (*self.turns).clone();
        let mut lines = (*self.lines).clone();
        let mut accepted = Vec::new();
        let mut terms = Vec::new();
        for mut update in changes {
            let Some(i) = rows.iter().position(|r| {
                r.turn_id == update.turn_id
                    && r.raw_text == update.raw_text
                    && r.manual_edit.is_none()
                    && match update.correction.as_ref() {
                        _ if revise && (update.resegment.is_some() || update.attributes(r)) => true,
                        Some(c) if c.source == "reference_spelling" => {
                            r.short_reference() && c.heard == r.display_text
                        }
                        Some(c) if c.source == "reinterpret" => true,
                        _ => {
                            r.resegment.is_none()
                                && (r.correction.is_none() || revise && agent_tools::revisable(r))
                        }
                    }
            }) else {
                continue;
            };
            if !revise {
                update.attribution.clone_from(&rows[i].attribution);
                update.speaker_locked = rows[i].speaker_locked;
            }
            let Some(line) = update.patched_line(&rows[i], &lines[i]) else {
                continue;
            };
            lines[i] = line;
            terms.append(&mut update.correction_terms);
            if let Some(c) = &update.correction
                && c.vocabulary
            {
                terms.push(c.likely.clone());
            }
            if !revise || !update.attributes(&rows[i]) {
                update.dialogue.clone_from(&rows[i].dialogue);
            }
            update.inherit_evidence(&rows[i]);
            update.reconcile_dialogue(&lines[i]);
            rows[i] = update.clone();
            accepted.push(update);
        }
        if accepted.is_empty() {
            return Ok(());
        }
        if let Some(id) = &self.id {
            crate::correct_words(
                &self.backend,
                id,
                &accepted,
                (&self.transcript, &self.turns),
            )?;
        }
        for term in terms {
            if crate::discovery::dictionary_term(&term)
                && !self
                    .session
                    .corrected_terms
                    .iter()
                    .any(|v| v.to_lowercase() == term.to_lowercase())
            {
                self.session.corrected_terms.push(term);
            }
        }
        self.offer_corrections();
        let mut text = lines.join(if self.transcript.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        });
        if self.transcript.ends_with('\n') {
            text.push_str(if self.transcript.ends_with("\r\n") {
                "\r\n"
            } else {
                "\n"
            });
        }
        self.update_captions(text, rows, cx);
        Ok(())
    }
    pub(super) fn offer_corrections(&mut self) {
        for entry in self.topics.memory["discoveries"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if let Some(i) = self
                .suggestions
                .iter_mut()
                .find(|s| s["kind"] == entry["kind"] && s["value"] == entry["value"])
            {
                if entry["confident"] == true {
                    i["confident"] = json!(true);
                }
            } else {
                self.suggestions.push(entry.clone());
            }
        }
        for term in &self.session.corrected_terms {
            if !self.suggestions.iter().any(|s| {
                s["kind"] == "term"
                    && s["value"]
                        .as_str()
                        .is_some_and(|v| v.to_lowercase() == term.to_lowercase())
            }) {
                self.suggestions
                    .insert(0, json!({"kind":"term","value":term,"confident":false}));
            }
        }
    }
    fn clear(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.generation += 1;
        self.streams.clear();
        self.session = MeetingSession::default();
        self.id = None;
        self.end_after = false;
        self.speaker_target = None;
        self.reply = None;
        self.summary.clear();
        self.questions.clear();
        self.ui.add_topic = false;
        self.ui.topic_draft.clear();
        self.ui.preview_goal = None;
        self.ui.goal = false;
        self.ui.references = false;
        self.topics = Default::default();
        self.topic_error = None;
        self.editing = None;
        self.review = Value::Null;
        self.hints.clear();
        self.suggestions.clear();

        self.last_analysis.clear();
        self.meter = json!({});
        self.ui.bill = false;
        self.reset_levels();
        self.update_captions(String::new(), vec![], cx);
        self.list.set_follow_mode(FollowMode::Tail);
        for k in [
            "title",
            "goal",
            "goal_suggestion",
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
                let voice = super::talk::read(&b.root.join(&id));
                Ok((id, m, saved, voice))
            },
            |v, r, w, cx| {
                v.busy = None;
                if let Ok((id, m, saved, voice)) = r {
                    if v.id.is_none() {
                        v.topics.goal = v.get("goal", cx);
                        v.ui.prepared = Some((
                            v.topics.clone(),
                            std::mem::take(&mut v.session.files),
                            v.get("topic", cx),
                            match v.mode() {
                                mode @ (Mode::Private | Mode::Device) => Some(mode),
                                _ => v.session.mode,
                            },
                        ));
                    }
                    v.clear(w, cx);
                    v.session.private_meeting = m.private_meeting;
                    v.session.codex_thread = m.codex_thread();
                    v.id = Some(id);
                    v.meter = json!({"ms":m.duration,"costs":saved.document.costs});
                    v.set("title", m.title, w, cx);
                    v.set("context", m.context, w, cx);
                    v.set("manual", m.manual.clone(), w, cx);
                    v.session.saved_manual = Some(m.manual.clone());
                    v.set("goal", saved.topics.goal.clone(), w, cx);
                    v.topic_error = saved.topics_error;
                    v.session.questions_error = saved.questions_error.clone();
                    v.message = saved
                        .questions_error
                        .or_else(|| v.topic_error.clone())
                        .unwrap_or_default();
                    match voice {
                        Ok(entries) => v.session.voice_entries = entries,
                        Err(e) => v.message = e,
                    }
                    v.topics = saved.topics;
                    v.questions = saved.questions;
                    v.summary = saved.document.summary;
                    v.update_captions(saved.document.transcript, saved.document.turns, cx);
                    board::import_notes(&mut v.topics, &v.turns, &v.transcript, &m.manual);
                    merge::retire_journal(&mut v.topics);
                    v.select_saved_notes(cx);
                    v.saved_transcript();
                    if !v.lines.is_empty() {
                        v.list.scroll_to_reveal_item(0);
                    }
                    v.restore_hints();
                }
            },
        );
    }
    pub(super) fn begin_session(&mut self) {
        self.meter["currentVoice"] = Value::Null;
        self.meter["voiceChoices"] = Value::Null;
        self.meter["voiceRevision"] = Value::Null;
        self.ui.start_notes();
        self.ui.no_transcript = !self.ui.transcript_visible(self.analysis_enabled());
        self.page = self.ui.current_panel().unwrap_or(Page::Setup);
        self.generation += 1;
        self.streams.clear();
        for h in &self.hints {
            if !h.pinned && !h.hidden {
                opportunities::change(&mut self.topics, h, Stage::Unaddressed);
            }
        }
        self.hints.retain(|h| h.pinned && !h.hidden);
        // Edits are counted from the start of each recording.
        for h in &mut self.hints {
            h.sources.values_mut().for_each(|edits| *edits = 0);
        }
        let old = std::mem::take(&mut self.session);
        self.session = MeetingSession {
            mode: old.mode,
            private_meeting: old.private_meeting,
            codex_thread: old.codex_thread,
            voice_entries: old.voice_entries,
            files: old.files,
            failed_questions: old.failed_questions,
            questions_error: old.questions_error,
            image: old.image,
            ask_topic: old.ask_topic,
            ignored: old.ignored,
            learned: old.learned,
            initial_words: old.initial_words,
            automatic_words: old.automatic_words,
            corrected_terms: old.corrected_terms,
            hinted: self.transcript.clone(),
            initial_text: self.transcript.clone(),
            ..Default::default()
        };
        self.last_analysis.clone_from(&self.transcript);
        // Earlier recordings of this meeting owe no lane anything.
        let drafts = &mut self.session.drafts;
        for lane in [&mut drafts.covered, &mut drafts.noted, &mut drafts.drafted] {
            lane.extend(self.turns.iter().map(|r| r.turn_id));
        }
        self.session.drafts.next_after(self.ms());
    }

    /// Check and save everything a recording depends on.
    pub(super) fn prepare_start(
        &mut self,
        clicked: Instant,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<StartRequest> {
        self.prefs.sync_audio(&self.devices.inventory);
        if self.prefs.audio.iter().all(|p| !p.enabled) {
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
        if self.agent_mode(cx) {
            self.check_agent()?;
        }
        self.persist(cx)?;
        self.backend.echo.store(
            self.prefs.echo_suppression,
            std::sync::atomic::Ordering::Relaxed,
        );
        let settings = self.config(cx);
        if !crate::cohere::local(&settings.model) && !live::speech_model(&settings.model) {
            return Err(tr("Select a speech model.", "Wybierz model transkrypcji.").into());
        }
        let pair = self.get("pair", cx);
        Ok(StartRequest {
            title: self.get("title", cx),
            settings,
            priorities: self.prefs.audio.clone(),
            teams: crate::teams::Options {
                names: self.prefs.teams,
                voice: self.prefs.voice_commands,
            },
            pair: self.ui.pair.then_some(pair),
            resume: self.id.clone(),
            clicked,
            prepared: Instant::now(),
        })
    }

    fn start(&mut self, clicked: Instant, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        if self.recording || self.busy.is_some() || !self.streams.is_empty() {
            return Ok(());
        }
        let request = self.prepare_start(clicked, w, cx)?;
        let agent = self.agent_mode(cx);
        let listen = self.live_drafts(cx) && self.draft_mode() == "session";
        let rolling = (self.astra_backend() == Some(crate::quality::AstraBackend::Rolling)
            && request.settings.model == "gpt-live-transcribe")
            || (self.live_drafts(cx) && self.draft_mode() == "audio");
        self.busy = Some(tr("Starting…", "Uruchamianie…"));
        self.task(
            w,
            cx,
            |b| async move {
                let devices = crate::audio::devices();
                let recording = crate::Recording {
                    title: request.title,
                    settings: request.settings,
                    ids: devices::choices(&request.priorities, &devices),
                    teams: request.teams,
                    pair: request.pair,
                    resume: request.resume,
                    clicked: request.clicked,
                    prepared: request.prepared,
                };
                let id = crate::start(&b, recording)?;
                if rolling {
                    crate::start_rolling(&b, &id);
                }
                let active = b
                    .recording
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|s| s.recorder.routes())
                    .unwrap_or_default();
                Ok((id, devices, active))
            },
            move |v, r, w, cx| {
                v.busy = None;
                if let Ok((id, devices, active)) = r {
                    let resume = v.id.is_some();
                    v.id = Some(id);
                    v.editing = None;
                    v.speaker_target = None;
                    v.session.private_meeting = v.private_meeting();
                    v.recording = true;
                    v.paused = false;
                    v.session.dismissed_meter_error = None;
                    v.ui.saved_sidebar = v.sidebar;
                    v.sidebar = false;
                    v.session.rename = false;
                    v.ui.remove(Page::Costs);
                    v.ui.picker.clear();
                    v.begin_session();
                    v.session.rolling_audio = rolling;
                    if agent {
                        v.start_agent(w, cx);
                        v.open_agent(w, cx);
                    } else if listen {
                        if v.delta_live() {
                            v.start_delta(w, cx);
                        } else {
                            v.session.drafts.listener = Some(Default::default());
                        }
                    }
                    if v.session.initial_words.is_none() {
                        v.session.initial_words = Some(
                            entries(&v.get("words", cx))
                                .iter()
                                .map(|w| settings::norm(w))
                                .collect(),
                        );
                    }
                    v.inventory(devices);
                    v.devices.active = active;
                    v.devices.reset_retry();
                    v.last_signal = [v.ms(); 2];
                    v.reset_levels();
                    v.review = Value::Null;
                    v.session.inspect_pending = false;
                    v.list.set_follow_mode(FollowMode::Tail);

                    v.meter["mic_signal"] = json!(false);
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
        self.session.saved_manual = Some(manual.clone());
        self.busy = Some(tr("Saving…", "Zapisywanie…"));
        self.session.stopping = true;
        if let Some(agent) = self.agent() {
            agent.suspend_recovery(true);
        }
        self.session.stop_failed = false;
        self.session.stop_retried = false;
        self.limit_editor();
        self.end_talk(true, cx);
        for h in &mut self.hints {
            if !h.hidden && !h.pinned {
                h.hidden = true;
                opportunities::change(&mut self.topics, h, Stage::Unaddressed);
            }
        }
        if let Err(e) = self.save_topics(cx) {
            self.message = e;
            self.session.stop_failed = true;
        }
        self.ui.work_started = Some(Instant::now());
        self.ui.work_seconds = 0;
        self.ui.remove(Page::Ask);
        self.session.image = None;
        self.hover = false;
        self.session.files.clear();
        self.log("stop");
        self.task(
            w,
            cx,
            |b| async move { crate::stop(&b, manual).await },
            |v, r, w, cx| {
                v.editing = None;
                v.speaker_target = None;
                v.recording = false;
                v.session.stopping = false;
                v.paused = false;
                v.busy = None;
                v.sidebar = v.ui.saved_sidebar;
                v.session.tab = Tab::Brief;
                v.saved_transcript();
                v.ui.pair = false;
                v.meter["preview"] = Value::Null;
                v.session.stop_failed |= r
                    .as_ref()
                    .map_or(true, |s| s["error"].as_str().is_some_and(|e| !e.is_empty()));
                if let Ok(status) = r {
                    v.meter["ms"] = status["ms"].clone();
                    let reuse=v.mode().reuse_live_track(&status);
                    v.session.pending_speakers = status["speakers"] == true && !reuse;
                    v.log_fields(json!({"kind":"stop_speakers","reuse_live":reuse,"full_pass":v.session.pending_speakers}));
                    v.session.pending_astra = v
                        .astra_backend()
                        .filter(|_| status["quality"] == true && status["astra_failed"] != true);
                    v.session.pending_repair = status["quality"] == true
                        && v.auto_audio_repair()
                        && v.get("speech", cx).starts_with("gpt-");
                    v.message = status["error"].as_str().unwrap_or_default().into();
                    if let Some(data) = status["suggestions"].as_array() {
                        v.suggestions = data.clone();
                        v.offer_corrections();
                        v.learn(w, cx);
                    }
                }
                v.end_after = v.analysis_enabled() && v.prefs.final_notes;
                v.session.finishing = true;
                v.reload(w, cx);
                v.refresh(w, cx);
            },
        );
    }
    pub(super) fn reload(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else { return };
        let revision = self.session.document_revision;
        let generation = self.generation;
        self.busy = Some(tr("Reading…", "Wczytywanie…"));
        self.task(
            w,
            cx,
            |b| async move { crate::open_meeting(&b, id) },
            move |v, r, w, cx| {
                if v.generation != generation {
                    return;
                }
                // A question may have finished writing during Stop.
                if v.session.document_revision != revision {
                    v.reload(w, cx);
                    return;
                }
                v.busy = None;
                if let Ok(saved) = r {
                    v.questions = saved.questions;
                    v.ui.answer_scroll.scroll_to_bottom();
                    v.session.questions_error = saved.questions_error;
                    v.session.failed_questions.retain(|failed| {
                        !v.questions
                            .iter()
                            .any(|q| q.answer.is_some() && q.request_id == failed.request_id)
                    });
                    if let Some(err) = v.session.questions_error.clone() {
                        v.message = err;
                    }
                    if !v.recording {
                        v.summary = saved.document.summary;
                        v.meter["costs"] = json!(saved.document.costs);
                        v.update_captions(saved.document.transcript, saved.document.turns, cx);
                    }
                }
            },
        );
    }
    pub(super) fn log(&self, kind: &'static str) {
        self.log_fields(json!({"kind":kind}));
    }
    pub(super) fn meeting_event(&self, mut event: Value) {
        if let Some(id) = &self.id {
            event["ms"] = json!(self.ms());
            event["generation"] = json!(self.generation);
            crate::diagnostics::meeting_event(&self.backend.root, id, event);
        }
    }
    pub(super) fn log_fields(&self, mut event: Value) {
        if let Some(id) = &self.id {
            event["ms"] = json!(self.ms());
            event["turns"] = json!(self.lines.len());
            event["generation"] = json!(self.generation);
            crate::diagnostics::log_event(&self.backend, id, event);
        }
    }
    pub(super) fn ms(&self) -> u64 {
        self.meter["ms"].as_u64().unwrap_or(0)
    }
    pub(super) fn tick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick);
        self.last_tick = now;
        self.expire_notice(now, cx);
        if self.session.manual_due.is_some_and(|at| now >= at) && self.busy.is_none() {
            if let Err(e) = self.save_personal(cx) {
                self.message = e;
            }
            cx.notify();
        }
        self.update_activity(now, cx);
        for (&mode, stream) in &mut self.streams {
            if stream.drain(mode) {
                if mode == "ask" {
                    self.ui.answer_scroll.scroll_to_bottom();
                }
                cx.notify();
            }
        }
        self.preview_hints(cx);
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
        if !cfg!(test)
            && self.busy.is_none()
            && (self.recording || self.id.is_none() || self.ui.visible(Page::Audio))
        {
            self.check_audio(now, w, cx);
        }
        if self.recording && !self.sampling && self.busy.is_none() {
            self.sampling = true;
            let generation = self.generation;
            let revision = self.meter["revision"].as_u64().unwrap_or(u64::MAX);
            let voices = self.meter["voiceRevision"].as_u64().unwrap_or(u64::MAX);
            let pause_revision = self.session.pause_revision;
            self.quiet_task(
                w,
                cx,
                |b| async move { Ok(crate::meter(&b, revision, voices)) },
                move |v, r, w, cx| {
                    v.sampling = false;
                    if v.generation != generation || !v.recording || v.busy.is_some() {
                        return;
                    }
                    if let Ok(Some(sample)) = r {
                        v.show_sample(sample, pause_revision, w, cx);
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
            self.click(A::Check, w, cx);
        }
        if self.ui.goal
            && self.get("goal", cx) != self.topics.goal
            && self
                .session
                .last_tick_save
                .is_none_or(|t| t.elapsed() > Duration::from_millis(650))
        {
            self.session.last_tick_save = Some(now);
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
        self.run_scheduled(dt, w, cx);
        if let Err(e) = self.publish_speakers(w, cx) {
            self.message = e;
            cx.notify();
        }
        self.inspect_if_ready(w, cx);
    }
    /// Show what scheduled work changes without a click right away.
    fn run_scheduled(&mut self, dt: Duration, w: &mut Window, cx: &mut Context<Self>) {
        let shown = |v: &Self| {
            (
                v.message.clone(),
                v.hints.iter().filter(|h| !h.hidden).count(),
                v.streams.len(),
                v.session.queued.len(),
                v.session.failed.len(),
                v.session.retry_analysis_at,
            )
        };
        let before = shown(self);
        self.automate(dt, w, cx);
        if before != shown(self) {
            cx.notify();
        }
    }
    /// The gauges show every sample. The window itself is drawn again only for
    /// what it shows, and once a second for its costs and waiting times.
    pub(super) fn show_sample(
        &mut self,
        mut sample: crate::Sample,
        pause_revision: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.paused || pause_revision != self.session.pause_revision {
            sample.status["currentVoice"] = Value::Null;
        }
        let spoken = self.session.talk.as_mut().is_some_and(|t| t.changed());
        let repaint = spoken || self.slots.inline() || sample.repaints(&self.meter);
        let crate::Sample {
            status: mut data,
            transcript,
        } = sample;
        if repaint {
            cx.notify();
        }
        if let Some(next) = transcript {
            self.meter["ms"] = data["ms"].clone();
            self.meter["defer_turn"] = data["defer_turn"].clone();
            if next.mixed_voices != *self.session.mixed_voices {
                self.session.mixed_voices = std::rc::Rc::new(next.mixed_voices);
                self.list.remeasure_items(0..self.lines.len());
            }
            self.update_captions(next.text, next.turns, cx);
        }
        if let Some(items) = data["suggestions"].take().as_array() {
            self.suggestions = items.clone();
            self.offer_corrections();
            self.learn(w, cx);
        }
        if data["error"].as_str() != self.session.dismissed_meter_error.as_deref() {
            self.session.dismissed_meter_error = None;
        }
        if self.meter["preview"] != data["preview"] || self.meter["stable"] != data["stable"] {
            let last = self.lines.len();
            self.list.remeasure_items(last..last + 1);
        }
        if let Some(name) = data["self_name"].as_str() {
            if !self.topics.memory.is_object() {
                self.topics.memory = json!({});
            }
            self.topics.memory["self_name"] = json!(name);
        } else if self.prefs.teams
            && let Some(memory) = self.topics.memory.as_object_mut()
        {
            memory.remove("self_name");
        }
        self.meter = data;
        self.route_voice(w, cx);
        if self.session.urgent {
            self.run_scheduled(Duration::ZERO, w, cx);
        }
        self.sample_levels();
        self.gauges.update(cx, |_, cx| cx.notify());
    }
    pub(super) fn level(&self, i: usize) -> f32 {
        (self.meter["levels"][i].as_f64().unwrap_or_default() as f32).clamp(0., 1.)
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
            if term.is_empty() || self.session.ignored.iter().any(|v| v == term) {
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
                changed |= self.adopt(i, true, w, cx);
            }
        }
        if changed && let Err(e) = self.apply(cx) {
            self.message = e
        }
    }
    fn adopt(&mut self, i: usize, automatic: bool, w: &mut Window, cx: &mut Context<Self>) -> bool {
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
        if automatic && key == "words" {
            self.session
                .automatic_words
                .insert(super::settings::norm(term));
        }
        self.session.learned.insert(0, (key, term.into()));
        self.session.learned.truncate(4);
        list.push(term.into());
        self.set(key, list.join(", "), w, cx);
        true
    }
    pub(super) fn apply(&mut self, cx: &App) -> Result<()> {
        self.persist(cx)?;
        self.sync_live(cx)
    }
    fn sync_live(&self, cx: &App) -> Result<()> {
        if self.recording {
            let config = self.config(cx);
            crate::live_settings(&self.backend, self.id.clone().unwrap(), config)?;
        }
        Ok(())
    }
    pub(super) fn save_personal(&mut self, cx: &App) -> Result<()> {
        let result = self.write_personal(cx);
        self.session.manual_save_failed = result.is_err();
        result
    }
    fn write_personal(&mut self, cx: &App) -> Result<()> {
        self.session.manual_due = None;
        if self.recording {
            return Ok(());
        }
        let (Some(id), Some(saved)) = (&self.id, &self.session.saved_manual) else {
            return Ok(());
        };
        let manual = self.get("manual", cx);
        if &manual == saved {
            return Ok(());
        }
        let dir = store::folder(&self.backend.root, id)?;
        let _guard = self.backend.billing.lock().unwrap();
        self.session.manual_export_changed = !store::save_manual(&dir, saved, &manual)?;
        self.session.saved_manual = Some(manual);
        self.session.document_revision += 1;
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
        let automatic = goal_changed && topics.memory["auto_goal"].as_str() == Some(&topics.goal);
        if goal_changed {
            if !topics.memory.is_object() {
                topics.memory = json!({});
            }
            if !automatic {
                topics.memory["auto_goal"] = Value::Null;
                topics.memory["goal_cleared"] = json!(topics.goal.trim().is_empty());
                topics.memory["role"] = Value::Null;
                topics.memory["purpose"] = json!("");
                topics.memory["phase"] = json!("discussion");
            }
            topics.memory["suggested_goal"] = Value::Null;
            self.ui.preview_goal = None;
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
        for h in &self.hints {
            if !h.pinned
                && ((goal_changed && !automatic) || !hints::subject_open(&topics, h))
                && h.record
                    .and_then(|i| opportunities::history(&topics).get(i))
                    .and_then(opportunities::stage)
                    == Some(Stage::Live)
            {
                opportunities::change(&mut topics, h, Stage::Unaddressed);
            }
        }
        if let Some(id) = self.id.clone() {
            crate::save_topics(&self.backend, id, topics.clone())?;
        }
        self.topics = topics;
        if goal_changed {
            self.meeting_event(json!({"kind":"goal_changed","goal":self.topics.goal}));
        }
        if goal_changed && !automatic {
            self.session.revision += 1;
            for h in &mut self.hints {
                if !h.pinned {
                    h.hidden = true;
                }
            }
            self.session.hinted.clear();
            self.session.hint_due = Some(self.ms());
            self.discard_held_hints();
            self.session.undone = None;
            self.session.priority.clear();
        }
        self.sync_hints();
        Ok(())
    }
    pub(super) fn inspect_if_ready(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.session.inspect_pending && !self.working() {
            self.session.inspect_pending = false;
            if self.session.tab == Tab::Quality && !self.recording && self.review.is_null() {
                self.review(Edit::Inspect, w, cx);
            }
        }
    }

    pub(super) fn queue_repairs(&mut self, rows: &[store::TranscriptTurn]) {
        self.queue_since(&self.turns.clone(), rows);
    }

    pub(super) fn rolling_audio_active(&self) -> bool {
        self.session.rolling_audio
            || self.astra_backend() == Some(crate::quality::AstraBackend::Rolling)
    }

    pub(super) fn queue_live_repairs(
        &mut self,
        prior: &[store::TranscriptTurn],
        rows: &[store::TranscriptTurn],
    ) {
        if self.rolling_audio_active()
            && self.analysis_enabled()
            && (self.prefs.automatic || self.prefs.auto_notes)
            && rows
                .iter()
                .any(|r| r.correction.as_ref().is_some_and(|c| c.reason == "astra"))
        {
            self.queue_since(prior, rows);
        }
    }

    fn queue_since(&mut self, prior: &[store::TranscriptTurn], rows: &[store::TranscriptTurn]) {
        // New rows advance the normal cursor. Only existing rows whose
        // wording changed in the audio pass need a targeted recheck.
        let before = prior
            .iter()
            .map(|r| (r.turn_id, r.visible()))
            .collect::<std::collections::BTreeMap<_, _>>();
        // A complete second pass often changes just casing or punctuation.
        // Only revisit evidence that was actually used to build the board.
        fn references(value: &Value, ids: &mut std::collections::BTreeSet<u64>) {
            match value {
                Value::Array(items) => {
                    for item in items {
                        references(item, ids);
                    }
                }
                Value::Object(fields) => {
                    if let Some(id) = fields.get("turn_id").and_then(Value::as_u64) {
                        ids.insert(id);
                    }
                    for child in fields.values() {
                        references(child, ids);
                    }
                }
                _ => {}
            }
        }
        let mut cited = std::collections::BTreeSet::new();
        let astra =
            |r: &store::TranscriptTurn| r.correction.as_ref().is_some_and(|c| c.reason == "astra");
        if rows.iter().any(astra) {
            references(&json!(self.topics.topics), &mut cited);
            references(&self.topics.memory["spoken_notes"], &mut cited);
            references(&self.topics.memory["task_results"], &mut cited);
            references(&self.topics.memory["history"], &mut cited);
            cited.extend(self.topics.highlights.iter().map(|h| h.turn_id));
        }
        let words = |s: &str| {
            s.split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .map(str::to_lowercase)
                .collect::<Vec<_>>()
        };
        let rolling = self.rolling_audio_active();
        let pending = &self.session.repair_rechecks;
        self.session.repair_rechecks = rows
            .iter()
            .filter(|r| {
                r.automatically_repaired()
                    && (rolling && pending.contains(&r.turn_id)
                        || before.get(&r.turn_id).is_some_and(|old| {
                            *old != r.visible()
                                && (!astra(r)
                                    || cited.contains(&r.turn_id)
                                        && words(old) != words(r.visible()))
                        }))
            })
            .map(|r| r.turn_id)
            .collect();
        // A short quote can still match after the value in its note changed.
        // Keep the originals in the saved meeting through retries and failures.
        if let Some(notes) = self
            .topics
            .memory
            .get_mut("spoken_notes")
            .and_then(serde_json::Value::as_array_mut)
        {
            for note in notes {
                if let Some(id) = note["turn_id"].as_u64()
                    && self.session.repair_rechecks.contains(&id)
                {
                    note["needs_review"] = serde_json::json!(true);
                }
            }
        }
    }

    pub(super) fn review(&mut self, mut action: Edit, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else { return };
        let text = self.transcript.clone();
        let automatic = matches!(
            &action,
            Edit::Repair { latest: true, .. } | Edit::Astra { .. }
        );
        let speakers = matches!(&action, Edit::FinishSpeakers)
            || (automatic && std::mem::take(&mut self.session.pending_speakers));
        let speaker_start = speakers.then(Instant::now);
        let applying = matches!(&action, Edit::ApplyReview(_)).then(|| id.clone());
        let verification = automatic.then(|| std::mem::take(&mut self.session.verification));
        let proofreader = (automatic
            && self.analysis_enabled()
            && (self.prefs.automatic || self.prefs.auto_notes)
            && !self.session.failed.contains(&"memory"))
        .then(|| self.get("memory_model", cx));
        let (tx, rx) = mpsc::channel();
        self.progress = Some(rx);
        self.ui.progress_count = None;
        self.busy = Some(match &action {
            Edit::Astra { .. } => tr("Transcribing with Astra…", "Transkrypcja z Astrą…"),
            Edit::Repair { .. } => tr("Repairing the transcript…", "Poprawiam transkrypcję…"),
            Edit::ImproveSpeakers | Edit::FinishSpeakers => {
                tr("Analyzing the full recording…", "Analizuję całe nagranie…")
            }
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
                let mut background_error = None;
                if let Some(background) = verification
                    && let Edit::Repair { checks, .. } | Edit::Astra { checks, .. } = &mut action
                {
                    background_error = background.finish(checks).await.err();
                }
                let mut data = crate::quality_check(
                    &b,
                    id.clone(),
                    text,
                    action,
                    proofreader,
                    speakers,
                    crate::ReplyStream::new(tx),
                )
                .await?;
                if let Some(error) = background_error {
                    data["warning"] = json!(format!(
                        "{} {}",
                        error,
                        data["warning"].as_str().unwrap_or_default()
                    ));
                }
                let saved = crate::open_meeting(&b, id)?;
                Ok((
                    data,
                    saved.document.transcript,
                    saved.document.turns,
                    saved.document.costs,
                ))
            },
            move |v, r, _, cx| {
                v.busy = None;
                v.progress = None;
                v.ui.progress_count = None;
                if let Some(start)=speaker_start {
                    v.log_fields(json!({"kind":"finish_with_speakers","duration_ms":start.elapsed().as_millis(),"ok":r.is_ok()}));
                }
                if let Ok((data, text, rows, costs)) = r {
                    if let Some(key) = applying {
                        v.ui.reviews.remove(&key);
                        v.session.quality_filter = "repaired".into();
                    }
                    v.meter["costs"] = json!(costs);
                    if let Some(warning) = data["warning"].as_str().filter(|s| !s.is_empty()) {
                        if !v.message.is_empty() {
                            v.message.push(' ');
                        }
                        v.message.push_str(warning);
                    }
                    if v.session.quality_filter.is_empty() {
                        v.session.quality_filter = if data["issues"] != 0 {
                            "issues"
                        } else if data["unknown"] != 0 {
                            "unknown"
                        } else {
                            "all"
                        }
                        .into();
                    }
                    v.session.gap = None;
                    v.session.comparison.align(&data);
                    v.review = data;
                    v.editing = None;
                    v.speaker_target = None;
                    let changed = text != v.transcript || *v.turns != rows;
                    if automatic
                        && changed
                        && v.session.finishing
                        && v.analysis_enabled()
                        && (v.prefs.automatic || v.prefs.auto_notes)
                    {
                        v.queue_repairs(&rows);
                    }
                    v.update_captions(text, rows, cx);
                    if changed
                        && (!v.topics.topics.is_empty()
                            || v.topics.memory["spoken_notes"].is_array())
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
            Page::Audio => self.check_audio(Instant::now(), w, cx),
            Page::Keys => {
                if self.ui.login_cancel.is_none() {
                    self.ui.key_profile = if self.prefs.account.is_empty() {
                        "personal".into()
                    } else {
                        self.prefs.account.clone()
                    };
                }
                let profile = &self.ui.key_profile;
                self.accounts["chatgpt"][profile] =
                    crate::chatgpt::status(&self.backend.root, profile);
                self.clear_keys(w, cx);
            }
            Page::Models => self.ui.picker.clear(),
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
    pub(super) fn click(&mut self, action: UiAction, w: &mut Window, cx: &mut Context<Self>) {
        if action == A::Hint {
            self.session.voice_hint = None;
        }
        if action == A::Dismiss && self.ui.blocked_close {
            self.ui.blocked_close = false;
            cx.notify();
            return;
        }
        if action == A::Dismiss && self.message.is_empty() && self.recording {
            self.session.dismissed_meter_error = self.meter["error"].as_str().map(str::to_owned);
        }
        self.message.clear();
        if !(self.ui.command_notice
            && matches!(
                action,
                A::Panel(Page::Ask) | A::Tab(Tab::Questions) | A::ClosePanel(Page::Ask) | A::Zoom
            ))
        {
            self.ui.notice = None;
            self.ui.notice_start = None;
            self.ui.command_notice = false;
        }
        self.ui.blocked_close = false;
        if let Err(e) = self.command(action, w, cx) {
            self.message = e
        }
        cx.notify();
    }
    pub(super) fn command(
        &mut self,
        action: A,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if self.session.stopping && action.edits_notes() {
            return Ok(());
        }
        // Before anything is saved or checked for this action.
        let clicked = Instant::now();
        let idle = self.idle();
        let id = self.id.clone().unwrap_or_default();
        if matches!(action, A::Start | A::MeetingMode(_) | A::Profile(_))
            && matches!(
                self.ui.reviews.get(&id),
                Some(super::astra_review::ReviewState::Running)
            )
        {
            return Err(tr(
                "Astra is still reviewing this recording.",
                "Astra nadal sprawdza to nagranie.",
            )
            .into());
        }
        if self.private_meeting()
            && matches!(
                action,
                A::RetryAudio | A::RetryAstra | A::Repair | A::RepairAll | A::Transcribe(_)
            )
        {
            return Err(tr(
                "Online repair is off for private meetings.",
                "Naprawa online jest wyłączona dla prywatnych spotkań.",
            )
            .into());
        }
        if matches!(action, A::Tab(_) | A::Folder | A::ShowTasks) {
            if let Err(e) = self.save_personal(cx) {
                self.message = e;
            }
        } else if matches!(action, A::Start | A::Open(_) | A::New | A::Final)
            && let Err(e) = self.save_personal(cx)
        {
            self.session.tab = Tab::Personal;
            self.ui.zoom = false;
            return Err(e);
        }
        match action {
            A::ReviewLogin | A::RunReview | A::ApplyReview | A::DismissReview => {
                self.review_action(action, w, cx)
            }
            A::SavePersonal => self.save_personal(cx)?,
            A::RevertPersonal => {
                if self.session.manual_save_failed
                    && let Ok(dir) = store::folder(&self.backend.root, &id)
                    && let Ok(latest) = store::read(&dir)
                {
                    self.session.saved_manual = Some(latest.manual);
                }
                if let Some(value) = &self.session.saved_manual {
                    self.set("manual", value.clone(), w, cx);
                }
                self.session.manual_save_failed = false;
                self.session.manual_due = None;
            }
            A::Sidebar => {
                if self.ui.sidebar(f32::from(w.viewport_size().width)) == 0. {
                    self.ui.hidden = true;
                    self.sidebar = true;
                    self.clear_keys(w, cx);
                } else {
                    self.sidebar = !self.sidebar;
                }
            }
            A::Follow => {
                self.list.set_follow_mode(FollowMode::Tail);
                self.list.scroll_to_end();
            }
            A::Dismiss => {}
            A::Folder => crate::show_files(&self.backend, self.id.clone())?,
            A::CopyMeetingPath => {
                let path = store::folder(&self.backend.root, &id)?;
                cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
                self.ui.confirm(t("Meeting path copied"));
            }
            A::New if idle && self.id.is_some() => {
                self.navigate(Page::Setup, w, cx);
                self.clear(w, cx);
                if let Some((topics, files, draft, mode)) = self.ui.prepared.take() {
                    self.session.mode = mode;
                    self.set("goal", topics.goal.clone(), w, cx);
                    self.topics = topics;
                    self.session.files = files;
                    self.set("topic", draft, w, cx);
                }
                self.refresh(w, cx);
            }
            A::Open(arg) if idle => {
                self.navigate(Page::Setup, w, cx);
                self.open(arg, w, cx);
            }
            A::Rename if idle => {
                let title = self.get("title_edit", cx);
                crate::rename_meeting(&self.backend, id, title.clone())?;
                self.set("title", title, w, cx);
                self.session.rename = false;
                w.focus(&self.focus, cx);
                self.refresh(w, cx);
            }
            A::Start if idle => {
                self.navigate(Page::Setup, w, cx);
                self.start(clicked, w, cx)?;
            }
            A::Pause if self.recording && self.busy.is_none() => {
                self.end_talk(true, cx);
                self.paused = !self.paused;
                if let Some(agent) = self.agent() {
                    agent.suspend_recovery(self.paused);
                }
                self.meter["currentVoice"] = Value::Null;
                self.session.pause_revision += 1;
                crate::pause(&self.backend, self.paused);
                self.log(if self.paused { "pause" } else { "continue" });
            }
            A::Stop => self.stop(w, cx),
            A::NoiseReduction(mode) if self.busy.is_none() => {
                let prev = self.prefs.noise_reduction;
                self.prefs.noise_reduction = mode;
                if let Err(e) = self.persist(cx) {
                    self.prefs.noise_reduction = prev;
                    return Err(e);
                }
                self.sync_live(cx)?;
            }
            A::MoveDevice(..) | A::AudioEnabled(_) | A::WindowsAudio(_) | A::ForgetDevice(..)
                if self.busy.is_none() =>
            {
                self.edit_audio(action, w, cx)?
            }
            A::MeetingMode(value) if idle && !self.session.private_meeting => {
                self.ui.menu.clear();
                self.session.mode = (value != "reset").then(|| Mode::parse(&value));
                self.update_rates(cx);
                self.sync_models(w, cx);
            }
            A::SaveMode if idle && !self.session.private_meeting => {
                let mode = self.mode();
                self.prefs
                    .profiles
                    .entry(self.prefs.account.clone())
                    .or_default()
                    .insert("meeting_mode".into(), mode.id().into());
                self.persist(cx)?;
                self.session.mode = None;
            }
            A::AstraNotes(arg) if idle && self.astra_notes(cx) => {
                self.ui.menu.clear();
                self.prefs
                    .profiles
                    .entry(self.prefs.account.clone())
                    .or_default()
                    .insert("astra_notes".into(), arg);
                self.persist(cx)?;
            }
            A::AgentFolder
            | A::AgentFolderClear
            | A::AgentSearch(_)
            | A::AgentAudio(_)
            | A::StopAnswer
            | A::SkipTurn
            | A::OpenThread
            | A::CopyThread => self.agent_command(action, idle, w, cx)?,
            A::AstraAfterStop(arg) if idle && self.mode() == Mode::Custom => {
                self.ui.menu.clear();
                let account = self.prefs.account.clone();
                if account.is_empty() || (arg == "api" && !self.astra_key()) {
                    return Ok(());
                }
                // Keep the original API switch readable by earlier versions.
                self.prefs
                    .astra_after_stop
                    .insert(account.clone(), arg == "api");
                if arg == "rolling" {
                    self.prefs.astra_rolling.insert(account.clone());
                } else {
                    self.prefs.astra_rolling.remove(&account);
                }
                if arg == "codex" {
                    self.prefs.astra_codex.insert(account);
                } else {
                    self.prefs.astra_codex.remove(&account);
                }
                self.persist(cx)?;
            }
            A::Speech(arg) if idle && self.mode() == Mode::Custom => {
                self.ui.menu.clear();
                self.set("speech", arg, w, cx);
                self.update_rates(cx);
                self.sync_models(w, cx);
                self.persist(cx)?;
            }
            A::Add(index) => {
                self.adopt(index, false, w, cx);
                self.apply(cx)?;
            }
            A::Toggle(arg) => self.toggle_setting(arg, idle, w, cx)?,
            A::Teams if idle => {
                let start = self.probe.is_none();
                let result = crate::teams_test(
                    &self.backend,
                    if start { "start" } else { "stop" }.into(),
                    self.get("phrase", cx),
                )?;
                self.probe = start.then_some(result);
            }
            A::Topic => self.add_topic(w, cx)?,
            A::Cover(_) | A::Later(_) | A::Reopen(_) => {
                let mut topics = self.topics.clone();
                if let Some(previous) = action.set_topic_status(&mut topics) {
                    self.commit_topics(topics, cx)?;
                    self.session.undo_topic = Some(TopicUndo::Status(vec![previous]));
                }
            }
            A::Edit(index) if self.busy.is_none() => {
                let (Some(line), Some(turn)) = (self.lines.get(index), self.turns.get(index))
                else {
                    return Ok(());
                };
                let (_, speaker, text) = split_line(line);
                self.set(
                    "speaker",
                    if self.recording && crate::speakers::automatic_label(speaker) {
                        ""
                    } else {
                        speaker_input(speaker)
                    },
                    w,
                    cx,
                );
                self.set("edit", text, w, cx);
                self.editing = Some(index);
                self.speaker_target = Some((index, line.clone()));
                // Replacing an open menu keeps the current scroll anchor.
                self.session.reinterpret = None;
                self.session.turn_actions = false;
                self.session.turn_menu = Some(turn.turn_id);
                if self.recording && self.list.is_following_tail() {
                    self.session.resume_tail = true;
                    self.list.set_follow_mode(FollowMode::Normal);
                }
            }
            A::CloseTurn => self.close_turn_menu(),
            A::TurnActions(actions) => {
                self.session.turn_actions = actions;
            }
            A::UseTurn(op) => self.use_turn(op, w, cx)?,
            A::RetryAudio | A::RetryAstra => {
                self.retry_audio(matches!(action, A::RetryAstra), w, cx)?
            }
            A::ApplyAudio => self.apply_audio(w, cx)?,
            A::ToggleTask(id) => self.toggle_task(&id, cx)?,
            A::ShowTasks => {
                self.session.tab = Tab::Topics;
                self.session.topic_filter = 3;
            }
            A::ExportOverview if idle => {
                let dir = store::folder(&self.backend.root, &id)?;
                let path = store::export_overview(&dir, &self.summary)?;
                self.message = format!(
                    "{} · {}",
                    tr("Note saved", "Zapisano notatkę"),
                    path.display()
                );
            }
            A::MicLabel(label) if self.busy.is_none() => {
                self.set("speaker", label, w, cx);
                self.save_speaker(false, id, w, cx)?
            }
            A::NameVoice(number) if self.recording && self.busy.is_none() => {
                let name = self.speaker_name(cx);
                crate::name_voice(&self.backend, &id, number, &name)?;
                self.close_turn_menu();
                self.editing = None;
            }
            A::Speaker | A::Channel if self.busy.is_none() => {
                self.save_speaker(action == A::Channel, id, w, cx)?
            }
            A::Row(index) if idle => {
                self.session.gap = None;
                let data = &self.review["rows"][index];
                self.speaker_target = data["line_index"]
                    .as_u64()
                    .filter(|_| data["source"] == 1)
                    .and_then(|n| self.lines.get(n as usize).map(|s| (n as usize, s.clone())));
                self.set("edit", data["text"].as_str().unwrap_or_default(), w, cx);
                self.set(
                    "speaker",
                    speaker_input(data["speaker"].as_str().unwrap_or_default()),
                    w,
                    cx,
                );
                self.editing = Some(index);
            }
            A::ImproveSpeakers if idle => self.review(Edit::ImproveSpeakers, w, cx),
            A::Text | A::Repair | A::RepairAll | A::Undo if idle => {
                let turn = self
                    .editing
                    .and_then(|n| self.review["rows"][n]["id"].as_u64())
                    .map(|n| n as usize);
                let edit = match action {
                    A::Text => Edit::Edit {
                        id: turn.ok_or(tr("Select a turn", "Wybierz wypowiedź"))?,
                        text: self.get("edit", cx),
                    },
                    A::Undo => Edit::Undo,
                    _ => Edit::Repair {
                        settings: self.config(cx),
                        latest: false,
                        checks: Default::default(),
                        id: if matches!(action, A::RepairAll) {
                            None
                        } else {
                            Some(turn.ok_or(tr("Select a turn", "Wybierz wypowiedź"))?)
                        },
                    },
                };
                self.review(edit, w, cx);
            }
            A::Reply(arg) => {
                self.session.editing_command = None;
                self.reply = arg;
                self.session.ask_topic = None;
                self.areas["question"].update(cx, |e, cx| e.focus(w, cx));
            }
            A::IncludeQ(index) | A::IncludeA(index) => {
                let Some(q) = self.questions.get_mut(index) else {
                    return Ok(());
                };
                let (part, flag) = if matches!(action, A::IncludeQ(_)) {
                    (store::NotePart::Question, &mut q.question_in_note)
                } else {
                    (store::NotePart::Answer, &mut q.in_note)
                };
                crate::set_note_selection(&self.backend, id, index, part, !*flag)?;
                *flag = !*flag;
            }
            A::Ask if self.session.editing_command.is_some() => {
                self.run_edited_command(w, cx)?;
            }
            A::Steer | A::ClearDirection => {
                if !self.recording || self.session.stopping || self.session.finishing {
                    return Ok(());
                }
                let direction = if action == A::Steer {
                    let text = self.get("question", cx).trim().to_owned();
                    if text.is_empty() || self.session.image.is_some() {
                        return Ok(());
                    }
                    self.session.editing_command = None;
                    self.set("question", "", w, cx);
                    text
                } else {
                    self.session.socket = Default::default();
                    String::new()
                };
                self.session.direction = direction;
                self.discard_held_hints();
                if let Some(run) = self.session.hint_run.take() {
                    run.discard(&mut self.hints);
                }
                self.session.direction_pending = action == A::Steer;
                if self.session.direction_pending && self.has_meeting_speech() && !self.paused {
                    self.session.voice_hint = None;
                    self.command(A::Hint, w, cx)?;
                }
            }
            A::Ask | A::Hint | A::Summary | A::Final => {
                let key = match action {
                    A::Ask => "ask",
                    A::Hint => "memory",
                    A::Summary => {
                        self.session.refresh_board = true;
                        "memory"
                    }
                    _ => "final",
                };
                if action == A::Hint {
                    self.log("hint_requested");
                    self.session.hint_requested = true;
                }
                if key == "memory" {
                    self.session.analysis_misses = 0;
                    self.session.retry_analysis_at = None;
                }
                self.session.failed.retain(|v| *v != key);
                self.request(key, w, cx)?;
            }
            A::Promote(i) => self.promote(i, cx)?,
            A::Address(i) => {
                let ms = self.ms();
                if let Some(h) = self.hints.get_mut(i) {
                    if h.record.is_none() {
                        hints::remember(&mut self.topics, h, ms);
                    } else {
                        opportunities::link_subject(&self.topics, h);
                    }
                    h.hidden = true;
                    h.pinned = false;
                    opportunities::change(&mut self.topics, h, Stage::Addressed);
                    self.persist_pins(cx)?;
                    self.log_hint_action(i, "addressed");
                }
            }
            A::VoiceCommand(i) if self.session.editing_command == Some(i) => {
                self.run_edited_command(w, cx)?;
            }
            A::VoiceCommand(i) => {
                if let Some(entry) = self.session.voice_entries.get(i) {
                    self.interpret_turn(entry.text.clone(), self.fresh_voice_question(cx), w, cx)?;
                }
            }
            A::FollowUp(_) | A::AskPrivately(_, _) | A::EditVoice(_) => {
                if self.recording {
                    if !self.ui.visible(Page::Ask) {
                        self.select_panel(Page::Ask, w, cx);
                    }
                } else {
                    self.session.tab = Tab::Questions;
                }
                if let A::FollowUp(i) = action {
                    self.session.editing_command = None;
                    self.reply = Some(i);
                    self.session.ask_topic = None;
                } else if let A::EditVoice(i) = action {
                    if !self.get("question", cx).trim().is_empty() || self.session.image.is_some() {
                        return Err(tr(
                            "Finish your current draft first.",
                            "Najpierw dokończ bieżące pytanie.",
                        )
                        .into());
                    }
                    if let Some(entry) = self.session.voice_entries.get(i) {
                        self.session.editing_command =
                            (entry.destination == talk::Destination::Command).then_some(i);
                        self.reply = entry
                            .reply
                            .filter(|i| self.questions.get(*i).is_some_and(|q| q.answer.is_some()));
                        self.session.ask_topic = entry.topic_id.clone();
                        self.set("question", entry.text.clone(), w, cx);
                    }
                } else if let A::AskPrivately(n, i) = action
                    && let Some(q) = self
                        .topics
                        .topics
                        .get(n)
                        .and_then(|item| item.questions.get(i))
                {
                    if !self.get("question", cx).trim().is_empty() {
                        self.message = tr(
                            "Finish your current draft first.",
                            "Najpierw dokończ bieżące pytanie.",
                        )
                        .into();
                    } else {
                        let text = q.text.clone();
                        self.session.editing_command = None;
                        self.reply = None;
                        self.session.ask_topic = Some(board::topic_key(&self.topics.topics[n]));
                        self.set("question", text, w, cx);
                    }
                }
                self.areas["question"].update(cx, |e, cx| e.focus(w, cx));
            }
            A::TopicQuote(ref key, id) => {
                let entry = (key.clone(), id);
                if !self.session.expanded_quotes.remove(&entry) {
                    self.session.expanded_quotes.insert(entry);
                }
            }
            A::TraceQa(i) => {
                if let Some(n) = self.hint_topic(i) {
                    let key = board::topic_key(&self.topics.topics[n]);
                    self.session.expanded_qa.insert(key.clone());
                    self.session.earlier_qa.insert(key);
                    self.reveal_topic(n, w);
                } else if !self.ui.visible(Page::Ask) {
                    self.select_panel(Page::Ask, w, cx);
                }
            }
            A::ShowHint(i) => {
                let Some(target) = self.hints.get(i).filter(|h| !h.hidden) else {
                    return Ok(());
                };
                self.ui.no_hints = false;
                self.ui.hint_scroll.scroll_to_item(
                    self.hints
                        .iter()
                        .enumerate()
                        .filter(|(j, h)| {
                            !h.hidden
                                && (h.pinned && !target.pinned
                                    || h.pinned == target.pinned && *j < i)
                        })
                        .count(),
                );
            }
            A::Compare(i) => {
                if !self.session.compared.remove(&i) {
                    self.session.compared.insert(i);
                }
            }
            A::FilterTopics(i) => self.session.topic_filter = i,
            A::ToggleSubject(i) | A::TopicHistory(i) | A::TopicIssues(i) => {
                if let Some(topic) = self.topics.topics.get(i) {
                    let key = board::topic_key(topic);
                    let set = if matches!(action, A::TopicHistory(_)) {
                        &mut self.session.topic_history
                    } else if matches!(action, A::TopicIssues(_)) {
                        &mut self.session.topic_issues
                    } else {
                        &mut self.session.collapsed
                    };
                    if !set.remove(&key) {
                        set.insert(key);
                    }
                }
            }
            A::ToggleQa(ref key) | A::EarlierQa(ref key) => {
                let set = if matches!(action, A::ToggleQa(_)) {
                    &mut self.session.expanded_qa
                } else {
                    &mut self.session.earlier_qa
                };
                if !set.remove(key) {
                    set.insert(key.clone());
                }
            }
            A::Pin(index) | A::Hide(index) => {
                self.change_hint(index, matches!(action, A::Pin(_)), cx)?;
                self.log_hint_action(
                    index,
                    if matches!(action, A::Pin(_)) {
                        "toggle_pin"
                    } else {
                        "toggle_hidden"
                    },
                );
            }
            A::Check if idle && !self.ui.checking => {
                self.ui.checking = true;
                self.ui.update_checked = Some(Instant::now());
                self.task(
                    w,
                    cx,
                    |_| async { Ok(crate::updates::check_update().await) },
                    |v, r, _, _| {
                        v.ui.checking = false;
                        if let Ok(info) = r {
                            v.update = info
                        }
                    },
                );
            }
            A::Releases if idle && !self.ui.checking => crate::updates::open_releases()?,
            A::Install if idle && !self.ui.checking => {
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
            A::Prices if idle => {
                self.task(
                    w,
                    cx,
                    |b| async move { crate::catalog::refresh_prices(&b, true).await },
                    |v, r, _, cx| {
                        if matches!(r, Ok(Some(true))) {
                            v.ui.confirm(tr("Prices updated", "Cennik odświeżony"));
                            v.update_rates(cx);
                        } else {
                            v.message =
                                tr("Price update unavailable", "Nie udało się odświeżyć cen")
                                    .into();
                        }
                    },
                );
            }
            other => self.menu_action(other, w, cx)?,
        }
        Ok(())
    }
    pub(super) fn speaker_name(&self, cx: &App) -> String {
        let name = self.get("speaker", cx);
        match name.trim() {
            label if label == t("Others") => "Rozmówcy".to_owned(),
            "Others (remote)" if !self.prefs.polish => "Others".into(),
            "Me (remote)" if !self.prefs.polish => "Me".into(),
            name => name.to_owned(),
        }
    }

    fn save_speaker(
        &mut self,
        channel: bool,
        id: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let name = self.speaker_name(cx);
        if channel && !self.recording {
            self.review(Edit::Channel { name }, w, cx);
        } else {
            let (n, expected) = if channel {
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
                Some(channel),
            )?;
            if let Some(updated) = result {
                let mut rows = (*self.turns).clone();
                if let Some(row) = rows.get_mut(n) {
                    row.lock_speaker();
                }
                self.update_captions(updated, rows, cx);
                if !self.topics.topics.is_empty() {
                    self.save_topics(cx)?;
                }
                if !self.recording {
                    self.review = Value::Null;
                    if self.session.tab == Tab::Quality {
                        self.review(Edit::Inspect, w, cx);
                    }
                }
            }
        }
        self.close_turn_menu();
        self.editing = None;
        Ok(())
    }
    fn log_hint_action(&self, index: usize, action: &'static str) {
        if let Some(h) = self.hints.get(index) {
            self.meeting_event(json!({"kind":"hint_action","action":action,"history":h.record,"text":h.text,"topic":h.topic,"hidden":h.hidden,"pinned":h.pinned}));
        }
    }
    pub(super) fn change_hint(&mut self, index: usize, pin: bool, cx: &App) -> Result<()> {
        if !pin {
            self.session.undone = Some(A::Hide(index));
        }
        let ms = self.ms();
        let Some(hint_id) = self.hints.get(index).map(|h| h.hint_id) else {
            return Ok(());
        };
        let mut preview = false;
        for run in self
            .session
            .hint_run
            .iter_mut()
            .chain(self.session.held_hints.iter_mut().map(|(_, r)| r))
        {
            if !pin && !self.hints[index].hidden {
                run.dismissed_during
                    .insert(hint_key(&self.hints[index].text));
            }
            if run.preview.contains(&hint_id) {
                preview = true;
                run.accept_preview(&self.hints[index], &mut self.topics);
            }
        }
        if let Some(h) = self.hints.get_mut(index) {
            // A stale preview can outlast its update while the user reads it.
            preview |= h.stale && h.record.is_none();
            if pin {
                h.pinned = !h.pinned;
                if !h.pinned && !hints::subject_open(&self.topics, h) {
                    self.session.undone = Some(A::Pin(index));
                }
                h.hidden = false;
            } else {
                h.hidden = !h.hidden;
            }
            if pin && h.pinned && h.topic.is_empty() {
                let title = h.text.clone();
                let new_id = format!("pin-{}", chrono::Utc::now().timestamp_micros());
                let item = if let Some(item) = self
                    .topics
                    .topics
                    .iter_mut()
                    .find(|t| conversation::open(t) && hint_key(&t.title) == hint_key(&title))
                {
                    item
                } else {
                    self.topics.topics.push(store::Topic {
                        title,
                        status: store::TopicStatus::Open,
                        related: vec![],
                        questions: vec![],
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
            if !pin {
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
            opportunities::change(
                &mut self.topics,
                h,
                if h.hidden {
                    Stage::Dismissed
                } else {
                    Stage::Live
                },
            );
            if !h.hidden && h.remaining.is_zero() {
                h.remaining = h.lifetime;
            }
        }
        self.persist_pins(cx)
    }
    pub(super) fn cancel_topic(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let draft = self.get("topic", cx);
        if !draft.trim().is_empty() {
            self.ui.topic_draft = draft;
        }
        self.ui.add_topic = false;
        self.set("topic", "", w, cx);
        w.focus(&self.focus, cx);
    }
    fn add_topic(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let title = self.get("topic", cx).trim().to_owned();
        let key = hint_key(&title);
        if key.is_empty()
            || self
                .topics
                .topics
                .iter()
                .any(|t| conversation::open(t) && hint_key(&t.title) == key)
        {
            return Ok(());
        }
        self.track_topic(title, w, cx)?;
        self.ui.topic_draft.clear();
        self.session.topic_filter = 0;
        w.focus(&self.focus, cx);
        self.ui.add_topic = false;
        self.set("topic", "", w, cx);
        Ok(())
    }
    fn track_topic(&mut self, title: String, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let mut topics = self.topics.clone();
        let normalized = hint_key(&title);
        if normalized.is_empty() {
            return Ok(());
        }
        let index = if let Some(at) = topics
            .topics
            .iter()
            .position(|topic| hint_key(&topic.title) == normalized)
        {
            if !matches!(topics.topics[at].status, store::TopicStatus::Open) {
                self.command(A::Reopen(at), w, cx)?;
            }
            at
        } else {
            if let Some(removed) = topics.memory["removed"].as_array_mut() {
                removed.retain(|key| key.as_str() != Some(&normalized));
            }
            topics.topics.push(store::Topic {
                title,
                status: store::TopicStatus::Open,
                related: vec![],
                questions: vec![],
                detail: String::new(),
                quote: String::new(),
                fields: Default::default(),
            });
            self.commit_topics(topics, cx)?;
            self.session.undo_topic = None;
            self.topics.topics.len() - 1
        };
        if self.recording {
            self.reveal_topic(index, w);
        }
        Ok(())
    }
    fn toggle_setting(
        &mut self,
        arg: Flag,
        idle: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let flag = match arg {
            Flag::Ui => &mut self.prefs.polish,
            Flag::VoiceCommands if !self.recording => &mut self.prefs.voice_commands,
            Flag::Teams if !self.recording => &mut self.prefs.teams,
            Flag::Voices if !self.recording => &mut self.prefs.voices,
            Flag::EchoSuppression if self.busy.is_none() => {
                let prev = self.prefs.echo_suppression;
                self.prefs.echo_suppression = !prev;
                if let Err(e) = self.persist(cx) {
                    self.prefs.echo_suppression = prev;
                    return Err(e);
                }
                self.backend.echo.store(
                    self.prefs.echo_suppression,
                    std::sync::atomic::Ordering::Relaxed,
                );
                return Ok(());
            }
            Flag::Adaptive if !self.recording => &mut self.prefs.adaptive,
            Flag::MicBoost if self.busy.is_none() => {
                let prev = self.prefs.mic_boost;
                self.prefs.mic_boost = !prev;
                if let Err(e) = self.persist(cx) {
                    self.prefs.mic_boost = prev;
                    return Err(e);
                }
                self.sync_live(cx)?;
                return Ok(());
            }
            Flag::Polish => &mut self.prefs.polish_context,
            Flag::Analysis if idle && !self.private_meeting() => &mut self.prefs.analysis,
            Flag::Metrics => &mut self.prefs.metrics,
            Flag::UseQa => &mut self.prefs.use_qa,
            Flag::AutoRepair if idle => &mut self.prefs.auto_repair,
            Flag::AgentFast if self.agent_settings_enabled() => {
                if let Some(agent) = self.agent() {
                    self.prefs.agent_fast = agent.fast_mode();
                }
                &mut self.prefs.agent_fast
            }
            Flag::AgentPersist if idle && !self.private_meeting() => &mut self.prefs.agent_persist,
            Flag::AstraDelta if idle => &mut self.prefs.astra_live_delta,
            Flag::Listen => &mut self.prefs.listen,
            Flag::Final => &mut self.prefs.final_notes,
            _ => return Ok(()),
        };
        *flag = !*flag;
        if arg == Flag::AgentFast {
            self.persist(cx)?;
            self.refresh_agent_options(Some(self.prefs.agent_fast), w, cx);
            return Ok(());
        }
        if arg == Flag::UseQa && !self.prefs.use_qa {
            self.session.qa_due = None;
            self.session.socket = Default::default();
            self.session.socket_account.clear();
        }
        if arg == Flag::Analysis {
            self.sync_models(w, cx);
        }
        if arg == Flag::Ui {
            let defaults = SETTINGS
                .iter()
                .map(|(k, _)| *k)
                .filter(|k| k.ends_with("_prompt") && self.get(k, cx) == prompt(k))
                .collect::<Vec<_>>();
            crate::i18n::set_ui_language(if self.prefs.polish { "pl" } else { "en" });
            self.refresh_placeholders(w, cx);
            for key in defaults {
                self.set(key, prompt(key), w, cx);
            }
        }
        self.apply(cx)?;
        Ok(())
    }
}
