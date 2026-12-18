use super::*;
#[derive(Clone, Debug, PartialEq)]
pub(super) struct QueuedQuestion {
    pub request_id: Option<String>,
    pub text: String,
    pub image: Option<Vec<u8>>,
    pub reply: Option<usize>,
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
type Prepared = (store::MeetingTopics, Vec<(String, String)>, String);
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Brief,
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
#[derive(Default)]
pub(super) struct Workspace {
    pub panels: Vec<Page>,
    pub hidden: bool,
    pub modal: Option<Page>,
    pub zoom: bool,
    pub tab: Tab,
    pub inspect_pending: bool,
    pub rename: bool,
    pub suggested: String,
    pub saved_sidebar: bool,
    pub no_hints: bool,
    pub no_summary: bool,
    pub folded: bool,
    pub width: f32,
    pub tool_share: f32,
    pub drag: Option<(Split, f32, f32, f32)>,
    pub handle: Option<Split>,
    pub devices: Vec<String>,
    pub key_profile: String,
    pub picker: String,
    pub filter: String,
    pub menu: String,
    pub prompt: String,
    pub pair: bool,
    pub show_prompt: bool,
    pub image: Option<Vec<u8>>,
    pub files: Vec<(String, String)>,
    pub selected: Option<usize>,
    pub priority: String,
    pub held_hints: Vec<(String, hints::HintRun)>,
    pub hint_run: Option<hints::HintRun>,
    pub analysis_misses: u8,
    pub hint_misses: u8,
    pub retry_hint_at: Option<Instant>,
    pub retry_analysis_at: Option<Instant>,

