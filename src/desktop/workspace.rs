use super::*;
#[derive(Clone, Debug, PartialEq)]
pub(super) struct QuestionDraft {
    pub request_id: Option<String>,
    pub text: String,
    pub image: Option<Vec<u8>>,
    pub reply: Option<usize>,
    pub topic_id: Option<String>,
    pub account: String,
    pub model: String,
}
pub(super) fn hint_key(s: &str) -> String {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
type Prepared = (
    store::MeetingTopics,
    Vec<documents::Reference>,
    String,
    Option<Mode>,
);
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Brief,
    Details,
    Personal,
    Topics,
    Full,
    Questions,
    Quality,
    History,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Split {
    Width,
    Tools,
    Live,
}
#[derive(Clone)]
pub(super) enum TopicUndo {
    Removed(usize, Box<store::Topic>),
    Status(Vec<store::Topic>),
}

#[derive(Default)]
pub(super) struct MeetingSession {
    pub mode: Option<Mode>,
    pub private_meeting: bool,
    pub mixed_voices: std::rc::Rc<BTreeMap<u64, String>>,
    pub pause_revision: u64,
    pub direction: String,
    pub direction_pending: bool,
    pub talk: Option<talk::Talk>,
    pub voice_entries: Vec<talk::Entry>,
    pub voice_pending: bool,
    pub editing_command: Option<usize>,
    pub command_feedback: Option<(String, String)>,
    pub reinterpret: Option<reinterpret::RetryTurn>,
    pub reinterpret_error: Option<(u64, String)>,
    pub lanes: Vec<metrics::Lane>,
    pub show_cost_tokens: bool,
    pub show_pricing: bool,
    pub recheck: Option<u64>,
    pub recheck_request: Option<u64>,
    pub recheck_retried: bool,
    pub merge_pair: (String, String),
    pub voice_scanned: Option<u64>,
    pub voice_seen: std::collections::BTreeSet<u64>,
    pub tab: Tab,
    pub saved_manual: Option<String>,
    pub transcript_width: std::rc::Rc<std::cell::Cell<Pixels>>,
    pub manual_due: Option<Instant>,
    pub manual_export_changed: bool,
    pub manual_save_failed: bool,
    pub inspect_pending: bool,
    pub rename: bool,
    /// Stop reported an error, even if the message is gone by now.
    pub stop_failed: bool,
    /// The last update after Stop had its one repeat.
    pub stop_retried: bool,
    pub suggested: String,
    pub image: Option<Vec<u8>>,
    pub files: Vec<documents::Reference>,
    pub selected: Option<usize>,
    pub cited_span: Option<(u64, store::TurnSpan)>,
    pub priority: String,
    pub voice_hint: Option<String>,
    pub recent_status: Option<(u64, &'static str)>,
    pub held_hints: Vec<(Vec<Value>, hints::HintRun)>,
    pub qa_due: Option<usize>,
    pub topic_history: std::collections::BTreeSet<String>,
    pub topic_issues: std::collections::BTreeSet<String>,
    pub ask_topic: Option<String>,
    pub expanded_quotes: std::collections::BTreeSet<(String, u64)>,
    pub collapsed: std::collections::BTreeSet<String>,
    pub expanded_qa: std::collections::BTreeSet<String>,
    pub earlier_qa: std::collections::BTreeSet<String>,
    pub compared: std::collections::BTreeSet<usize>,
    pub topic_filter: usize,
    pub hint_run: Option<hints::HintRun>,
    // The drafts live in the board's history. Coalesce their wake-ups across batches.
    pub review_follow_ups: bool,
    pub analysis_misses: u8,
    pub retry_analysis_at: Option<Instant>,
    pub addressed: Vec<assistant::Addressed>,
    pub waiting: BTreeMap<&'static str, u64>,
    pub initial_text: String,
    pub expanded_covered: Option<String>,
    pub undo_topic: Option<TopicUndo>,
    pub ignored: Vec<String>,
    pub learned: Vec<(&'static str, String)>,
    pub undone: Option<A>,
    pub why: bool,
    pub quality_filter: String,
    pub gap: Option<usize>,
    pub pending_repair: bool,
    pub pending_astra: Option<crate::quality::AstraBackend>,
    pub pending_speakers: bool,
    pub drafts: drafts::Drafts,
    pub codex_thread: Option<store::CodexThread>,
    pub handing_off: bool,
    pub followup_unavailable: bool,
    pub rolling_audio: bool,
    pub audio_checks: crate::quality::AudioChecks,
    pub verification: crate::quality::Background,
    pub verification_due: u64,
    /// Start of the oldest clip the background check still owes.
    pub verification_from: Option<u64>,
    pub recheck_batch: Vec<u64>,
    pub recheck_fallback: std::collections::VecDeque<Vec<u64>>,
    pub repair_rechecks: std::collections::VecDeque<u64>,
    pub next_live_recheck_ms: u64,
    pub finishing: bool,
    pub stopping: bool,
    pub dismissed_meter_error: Option<String>,
    pub failed_questions: Vec<QuestionDraft>,
    pub questions_error: Option<String>,
    pub document_revision: u64,
    pub elapsed: BTreeMap<&'static str, u64>,
    pub socket: crate::notes::Session,
    pub gemini_cache: crate::notes::GeminiCache,
    pub socket_account: String,
    pub observed_note: Option<String>,
    pub note_due: Option<u64>,
    pub refresh_board: bool,
    /// Stop goes straight to the final note, which reads the captions as text.
    pub final_from_text: bool,
    pub goal_requested: bool,
    pub last_auto_goal_ms: Option<u64>,
    pub update_highlights: bool,
    pub hinted: String,
    pub active_question: Option<QuestionDraft>,
    pub urgent: bool,
    pub deferred_question: bool,
    pub hint_due: Option<u64>,
    pub listening_due: u64,
    pub remote_batch: bool,
    pub commentary_sent: Option<u64>,
    pub latest_change_ms: u64,
    pub revision: u64,
    pub next_request: u64,
    pub active: BTreeMap<&'static str, assistant::RequestTag>,
    pub queued: BTreeMap<&'static str, Option<QuestionDraft>>,
    pub corrected_terms: Vec<String>,
    pub term_page: usize,
    pub automatic_words: std::collections::HashSet<String>,
    pub initial_words: Option<std::collections::HashSet<String>>,
    pub hint_requested: bool,
    pub correction: Option<u64>,
    pub turn_menu: Option<u64>,
    pub turn_actions: bool,
    pub resume_tail: bool,
    pub hint_block: Option<&'static str>,
    pub hint_notice: Option<&'static str>,
    pub comparison: super::documents::Comparison,
    pub failed: Vec<&'static str>,
    pub last_tick_save: Option<Instant>,
}

#[derive(Default)]
pub(super) struct Workspace {
    pub reviews: BTreeMap<String, super::astra_review::ReviewState>,
    pub meeting: Option<Page>,
    pub settings: Option<Page>,
    pub last_panel: Option<Page>,
    /// Instruction files found for the chosen context folder.
    pub agent_sources: Vec<PathBuf>,
    pub hidden: bool,
    pub modal: Option<Page>,
    pub zoom: bool,
    pub saved_sidebar: bool,
    pub no_transcript: bool,
    pub no_hints: bool,
    pub no_notes: bool,
    pub notes: live_notes::NotesView,
    pub metrics_collapsed: bool,
    pub width: f32,
    pub tool_share: f32,
    pub handle: Option<Split>,
    pub layout_revision: u64,
    pub key_profile: String,
    pub login_cancel: Option<tokio::sync::oneshot::Sender<()>>,
    pub picker: String,
    pub filter: String,
    pub menu: String,
    pub prompt: String,
    pub pair: bool,
    pub show_prompt: bool,

    pub add_topic: bool,
    pub topic_draft: String,
    pub preview_goal: Option<String>,
    pub goal: bool,
    pub references: bool,
    pub bill: bool,
    pub period: String,
    pub update_checked: Option<Instant>,
    pub checking: bool,
    pub blocked_close: bool,
    pub notice: Option<&'static str>,
    pub notice_start: Option<Instant>,
    pub command_notice: bool,
    pub work_started: Option<Instant>,
    pub work_seconds: u64,
    pub progress_count: Option<(usize, usize)>,
    pub answer_scroll: ScrollHandle,
    pub hint_scroll: ScrollHandle,
    pub catalog_checked: Option<Instant>,
    pub loading: Option<String>,
    pub catalog_error: String,
    pub prepared: Option<Prepared>,
}
impl Workspace {
    pub fn visible(&self, p: Page) -> bool {
        !self.hidden && (self.meeting == Some(p) || !self.zoom && self.settings == Some(p))
    }
    pub fn docked(&self) -> bool {
        !self.hidden && (self.meeting.is_some() || self.settings.is_some())
    }
    pub fn current_panel(&self) -> Option<Page> {
        [self.last_panel, self.meeting, self.settings]
            .into_iter()
            .flatten()
            .find(|p| self.visible(*p))
    }
    pub fn can_toggle_pane(&self, action: &A, analysis: bool) -> bool {
        let transcript = self.transcript_visible(analysis);
        let hints = analysis && !self.no_hints;
        let notes = !self.no_notes;
        match action {
            A::HideTranscript => hints || notes,
            A::HideHints => transcript || notes,
            A::HideNotes => transcript || hints,
            _ => true,
        }
    }
    pub fn transcript_visible(&self, analysis: bool) -> bool {
        // A new private meeting may have disabled the last visible pane (Hints).
        !self.no_transcript || self.no_notes && (!analysis || self.no_hints)
    }
    pub fn width(screen: f32, preferred: f32) -> f32 {
        let min = (screen - 390.).clamp(254., 326.);
        let max = (screen * 0.46)
            .floor()
            .min(700.)
            .min(screen - 430.)
            .max(min);
        (if preferred > 0. {
            preferred
        } else {
            (screen * 0.32).min(460.)
        })
        .clamp(min, max)
        .round()
    }
    pub fn sidebar(&self, screen: f32) -> f32 {
        let width = if screen <= 900. || (self.docked() && screen <= 1220.) {
            188.
        } else {
            (screen * 0.26).clamp(194., 254.)
        };
        if self.docked()
            && (screen <= 1020. || screen - width - self.width - view::RAIL_WIDTH - 7. < 450.)
        {
            0.
        } else {
            width
        }
    }
    fn slot(&mut self, p: Page) -> &mut Option<Page> {
        match p {
            Page::Ask | Page::Topics => &mut self.meeting,
            Page::Audio
            | Page::Models
            | Page::Costs
            | Page::Language
            | Page::Prompts
            | Page::Keys => &mut self.settings,
            _ => unreachable!("not a dock panel: {p:?}"),
        }
    }
    pub fn show(&mut self, p: Page) {
        self.zoom = false;
        self.hidden = false;
        *self.slot(p) = Some(p);
        self.last_panel = Some(p);
    }
    pub fn remove(&mut self, p: Page) {
        if self.slot(p).take_if(|open| *open == p).is_some() {
            self.zoom = false;
            self.last_panel = self.meeting.or(self.settings);
            self.menu.clear();
        }
    }
}
impl Desktop {
    /// Leave the title editor. Notices about other work stay on screen.
    fn cancel_rename(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.session.rename = false;
        w.focus(&self.focus, cx);
        cx.notify();
    }
    pub(super) fn hotkey(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = e.keystroke.key.as_str();
        if key == "escape" {
            if self.session.talk.is_some() {
                self.end_talk(true, cx);
                cx.stop_propagation();
                w.prevent_default();
                return;
            }
            let inspecting = self.session.tab == Tab::Quality && self.progress.is_some();
            if self.session.rename
                && self.ui.modal.is_none()
                && (inspecting
                    || self.fields["title_edit"]
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(w))
            {
                self.cancel_rename(w, cx);
                cx.stop_propagation();
                w.prevent_default();
                return;
            }
            if inspecting && self.ui.modal.is_none() {
                return;
            }
            if self.session.turn_menu.is_some() {
                self.close_turn_menu();
                w.focus(&self.focus, cx);
            } else if !self.ui.menu.is_empty() {
                self.ui.menu.clear();
            } else if !self.ui.picker.is_empty() && self.ui.visible(Page::Models) {
                self.ui.picker.clear();
            } else if self.ui.modal.is_some() {
                self.close_modal(w, cx);
            } else if self.ui.visible(Page::Language) && !self.get("term_filter", cx).is_empty() {
                self.set("term_filter", "", w, cx);
            } else if (self.reply.is_some()
                || self.session.ask_topic.is_some()
                || self.session.editing_command.is_some())
                && self.areas["question"]
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(w)
            {
                self.click(A::Reply(None), w, cx);
            } else if self.ui.add_topic
                && self.fields["topic"].read(cx).focus_handle(cx).is_focused(w)
            {
                self.cancel_topic(w, cx);
            } else if self.ui.preview_goal.is_some()
                && self.areas["goal_suggestion"]
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(w)
            {
                self.ui.preview_goal = None;
                w.focus(&self.focus, cx);
            } else if self.session.rename {
                self.cancel_rename(w, cx);
            } else if let Some(p) = self.ui.current_panel() {
                self.close_panel(p, w, cx);
            } else {
                return;
            }
            cx.stop_propagation();
            w.prevent_default();
            cx.notify();
            return;
        }
        if key == "enter" && !e.keystroke.modifiers.shift {
            let focused = |name: &str| self.fields[name].read(cx).focus_handle(cx).is_focused(w);
            let id = if self.ui.visible(Page::Keys)
                && self.ui.modal.is_none()
                && let Some(provider) = ["openai", "claude", "gemini"]
                    .into_iter()
                    .find(|key| focused(&format!("{key}_key")))
            {
                A::SaveKey(provider)
            } else if self.ui.modal.is_none()
                && (if self.recording {
                    self.ui.visible(Page::Ask)
                } else {
                    self.id.is_some() && self.session.tab == Tab::Questions
                })
                && self.areas["question"]
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(w)
            {
                A::Ask
            } else if focused("model_search")
                && !self.ui.picker.is_empty()
                && self.ui.visible(Page::Models)
            {
                A::ChooseFirst
            } else if focused("term_input") {
                A::TermAdd
            } else if focused("topic") {
                A::Topic
            } else if focused("title_edit") {
                if !self.idle() {
                    // Keep the draft and any notice until Save works again.
                    cx.stop_propagation();
                    w.prevent_default();
                    return;
                }
                A::Rename
            } else if focused("language_search") {
                A::LanguageAdd("")
            } else if focused("speaker")
                && (self.session.turn_menu.is_some() && !self.session.turn_actions
                    || self.ui.modal.is_none()
                        && self.session.tab == Tab::Quality
                        && self.editing.is_some())
            {
                A::Speaker
            } else {
                return;
            };
            self.click(id, w, cx);
            cx.stop_propagation();
            w.prevent_default();
            return;
        }
        if self.focus.is_focused(w)
            && let Some(split) = self.ui.handle
        {
            let dir = match key {
                "left" | "up" => -1.,
                "right" | "down" => 1.,
                "home" => -20.,
                "end" => 20.,
                _ => return,
            };
            self.ui.layout_revision += 1;
            self.resize(
                split,
                match split {
                    Split::Live => self.prefs.hint_share + dir * 0.05,
                    Split::Tools => self.ui.tool_share + dir * 0.05,
                    Split::Width => self.ui.width - dir * 16.,
                },
            );
            cx.notify();
        }
    }
    pub(super) fn resize(&mut self, axis: Split, value: f32) {
        match axis {
            Split::Width => self.prefs.panel_width = value.max(0.),
            Split::Live => self.prefs.hint_share = value.clamp(0.05, 0.95),
            Split::Tools => self.ui.tool_share = value.clamp(0.01, 0.99),
        }
    }
    pub(super) fn clear_keys(&self, w: &mut Window, cx: &mut Context<Self>) {
        for key in ["openai_key", "gemini_key", "claude_key"] {
            self.set(key, "", w, cx);
        }
    }
    pub(super) fn close_panel(&mut self, p: Page, w: &mut Window, cx: &mut Context<Self>) {
        if p == Page::Keys {
            self.clear_keys(w, cx);
        }
        if p == Page::Models {
            self.ui.picker.clear();
        }
        if p == Page::Topics
            && let Err(e) = self.save_topics(cx)
        {
            self.message = e;
        }
        self.ui.remove(p);
        self.page = self.ui.current_panel().unwrap_or(Page::Setup);
    }
    pub(super) fn close_turn_menu(&mut self) {
        self.clear_turn_menu();
        self.resume_turn_scroll();
    }
    pub(super) fn resume_turn_scroll(&mut self) {
        if std::mem::take(&mut self.session.resume_tail) && self.recording {
            self.list.set_follow_mode(FollowMode::Tail);
        }
    }
    pub(super) fn clear_turn_menu(&mut self) {
        if self.session.turn_menu.take().is_some() {
            self.session.turn_actions = false;
            self.session.reinterpret = None;
            self.editing = None;
            self.speaker_target = None;
        }
    }

    pub(super) fn close_modal(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.ui.modal == Some(Page::Update) && self.busy.is_some() {
            return;
        }
        w.close_dialog(cx);
        self.modal_closed(w, cx);
    }
    pub(super) fn modal_closed(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.probe.take().is_some() {
            let _ = crate::teams_test(&self.backend, "stop".into(), String::new());
        }
        w.focus(&self.focus, cx);
        self.ui.modal = None;
        self.ui.menu.clear();
        self.page = self.ui.current_panel().unwrap_or(Page::Setup);
    }
    pub(super) fn select_panel(&mut self, p: Page, w: &mut Window, cx: &mut Context<Self>) {
        if self.ui.visible(p) {
            self.close_panel(p, w, cx);
            return;
        }
        if self.ui.hidden {
            for other in [self.ui.meeting, self.ui.settings].into_iter().flatten() {
                self.close_panel(other, w, cx);
            }
        } else if let Some(other) = *self.ui.slot(p)
            && other != p
        {
            self.close_panel(other, w, cx);
        }
        self.ui.show(p);
        self.navigate(p, w, cx);
    }
    fn reveal_evidence(&mut self, index: usize) {
        if self.recording {
            self.ui.no_transcript = false;
            self.session.resume_tail = false;
            self.list.set_follow_mode(FollowMode::Normal);
        } else {
            self.session.tab = Tab::Full;
        }
        self.list.scroll_to_reveal_item(index);
    }
    pub(super) fn menu_action(
        &mut self,
        action: A,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let idle = self.idle();
        match action {
            A::Settings => {
                if !self.ui.visible(Page::Models) {
                    self.select_panel(Page::Models, w, cx);
                }
            }
            A::Panel(p) => {
                if p == Page::Costs && self.ui.bill {
                    if self.meter["costs"].is_object() {
                        self.ui.remove(p);
                    }
                    self.ui.bill = false;
                }
                self.select_panel(p, w, cx);
            }
            A::Bill => {
                if !self.ui.bill {
                    self.ui.remove(Page::Costs);
                }
                self.ui.bill = true;
                self.select_panel(Page::Costs, w, cx);
            }
            A::ClosePanel(p) => self.close_panel(p, w, cx),
            A::Modal(Page::History) if self.recording => self.open_modal(Page::History, w, cx),
            A::Modal(page) if idle && page != Page::History => {
                self.open_modal(page, w, cx);
                if page == Page::Tools {
                    self.click(A::Teams, w, cx);
                }
            }
            A::Close => self.close_modal(w, cx),
            A::Zoom => {
                if self.ui.meeting == Some(Page::Ask) && self.ui.settings.is_some() {
                    self.ui.zoom = !self.ui.zoom;
                }
            }
            A::HideTranscript | A::HideHints | A::HideNotes
                if !self.ui.can_toggle_pane(&action, self.analysis_enabled()) => {}
            A::HideTranscript => {
                self.ui.no_transcript = !self.ui.no_transcript;
                if self.ui.no_transcript {
                    self.close_turn_menu();
                }
            }
            A::HideHints => {
                self.ui.no_hints = !self.ui.no_hints;
                self.hover = false;
            }
            A::HideNotes => self.ui.no_notes = !self.ui.no_notes,
            A::ToggleNotes(section) => self.toggle_notes(section, w, cx),
            A::TrackNote | A::TrackHighlight(_) => self.track_note(action, w, cx),
            A::FoldMetrics => self.ui.metrics_collapsed = !self.ui.metrics_collapsed,
            A::ShowWhy => self.session.why = !self.session.why,
            A::UndoHint => {
                if let Some(undo) = self.session.undone.take() {
                    self.click(undo, w, cx);
                    self.session.undone = None;
                }
            }
            A::Tab(arg) if !self.recording && self.id.is_some() => {
                self.close_turn_menu();
                if self.session.tab == Tab::Quality && self.progress.is_some() {
                    return Ok(());
                }
                if arg == Tab::Quality && self.session.tab != Tab::Quality {
                    self.session.quality_filter.clear();
                    self.session.comparison = Default::default();
                    self.review = Value::Null;
                    self.editing = None;
                    self.session.gap = None;
                }
                w.focus(&self.focus, cx);
                self.session.tab = arg;
                match arg {
                    Tab::Personal => {
                        self.areas["manual"].update(cx, |field, cx| field.focus(w, cx))
                    }
                    Tab::Questions => self.ui.answer_scroll.scroll_to_bottom(),
                    Tab::History => {
                        self.fields["hint_filter"].update(cx, |field, cx| field.focus(w, cx))
                    }
                    _ => {}
                }
                if self.session.tab == Tab::Quality && self.review.is_null() {
                    self.session.inspect_pending = true;
                    self.inspect_if_ready(w, cx);
                }
            }
            A::EditTitle if idle => {
                self.set("title_edit", self.meeting_heading(cx), w, cx);
                self.session.rename = true;
                self.fields["title_edit"].update(cx, |field, cx| field.focus(w, cx));
            }
            A::CancelTitle => self.cancel_rename(w, cx),
            A::SuggestTitle => {
                let mut list = vec![saved::strip_note_markers(&self.session.suggested)];
                list.extend(saved::title_ideas(&self.summary));
                list.retain(|s| !s.is_empty());
                if !list.is_empty() {
                    let next = list
                        .iter()
                        .position(|v| *v == self.get("title_edit", cx))
                        .map_or(0, |n| (n + 1) % list.len());
                    self.set("title_edit", list[next].clone(), w, cx);
                }
            }
            A::All => crate::show_files(&self.backend, None)?,
            A::Theme(light) => {
                self.prefs.light = Some(light);
                self.apply_theme(w, cx);
                self.persist(cx)?;
            }
            A::Locale(pl) if idle => {
                if pl != self.prefs.polish {
                    self.click(A::Toggle(Flag::Ui), w, cx);
                }
                self.close_modal(w, cx);
            }
            A::QaPrompt => self.ui.show_prompt = !self.ui.show_prompt,
            A::Prompt(arg) => {
                let mut items = self.ui.prompt.split_whitespace().collect::<Vec<_>>();
                if items.contains(&arg) {
                    items.retain(|v| *v != arg)
                } else {
                    items.push(arg)
                }
                self.ui.prompt = items.join(" ");
            }
            A::Reset(arg) => self.set(&arg, prompt(&arg), w, cx),
            A::Pair if idle => self.ui.pair = !self.ui.pair,
            A::AddToggle | A::RestoreTopic => {
                if action == A::RestoreTopic {
                    let draft = std::mem::take(&mut self.ui.topic_draft);
                    self.set("topic", draft, w, cx);
                }
                self.ui.add_topic = true;
                self.edit_topic(w, cx);
            }
            A::CancelTopic => self.cancel_topic(w, cx),
            A::SuggestGoal => {
                if let Some(value) = self.goal_suggestion() {
                    self.set("goal_suggestion", value.to_owned(), w, cx);
                    self.ui.preview_goal = Some(value.to_owned());
                    self.areas["goal_suggestion"].update(cx, |e, cx| e.focus(w, cx));
                } else if self.can_suggest_goal() {
                    self.click(A::Summary, w, cx);
                    self.session.goal_requested = self.streams.contains_key("memory");
                }
            }
            A::UseGoal => {
                let value = if self.ui.preview_goal.is_some() {
                    self.get("goal_suggestion", cx)
                } else {
                    self.topics.memory["auto_goal"]
                        .as_str()
                        .or_else(|| self.goal_suggestion())
                        .unwrap_or(&self.topics.goal)
                        .to_owned()
                };
                if !value.trim().is_empty() {
                    let old = self.get("goal", cx);
                    let mut next = self.topics.clone();
                    next.memory["auto_goal"] = Value::Null;
                    next.memory["suggested_goal"] = Value::Null;
                    next.memory["goal_cleared"] = json!(false);
                    self.set("goal", value.trim(), w, cx);
                    if let Err(e) = self.commit_topics(next, cx) {
                        self.set("goal", old, w, cx);
                        return Err(e);
                    }
                    self.ui.preview_goal = None;
                    w.focus(&self.focus, cx);
                }
            }
            A::EditGoal => {
                if let Some(value) = self.topics.memory["auto_goal"]
                    .as_str()
                    .or_else(|| self.goal_suggestion())
                    .map(str::to_owned)
                {
                    self.set("goal_suggestion", value.clone(), w, cx);
                    self.ui.preview_goal = Some(value);
                    self.areas["goal_suggestion"].update(cx, |e, cx| e.focus(w, cx));
                }
            }
            A::DismissGoal => {
                let mut next = self.topics.clone();
                let Some(original) = self
                    .ui
                    .preview_goal
                    .as_deref()
                    .or_else(|| self.topics.memory["auto_goal"].as_str())
                    .or_else(|| self.goal_suggestion())
                    .map(str::to_owned)
                else {
                    return Ok(());
                };
                let original = &original;
                if !next.memory["dismissed_goals"].is_array() {
                    next.memory["dismissed_goals"] = json!([]);
                }
                if !conversation::goal_dismissed(&next.memory, original) {
                    next.memory["dismissed_goals"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!(original));
                }
                if next.memory["suggested_goal"] == *original {
                    next.memory["suggested_goal"] = Value::Null;
                }
                let old = self.get("goal", cx);
                if next.memory["auto_goal"] == *original && old == *original {
                    self.set("goal", "", w, cx);
                }
                if let Err(e) = self.commit_topics(next, cx) {
                    self.set("goal", old, w, cx);
                    return Err(e);
                }
                self.ui.preview_goal = None;
                w.focus(&self.focus, cx);
            }
            A::Goal => {
                self.ui.preview_goal = None;
                if self.ui.goal {
                    self.save_topics(cx)?;
                }
                self.ui.goal = !self.ui.goal;
                if self.ui.goal {
                    self.areas["goal"].update(cx, |field, cx| field.focus(w, cx));
                }
            }
            A::Refs => self.ui.references = !self.ui.references,
            A::DeleteRef(i) => {
                if i < self.session.files.len() {
                    self.session.files.remove(i);
                }
            }
            A::Merge(from, to) => {
                self.session.merge_pair = (from, to);
                if self.ui.modal != Some(Page::Merge) {
                    self.open_modal(Page::Merge, w, cx);
                }
            }
            A::ApplyMerge if self.ui.modal == Some(Page::Merge) => self.apply_merge(w, cx)?,
            A::DeclineMerge => {
                let mut next = self.topics.clone();
                let pair = next.memory["merge_offer"].take();
                if !pair
                    .as_array()
                    .is_some_and(|p| p.len() == 2 && p.iter().all(Value::is_string))
                {
                    return Ok(());
                }
                if !next.memory["declined_merges"].is_array() {
                    next.memory["declined_merges"] = json!([]);
                }
                next.memory["declined_merges"]
                    .as_array_mut()
                    .unwrap()
                    .push(pair);
                self.commit_topics(next, cx)?;
            }
            A::UndoTopic => {
                if let Some(undo) = self.session.undo_topic.clone() {
                    let mut current = self.topics.clone();
                    match undo {
                        TopicUndo::Removed(index, old) => {
                            if !current
                                .topics
                                .iter()
                                .any(|t| hint_key(&t.title) == hint_key(&old.title))
                            {
                                if let Some(list) = current.memory["removed"].as_array_mut() {
                                    list.retain(|v| v.as_str() != Some(&hint_key(&old.title)));
                                }
                                current.topics.insert(index.min(current.topics.len()), *old);
                            }
                        }
                        TopicUndo::Status(previous) => {
                            // A command can touch one topic twice. Unwind in reverse
                            // and leave all intervening evidence and titles intact.
                            for old in previous.into_iter().rev() {
                                if let Some(topic) = current.topics.iter_mut().find(|t| {
                                    if let Some(id) = old.fields.get("id") {
                                        t.fields.get("id") == Some(id)
                                    } else {
                                        t.title == old.title
                                    }
                                }) {
                                    topic.status = old.status;
                                    if let Some(value) = old.fields.get("manual") {
                                        topic.fields.insert("manual".into(), value.clone());
                                    } else {
                                        topic.fields.remove("manual");
                                    }
                                }
                            }
                        }
                    }
                    self.commit_topics(current, cx)?;
                    self.session.undo_topic = None;
                }
            }
            A::DeleteTopic(i) if i < self.topics.topics.len() => {
                let mut updated = self.topics.clone();
                let item = updated.topics.remove(i);
                if !updated.memory.is_object() {
                    updated.memory = json!({});
                }
                let mut removed = updated.memory["removed"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                removed.push(json!(hint_key(&item.title)));
                updated.memory["removed"] = json!(removed);
                merge::retire(&mut updated.memory, &board::topic_key(&item));
                self.commit_topics(updated, cx)?;
                self.session.undo_topic = Some(TopicUndo::Removed(i, Box::new(item)));
                self.session.selected = None;
            }
            A::ToggleCovered(n) => {
                if let Some(item) = self.topics.topics.get(n) {
                    let key = board::topic_key(item);
                    self.session.expanded_covered =
                        (self.session.expanded_covered.as_ref() != Some(&key)).then_some(key);
                }
            }
            A::Bring(i) if self.recording && self.analysis_enabled() => {
                self.save_topics(cx)?;
                if let Some(topic) = self.topics.topics.get(i) {
                    self.session.priority = topic.fields["id"].as_str().unwrap_or_default().into();
                    self.ui.no_hints = false;
                    self.click(A::Hint, w, cx);
                }
            }
            A::TurnEvidence(id) | A::TimedEvidence(id, _) => {
                self.session.cited_span = match action {
                    A::TimedEvidence(_, span) => Some((id, span)),
                    _ => None,
                };
                if let Some(index) = store::TranscriptTurn::presentation_index(&self.turns, id) {
                    self.reveal_evidence(index);
                }
            }
            A::Evidence(i) => {
                self.session.cited_span = None;
                if let Some(item) = self.topics.topics.get(i) {
                    self.session.selected = Some(i);
                    if !self.recording {
                        self.session.tab = Tab::Full;
                    }
                    let sources = citations::Citations::new(&self.turns);
                    if let Some(v) = item.fields.get("evidence")
                        && let Some(n) = sources.proof(v)
                    {
                        self.session.cited_span =
                            sources.proof_span(n, v).map(|s| (self.turns[n].turn_id, s));
                        self.reveal_evidence(n);
                    }
                }
            }
            A::Period(arg) => self.ui.period = arg,
            A::RetryQuality if idle => self.review(crate::quality::Action::Inspect, w, cx),
            A::ReviewFilter(arg) => self.session.quality_filter = arg.into(),
            A::ClearImage => self.session.image = None,
            A::CancelEdit => self.editing = None,
            A::Transcribe(i) if idle => {
                self.editing = Some(i);
                self.click(A::Repair, w, cx);
            }
            A::Retry(i) | A::RetryFailed(i) => {
                if self.can_ask() {
                    let mut question = self.question_state(cx);
                    let mut consume = false;
                    if matches!(action, A::RetryFailed(_)) {
                        let Some(failed) = self.session.failed_questions.get(i) else {
                            return Ok(());
                        };
                        question.text.clone_from(&failed.text);
                        question.image.clone_from(&failed.image);
                        question.reply = failed.reply;
                        question.topic_id.clone_from(&failed.topic_id);
                        question.request_id.clone_from(&failed.request_id);
                    } else {
                        let Some(q) = self.questions.get(i).filter(|q| q.answer.is_none()) else {
                            return Ok(());
                        };
                        question.text.clone_from(&q.question);
                        question.reply = q.reply_to;
                        // An unanswered follow-up inherits its parent's topic until the answer arrives.
                        question.topic_id = q.topic_id.clone().filter(|_| q.reply_to.is_none());
                        question.request_id.clone_from(&q.request_id);
                        if !q.image {
                            question.image = None;
                        } else if question.image.is_none() {
                            return Err(t(
                                "Attach an image to your question, then select “Retry with image”.",
                            )
                            .into());
                        } else {
                            consume = true;
                        }
                    }
                    self.request_with("ask", Some(question), false, w, cx)?;
                    if consume {
                        self.session.image = None;
                    }
                }
            }
            A::Forget(i) if i < self.session.learned.len() => {
                let (field, value) = self.session.learned.remove(i);
                let mut terms = actions::entries(&self.get(field, cx));
                terms.retain(|v| v != &value);
                if field == "words" {
                    self.session.automatic_words.remove(&settings::norm(&value));
                }
                self.session.ignored.push(value);
                self.set(field, terms.join(", "), w, cx);
                self.apply(cx)?;
            }
            A::TermPage(page) => self.session.term_page = page,
            A::Ignore(i) => {
                if let Some(v) = self.suggestions.get(i) {
                    self.session
                        .ignored
                        .push(v["value"].as_str().unwrap_or_default().into());
                }
            }
            other => self.settings_action(other, w, cx)?,
        }
        Ok(())
    }
}