    pub addressed: Vec<assistant::Addressed>,
    pub waiting: BTreeMap<&'static str, u64>,
    pub initial_text: String,
    pub expanded: [bool; 2],
    pub undo_topic: Option<(usize, store::Topic, bool)>,
    pub add_topic: bool,
    pub goal: bool,
    pub references: bool,
    pub ignored: Vec<String>,
    pub learned: Vec<(&'static str, String)>,
    pub undone: Option<usize>,
    pub why: bool,
    pub bill: bool,
    pub period: String,
    pub quality_filter: String,
    pub update_checked: Option<Instant>,
    pub pending_repair: bool,
    pub finishing: bool,
    pub stopping: bool,
    pub blocked_close: bool,
    pub dismissed_meter_error: Option<String>,
    pub notice: Option<&'static str>,
    pub work_started: Option<Instant>,
    pub work_seconds: u64,
    pub progress_count: Option<(usize, usize)>,
    pub failed_questions: Vec<QueuedQuestion>,
    pub questions_error: Option<String>,
    pub answer_scroll: ScrollHandle,
    pub queued_question: Option<QueuedQuestion>,
    pub catalog_checked: Option<Instant>,
    pub elapsed: BTreeMap<&'static str, u64>,
    pub last_summary: String,
    pub hinted: String,
    pub active_question: Option<QueuedQuestion>,
    pub queued: Option<&'static str>,
    pub last_preview: String,
    pub preview_ms: u64,
    pub urgent: bool,
    pub hint_requested: bool,
    pub memory_due: u64,
    pub loading: Option<String>,
    pub catalog_error: String,
    pub comparison: super::documents::Comparison,
    pub failed: Vec<&'static str>,
    pub last_tick_save: Option<Instant>,
    pub prepared: Option<Prepared>,
}
impl Workspace {
    pub fn visible(&self, p: Page) -> bool {
        !self.hidden && self.panels.contains(&p) && (!self.zoom || p == Page::Ask)
    }
    pub fn docked(&self) -> bool {
        !self.hidden && !self.panels.is_empty()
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
        if self.docked() && (screen <= 1020. || screen - width - self.width - 51. < 450.) {
            0.
        } else {
            width
        }
    }
    pub fn show(&mut self, p: Page) {
        self.zoom = false;
        if self.hidden {
            self.panels.clear();
        }
        self.hidden = false;
        self.panels.retain(|v| *v != p);
        if self.panels.len() == 2 {
            self.panels.remove(0);
        }
        self.panels.push(p);
    }
    pub fn remove(&mut self, p: Page) {
        self.zoom = false;
        self.panels.retain(|v| *v != p);
        self.menu.clear();
    }
}
impl Desktop {
    pub(super) fn hotkey(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = e.keystroke.key.as_str();
        if key == "escape" {
            if !self.ui.menu.is_empty() {
                self.ui.menu.clear();
            } else if !self.ui.picker.is_empty() && self.ui.visible(Page::Models) {
                self.ui.picker.clear();
            } else if self.ui.modal.is_some() {
                self.close_modal(w, cx);
            } else if self.ui.rename {
                self.ui.rename = false;
            } else if self.ui.docked()
                && let Some(p) = self.ui.panels.last().copied()
            {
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
            let id = if self.ui.modal.is_none()
                && (if self.recording {
                    self.ui.visible(Page::Ask)
                } else {
                    self.id.is_some() && self.ui.tab == Tab::Questions
                })
                && self.areas["question"]
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(w)
            {
                "ask"
            } else if focused("model_search")
                && !self.ui.picker.is_empty()
                && self.ui.visible(Page::Models)
            {
                "choose-first"
            } else if focused("term_input") {
                "term-add"
            } else if focused("topic") {
                "topic"
            } else if focused("title_edit") {
                "rename"
            } else if focused("language_search") {
                "language-add"
            } else if focused("speaker")
                && (self.ui.modal == Some(Page::Speaker)
                    || self.ui.modal.is_none()
                        && self.ui.tab == Tab::Quality
                        && self.editing.is_some())
            {
                "speaker"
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
        self.page = self.ui.panels.last().copied().unwrap_or(Page::Setup);
    }
    pub(super) fn close_modal(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.probe.take().is_some() {
            let _ = crate::teams_test(&self.backend, "stop".into(), String::new());
        }
        w.focus(&self.focus, cx);
        if self.ui.modal.take() == Some(Page::Speaker) {
            self.editing = None;
            self.speaker_target = None;
        }
        self.ui.menu.clear();
        self.page = self.ui.panels.last().copied().unwrap_or(Page::Setup);
    }
    pub(super) fn select_panel(&mut self, p: Page, w: &mut Window, cx: &mut Context<Self>) {
        if self.ui.visible(p) {
            self.close_panel(p, w, cx);
            return;
        }
        if self.ui.hidden || self.ui.panels.len() == 2 && !self.ui.panels.contains(&p) {
            let old = self.ui.panels.clone();
            for other in old {
                if !self.ui.hidden && self.ui.panels.len() < 2 {
                    break;
                }
                self.close_panel(other, w, cx);
            }
        }
        self.ui.show(p);
        self.navigate(p, w, cx);
    }
    pub(super) fn menu_action(
        &mut self,
        key: &str,
        arg: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<bool> {
        let idle = !self.recording && !self.working();
        let i = arg.parse::<usize>().unwrap_or_default();
        match key {
            "settings" => {
                let visible = self
                    .ui
                    .panels
                    .iter()
                    .any(|p| !matches!(p, Page::Ask | Page::Notes));
                if !visible {
                    self.select_panel(Page::Models, w, cx);
                } else if self.ui.zoom {
                    self.ui.zoom = false
                } else {
                    self.ui.hidden = !self.ui.hidden;
                    self.clear_keys(w, cx);
                }
            }
            "panel" => {
                let p = match arg {
                    "audio" => Page::Audio,
                    "models" => Page::Models,
                    "terms" => Page::Language,
                    "prompts" => Page::Prompts,
                    "topics" => Page::Topics,
                    "keys" => Page::Keys,
                    "notes" => Page::Notes,
                    "qa" => Page::Ask,
                    "costs" | "bill" => {
                        let detail = arg == "bill";
                        if self.ui.bill != detail {
                            self.ui.remove(Page::Costs);
                        }
                        self.ui.bill = detail;
                        Page::Costs
                    }
                    _ => return Ok(false),
                };
                self.select_panel(p, w, cx);
            }
            "modal" => {
                let page = match arg {
                    "history" if self.recording => Page::History,
                    "locale" if idle => Page::Locale,
                    "updates" if idle => Page::Update,
                    "teams" if idle => Page::Tools,
                    _ => return Ok(true),
                };
                self.ui.modal = Some(page);
                self.navigate(page, w, cx);
                if page == Page::Tools {
                    self.click("teams", w, cx);
                }
            }
            "close" => self.close_modal(w, cx),
            "zoom" => self.ui.zoom = !self.ui.zoom,
            "hide-hints" => {
                self.ui.no_hints = !self.ui.no_hints;
                self.hover = false;
            }
            "hide-notes" => self.ui.no_summary = !self.ui.no_summary,
            "fold" => self.ui.folded = !self.ui.folded,
            "show-why" => self.ui.why = !self.ui.why,
            "undo-hint" => {
                if let Some(index) = self.ui.undone.take() {
                    self.click(&format!("hide/{index}"), w, cx);
                    self.ui.undone = None;
                }
            }
            "tab" if !self.recording && self.id.is_some() => {
                w.focus(&self.focus, cx);
                self.ui.tab = match arg {
                    "full" => Tab::Full,
                    "questions" => {
                        self.ui.answer_scroll.scroll_to_bottom();
                        Tab::Questions
                    }
                    "quality" => Tab::Quality,
                    "history" => {
                        self.fields["hint_filter"].update(cx, |field, cx| field.focus(w, cx));
                        Tab::History
                    }
                    _ => Tab::Brief,
                };
                if self.ui.tab == Tab::Quality && self.review.is_null() {
                    self.ui.inspect_pending = true;
                    self.inspect_if_ready(w, cx);
                }
            }
            "edit-title" if idle => {
                self.set("title_edit", self.meeting_heading(cx), w, cx);
                self.ui.rename = true;
            }
            "cancel-title" => self.ui.rename = false,
            "suggest-title" => {
                let mut list = vec![self.ui.suggested.clone()];
                list.extend(
                    self.summary
                        .lines()
                        .map(|l| l.trim_matches([' ', '-', '*', '_', '.']).to_owned())
                        .filter(|s| !s.starts_with('#') && (8..=90).contains(&s.chars().count()))
                        .take(4),
                );
                list.retain(|s| !s.is_empty());
                if !list.is_empty() {
                    let next = list
                        .iter()
                        .position(|v| *v == self.get("title_edit", cx))
                        .map_or(0, |n| (n + 1) % list.len());
                    self.set("title_edit", list[next].clone(), w, cx);
                }
            }
            "all" => crate::show_files(&self.backend, None)?,
            "theme" => {
                if (arg == "light") != self.prefs.light {
                    self.click("toggle/theme", w, cx)
                }
            }
            "locale" if idle => {
                if (arg == "pl") != self.prefs.polish {
                    self.click("toggle/ui", w, cx);
                }
                self.close_modal(w, cx);
            }
            "menu" => {
                if self.ui.menu == arg {
                    self.ui.menu.clear()
                } else {
                    self.ui.menu = arg.into()
                }
            }
            "qa-prompt" => self.ui.show_prompt = !self.ui.show_prompt,
            "prompt" => {
                let mut items = self.ui.prompt.split_whitespace().collect::<Vec<_>>();
                if items.contains(&arg) {
                    items.retain(|v| *v != arg)
                } else {
                    items.push(arg)
                }
                self.ui.prompt = items.join(" ");
            }
            "reset" => self.set(arg, prompt(arg), w, cx),
            "pair" if idle => self.ui.pair = !self.ui.pair,
            "add-toggle" => self.ui.add_topic = !self.ui.add_topic,
            "goal" => {
                if self.ui.goal {
                    self.save_topics(cx)?;
                }
                self.ui.goal = !self.ui.goal;
            }
            "refs" => self.ui.references = !self.ui.references,
            "delete-ref" => {
                if i < self.ui.files.len() {
                    self.ui.files.remove(i);
                }
            }
            "undo-topic" => {
                if let Some((index, old, removed)) = self.ui.undo_topic.clone() {
                    let mut current = self.topics.clone();
                    if removed {
                        if !current
                            .topics
                            .iter()
                            .any(|t| hint_key(&t.title) == hint_key(&old.title))
                        {
                            if let Some(list) = current.memory["removed"].as_array_mut() {
                                list.retain(|v| v.as_str() != Some(&hint_key(&old.title)));
                            }
                            current.topics.insert(index.min(current.topics.len()), old);
                        }
                    } else if let Some(topic) = current.topics.iter_mut().find(|t| {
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
                    self.commit_topics(current, cx)?;
                    self.ui.undo_topic = None;
                }
            }
            "delete-topic" if i < self.topics.topics.len() => {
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
                self.commit_topics(updated, cx)?;
                self.ui.undo_topic = Some((i, item, true));
                self.ui.selected = None;
            }
            "group" if i < 2 => self.ui.expanded[i] = !self.ui.expanded[i],
            "bring" if self.recording && self.prefs.analysis => {
                self.save_topics(cx)?;
                if let Some(topic) = self.topics.topics.get(i) {
                    self.ui.priority = topic.fields["id"].as_str().unwrap_or_default().into();
                    self.ui.no_hints = false;
                    self.click("hint", w, cx);
                }
            }
            "expand-topic" => {
                self.ui.selected = if self.ui.selected == Some(i) {
                    None
                } else {
                    Some(i)
                }
            }
            "evidence" => {
                if let Some(item) = self.topics.topics.get(i) {
                    self.ui.selected = Some(i);
                    if !self.recording {
                        self.ui.tab = Tab::Full;
                    }
                    if !item.quote.is_empty()
                        && let Some(n) = self
                            .lines
                            .iter()
                            .position(|line| line.contains(&item.quote))
                    {
                        self.list.scroll_to_reveal_item(n);
                    }
                }
            }
            "period" => self.ui.period = arg.into(),
            "retry-quality" if idle => self.review(crate::quality::Action::Inspect, w, cx),
            "review-filter" => self.ui.quality_filter = arg.into(),
            "clear-image" => self.ui.image = None,
            "cancel-edit" => self.editing = None,
            "transcribe" if idle => {
                self.editing = Some(i);
                self.click("repair", w, cx);
            }
            "retry" | "retry-failed" => {
                if self.can_ask() {
                    let mut question = self.question_state(cx);
                    let mut consume = false;
                    if key == "retry-failed" {
                        let Some(failed) = self.ui.failed_questions.get(i) else {
                            return Ok(true);
                        };
                        question.text.clone_from(&failed.text);
                        question.image.clone_from(&failed.image);
                        question.reply = failed.reply;
                        question.request_id.clone_from(&failed.request_id);
                    } else {
                        let Some(q) = self.questions.get(i).filter(|q| q.answer.is_none()) else {
                            return Ok(true);
                        };
                        question.text.clone_from(&q.question);
                        question.reply = q.reply_to;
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
                    self.request_with("ask", Some(question), w, cx)?;
                    if consume {
                        self.ui.image = None;
                    }
                }
            }
            "forget" if i < self.ui.learned.len() => {
                let (field, value) = self.ui.learned.remove(i);
                let mut terms = actions::entries(&self.get(field, cx));
                terms.retain(|v| v != &value);
                self.ui.ignored.push(value);
                self.set(field, terms.join(", "), w, cx);
                self.apply(cx)?;
            }
            "ignore" => {
                if let Some(v) = self.suggestions.get(i) {
                    self.ui
                        .ignored
                        .push(v["value"].as_str().unwrap_or_default().into());
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
