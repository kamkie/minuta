//! Native Minuta window. Backend work stays on Tokio, all view mutations stay on GPUI.
mod actions;
mod agent;
mod agent_tools;
mod assistant;
mod astra_review;
mod billing;
mod board;
mod chat_account;
mod citations;
mod conversation;
mod delta;
mod devices;
mod documents;
mod drafts;
mod hints;
mod live_notes;
mod meeting;
mod merge;
mod metrics;
mod opportunities;
mod panels;
mod preferences;
mod profiles;
use profiles::Mode;
mod questions;
mod reinterpret;
mod resources;
mod review;
mod saved;
mod settings;
mod status;
mod talk;
mod tasks;
#[cfg(test)]
mod tests;
mod topics;
use opportunities::Stage;
mod view;
mod workspace;
use actions::{Flag, UiAction as A};
use live_notes::NotesSection;
use resources::{prompt, t};
use workspace::*;

use crate::{
    App as Backend,
    i18n::tr,
    live,
    store::{self, Result},
};
use assistant::Hint;
use gpui_kit::{
    assets::{Assets, IconName as Glyph},
    base::SelectableText,
    component::{
        ActiveTheme, Disableable, Selectable, Sizable, Theme, ThemeMode, WindowExt,
        button::{Button, ButtonVariants},
        input::{Input, InputState, Textarea, TextareaState},
        scroll::ScrollableElement,
    },
    prelude::*,
    *,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

const APP_ID: &str = "io.github.kamkie.minuta";

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    #[serde(skip)]
    temporary: bool,
    #[cfg(test)]
    #[serde(skip)]
    slow_disk: Duration,
    light: Option<bool>,
    polish: bool,
    teams: bool,
    voice_commands: bool,
    voices: bool,
    echo_suppression: bool,
    adaptive: bool,
    mic_boost: bool,
    noise_reduction: live::NoiseReduction,
    polish_context: bool,
    account: String,
    #[serde(rename = "ids", skip_serializing_if = "Vec::is_empty")]
    legacy_ids: Vec<String>,
    audio: devices::Priorities,
    fields: BTreeMap<String, String>,
    glossary: BTreeMap<String, String>,
    cadence: String,
    compact_at: u64,
    automatic: bool,
    auto_notes: bool,
    final_notes: bool,
    listen: bool,
    analysis: bool,
    metrics: bool,
    use_qa: bool,
    auto_repair: bool,
    astra_live_delta: bool,
    // Astra Agent. Older builds ignore these and read its mode as After Stop.
    agent_context_dir: Option<PathBuf>,
    agent_web_search: crate::quality::WebSearch,
    agent_audio: agent::AgentAudio,
    agent_fast: bool,
    agent_persist: bool,
    astra_after_stop: BTreeMap<String, bool>,
    astra_codex: std::collections::BTreeSet<String>,
    astra_rolling: std::collections::BTreeSet<String>,
    panel_width: f32,
    hint_share: f32,
    lang_mode: String,
    term_mode: String,
    catalog: BTreeMap<String, BTreeMap<String, String>>,
    profiles: BTreeMap<String, BTreeMap<String, String>>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            temporary: false,
            #[cfg(test)]
            slow_disk: Duration::ZERO,
            light: None,
            polish: false,
            teams: true,
            voice_commands: false,
            voices: false,
            echo_suppression: true,
            adaptive: true,
            mic_boost: false,
            noise_reduction: live::NoiseReduction::Off,
            polish_context: true,
            account: String::new(),
            legacy_ids: vec![],
            audio: Default::default(),
            fields: BTreeMap::new(),
            glossary: BTreeMap::new(),
            cadence: "fast".into(),
            compact_at: crate::pricing::LONG_CONTEXT_INPUT,
            automatic: true,
            auto_notes: true,
            final_notes: true,
            listen: true,
            analysis: true,
            metrics: false,
            use_qa: true,
            auto_repair: true,
            astra_live_delta: false,
            agent_context_dir: None,
            agent_web_search: Default::default(),
            agent_audio: Default::default(),
            agent_fast: false,
            agent_persist: true,
            astra_after_stop: BTreeMap::new(),
            astra_codex: Default::default(),
            astra_rolling: Default::default(),
            panel_width: 0.,
            hint_share: 0.55,
            lang_mode: "auto".into(),
            term_mode: "auto".into(),
            catalog: Default::default(),
            profiles: Default::default(),
        }
    }
}
const SETTINGS: &[(&str, &str)] = &[
    ("speech", "gpt-live-transcribe"),
    ("languages", "pl, en"),
    ("delay", "minimal"),
    ("ask_model", ""),
    ("hint_model", ""),
    ("memory_model", ""),
    ("final_model", ""),
    ("hint_prompt", ""),
    ("ask_prompt", ""),
    ("summary_prompt", ""),
    ("final_prompt", ""),
];
impl Preferences {
    fn path(root: &Path) -> PathBuf {
        root.parent().unwrap_or(root).join("desktop.json")
    }
    fn load(root: &Path) -> Result<Self> {
        match fs::read(Self::path(root)) {
            Ok(data) => serde_json::from_slice(&data).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.to_string()),
        }
    }
    fn recover(root: &Path) -> (Self, String) {
        match Self::load(root) {
            Ok(settings) => (settings, String::new()),
            Err(e) => {
                // Keep the original bytes until an independent backup is complete.
                let path = Self::path(root);
                let backup = path.with_extension(format!(
                    "{}.bak",
                    chrono::Local::now().format("%Y%m%d%H%M%S%3f")
                ));
                let result = (|| -> std::io::Result<()> {
                    let mut original = fs::File::open(&path)?;
                    let mut copy = fs::File::create_new(&backup)?;
                    std::io::copy(&mut original, &mut copy)?;
                    copy.sync_all()
                })();
                match result {
                    Ok(()) => (
                        Self::default(),
                        format!("{e} · {} {}", tr("Backup", "Kopia"), backup.display()),
                    ),
                    Err(reason) => (
                        Self {
                            temporary: true,
                            ..Self::default()
                        },
                        format!(
                            "{} · {e} · {reason}",
                            tr("Temporary settings", "Ustawienia tymczasowe")
                        ),
                    ),
                }
            }
        }
    }
    fn save(&self, root: &Path) -> Result<()> {
        #[cfg(test)]
        std::thread::sleep(self.slow_disk);
        if self.temporary {
            return Ok(());
        }
        store::replace(
            &Self::path(root),
            serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?,
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Setup,
    Audio,
    Language,
    Ask,
    Topics,
    Models,
    Prompts,
    Costs,
    Tools,
    Keys,
    Update,
    History,
    Locale,
    Merge,
}

struct Reply {
    receiver: mpsc::Receiver<String>,
    output: String,
    started: Instant,
}
impl Reply {
    fn new(receiver: mpsc::Receiver<String>) -> Self {
        Self {
            receiver,
            output: String::new(),
            started: Instant::now(),
        }
    }
    fn drain(&mut self, mode: &str) -> bool {
        let mut changed = false;
        for chunk in self.receiver.try_iter() {
            changed = true;
            if mode == "final" {
                self.output.clear();
            }
            self.output.push_str(&chunk);
        }
        changed
    }
}

/// The meeting list on screen. An empty list means something only once read.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Library {
    #[default]
    Loading,
    Ready,
    Failed,
}

struct Desktop {
    backend: Arc<Backend>,
    runtime: tokio::runtime::Handle,
    prefs: Preferences,
    fields: BTreeMap<&'static str, Entity<InputState>>,
    areas: BTreeMap<&'static str, Entity<TextareaState>>,
    history: Vec<store::Meeting>,
    library: Library,
    // Only the latest request may replace the list.
    history_request: u64,
    devices: devices::DeviceWatch,
    accounts: Value,
    id: Option<String>,
    recording: bool,
    paused: bool,
    busy: Option<&'static str>,
    pending: usize,
    page: Page,
    ui: Workspace,
    focus: FocusHandle,
    sidebar: bool,
    message: String,
    meter: Value,
    meter_width: [f32; 2],
    peaks: metrics::Peaks,
    gauges: Entity<metrics::Gauges>,
    slots: metrics::Slots,
    #[cfg(test)]
    drawn: usize,
    last_signal: [u64; 2],
    sampling: bool,
    generation: u64,
    turns: Arc<Vec<store::TranscriptTurn>>,
    overlaps: std::rc::Rc<Vec<Option<(u64, u64)>>>,
    transcript: String,
    lines: std::rc::Rc<Vec<String>>,
    list: ListState,
    summary: String,
    questions: Vec<store::Question>,
    reply: Option<usize>,
    topics: store::MeetingTopics,
    topic_error: Option<String>,
    hints: Vec<Hint>,
    hover: bool,
    last_tick: Instant,
    last_analysis: String,
    suggestions: Vec<Value>,
    editing: Option<usize>,
    speaker_target: Option<(usize, String)>,
    review: Value,
    streams: BTreeMap<&'static str, Reply>,
    session: MeetingSession,
    provider: String,
    models: BTreeMap<String, &'static str>,
    prices: Value,
    spending: Vec<Value>,
    probe: Option<Value>,
    update: Value,
    end_after: bool,
    progress: Option<mpsc::Receiver<(usize, usize)>>,
}

/// The window and the gauges over it. A level or a second on the clock draws
/// the gauges again and reuses the last frame of everything else.
struct Shell {
    desktop: Entity<Desktop>,
    gauges: Entity<metrics::Gauges>,
}

impl Shell {
    fn new(desktop: Entity<Desktop>, cx: &App) -> Self {
        let gauges = desktop.read(cx).gauges.clone();
        Self { desktop, gauges }
    }
}

impl Render for Shell {
    fn render(&mut self, w: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let shell = div().relative().size_full();
        if w.is_a11y_active() {
            // GPUI drops reused views from the accessibility tree. The window
            // then draws its gauges itself, in reading order.
            return shell.child(self.desktop.clone());
        }
        shell
            .child(
                self.desktop
                    .clone()
                    .cached(StyleRefinement::default().size_full()),
            )
            .child(self.gauges.clone())
    }
}

fn backend(root: PathBuf) -> Result<Arc<Backend>> {
    let launched = Instant::now();
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    crate::catalog::load(&root);
    crate::diagnostics::timing(&root, "startup_setup", launched, None);
    Ok(Arc::new(Backend {
        preload: Default::default(),
        cohere: Default::default(),
        root,
        launched,
        echo: crate::audio::echo_control(true),
        probe: Default::default(),
        recording: Default::default(),
        processing: Default::default(),
        billing: Default::default(),
        question: Default::default(),
    }))
}

fn placeholder(name: &str) -> &'static str {
    t(match name {
        "manual" => "Your notes will be saved locally with this meeting.",
        "question" => "Ask about the meeting or paste an image…",
        "goal" => "What do you want to achieve? What’s your role?",

        "language_search" => "Search for a language, e.g. German or de",
        "term_filter" => "Search vocabulary…",
        "term_input" => "New terms, e.g. Argo CD",
        "topic" => "What would you like to follow up on?",
        "context" => "Topic, projects, names…",
        "hint_filter" => "Search hints",
        "pair" => "Detect from Teams",
        _ => "",
    })
}

impl Desktop {
    fn refresh_placeholders(&self, w: &mut Window, cx: &mut Context<Self>) {
        for (&key, editor) in &self.fields {
            editor.update(cx, |field, cx| {
                field.set_placeholder(placeholder(key), w, cx)
            });
        }
        for (&key, editor) in &self.areas {
            editor.update(cx, |field, cx| {
                field.set_placeholder(placeholder(key), w, cx)
            });
        }
    }

    fn apply_theme(&self, w: &mut Window, cx: &mut App) {
        match self.prefs.light {
            None => Theme::sync_system_appearance(Some(w), cx),
            Some(light) => Theme::change(
                if light {
                    ThemeMode::Light
                } else {
                    ThemeMode::Dark
                },
                Some(w),
                cx,
            ),
        }
        Theme::update(cx, |theme| {
            let dark = theme.is_dark();
            let c = &mut theme.colors;
            if dark {
                c.background = rgb(0x141b25).into();
                c.sidebar = rgb(0x192331).into();
                c.popover = rgb(0x202c3b).into();
                c.muted = rgb(0x253243).into();
                c.secondary = rgb(0x2b3a4d).into();
                c.border = rgb(0x394b60).into();
                c.accent = rgb(0x30475d).into();
                c.secondary_active = c.accent;
                c.secondary_hover = c.secondary;
                c.input = c.border;
                c.button = c.secondary;
                c.button_secondary = c.secondary;
                c.button_hover = c.accent;
                c.button_secondary_hover = c.accent;
                c.button_active = c.accent;
                c.button_secondary_active = c.accent;
                c.foreground = rgb(0xe7edf5).into();
                c.muted_foreground = rgb(0xabbcd0).into();
            } else {
                c.secondary_active = rgb(0xdceafb).into();
                // Speaker names use this green as text on white.
                c.success = rgb(0x15803d).into();
            }
            c.primary = rgb(if dark { 0x88c8ec } else { 0x1556db }).into();
            c.tab_bar = c.background;
            c.tab_active = c.popover;
            c.tab_foreground = c.muted_foreground;
            c.tab_active_foreground = c.primary;
            c.primary_foreground = c.background;
            c.primary_hover = c.primary.opacity(0.86);
            c.button_primary = if dark {
                rgb(0x36688b).into()
            } else {
                c.primary
            };
            c.button_primary_foreground = if dark {
                c.foreground
            } else {
                c.primary_foreground
            };
            c.button_primary_hover = if dark {
                rgb(0x42789c).into()
            } else {
                c.primary_hover
            };
            c.button_primary_active = c.button_primary;
        });
    }

    fn new(
        backend: Arc<Backend>,
        runtime: tokio::runtime::Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (mut prefs, message) = Preferences::recover(&backend.root);
        // Existing accounts keep their selected engines. A fresh portable setup
        // with the runtime installed starts in the on-device mode.
        if !Preferences::path(&backend.root).exists() && crate::cohere::check().is_ok() {
            prefs
                .profiles
                .entry(prefs.account.clone())
                .or_default()
                .insert("meeting_mode".into(), "device".into());
            prefs.analysis = false;
        }
        backend
            .echo
            .store(prefs.echo_suppression, std::sync::atomic::Ordering::Relaxed);
        crate::i18n::set_ui_language(if prefs.polish { "pl" } else { "en" });
        let mut fields = BTreeMap::new();
        let mut areas = BTreeMap::new();
        let editors = [
            "title",
            "context",
            "manual",
            "goal",
            "goal_suggestion",
            "pair",
            "question",
            "words",
            "topic",
            "speaker",
            "edit",
            "phrase",
            "language_search",
            "term_filter",
            "term_input",
            "title_edit",
            "hint_filter",
            "model_search",
            "gemini_key",
            "claude_key",
            "openai_key",
        ];
        for (name, default) in SETTINGS.iter().copied().chain(editors.map(|key| (key, ""))) {
            let value = if name == "words" {
                prefs.glossary.get(&prefs.account)
            } else {
                prefs.fields.get(name)
            }
            .cloned()
            .unwrap_or_else(|| {
                if name.ends_with("_prompt") {
                    prompt(name)
                } else {
                    default
                }
                .into()
            });
            if name.ends_with("_prompt")
                || matches!(
                    name,
                    "goal"
                        | "goal_suggestion"
                        | "manual"
                        | "context"
                        | "words"
                        | "edit"
                        | "question"
                )
            {
                areas.insert(
                    name,
                    cx.new(|cx| {
                        TextareaState::new(window, cx)
                            .placeholder(placeholder(name))
                            .rows(match name {
                                "manual" => 3,
                                "question" => 2,
                                _ => 4,
                            })
                            .default_value(value)
                    }),
                );
            } else {
                fields.insert(
                    name,
                    cx.new(|cx| {
                        InputState::new(window, cx)
                            .masked(name.ends_with("_key"))
                            .placeholder(placeholder(name))
                            .default_value(value)
                    }),
                );
            }
        }
        // The final row holds the evolving partial transcript, even before the first turn.
        let list = ListState::new(1, ListAlignment::Top, px(160.));
        list.set_follow_mode(FollowMode::Tail);
        let slots = metrics::Slots::default();
        let mut v = Self {
            backend,
            runtime,
            prefs,
            fields,
            areas,
            history: vec![],
            library: Library::Loading,
            history_request: 0,
            devices: Default::default(),
            accounts: Value::Null,
            id: None,
            recording: false,
            paused: false,
            busy: None,
            pending: 0,
            page: Page::Setup,
            ui: Workspace {
                tool_share: 0.5,
                prompt: "hint".into(),
                ..Default::default()
            },
            focus: cx.focus_handle(),
            sidebar: true,
            message,
            meter: json!({}),
            meter_width: [0.; 2],
            peaks: [[0.; metrics::SAMPLES]; 2],
            gauges: metrics::Gauges::new(&slots, cx),
            slots,
            #[cfg(test)]
            drawn: 0,
            last_signal: [0; 2],
            sampling: false,
            generation: 0,
            turns: Default::default(),
            overlaps: Default::default(),
            transcript: String::new(),
            lines: Default::default(),
            list,
            summary: String::new(),
            questions: vec![],
            reply: None,
            topics: Default::default(),
            topic_error: None,
            hints: vec![],
            hover: false,
            last_tick: Instant::now(),
            last_analysis: String::new(),
            suggestions: vec![],
            editing: None,
            speaker_target: None,
            review: Value::Null,
            streams: Default::default(),
            session: Default::default(),
            provider: "all".into(),
            models: BTreeMap::new(),
            prices: Value::Null,
            spending: vec![],
            probe: None,
            update: Value::Null,
            end_after: false,
            progress: None,
        };
        v.apply_theme(window, cx);
        cx.observe_window_activation(window, |v, w, cx| {
            if !w.is_window_active() && v.session.talk.as_ref().is_some_and(|t| t.holding) {
                v.end_talk(true, cx);
            }
        })
        .detach();
        cx.observe_window_appearance(window, |v, w, cx| v.apply_theme(w, cx))
            .detach();
        window.focus(&v.focus, cx);
        // The window is reused between frames unless it is notified.
        for field in v.fields.values() {
            cx.observe(field, |_, _, cx| cx.notify()).detach();
        }
        for area in v.areas.values() {
            cx.observe(area, |_, _, cx| cx.notify()).detach();
        }
        cx.subscribe(
            &v.areas["manual"],
            |v, _, event: &gpui_kit::component::input::InputEvent, cx| {
                if matches!(event, gpui_kit::component::input::InputEvent::Change)
                    && !v.recording
                    && v.session.tab == Tab::Personal
                    && v.session.saved_manual.is_some()
                {
                    v.session.manual_due = Some(Instant::now() + Duration::from_millis(650));
                    cx.notify();
                }
            },
        )
        .detach();
        v.refresh(window, cx);
        v.refresh_sources(window, cx);
        if !cfg!(test) {
            v.click(A::Check, window, cx);
        }
        cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(125))
                    .await;
                if view.update_in(cx, |v, w, cx| v.tick(w, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        v
    }

    fn get(&self, key: &str, cx: &App) -> String {
        if key == "speech"
            && let Some(speech) = self.mode().speech()
        {
            return speech.into();
        }
        self.saved_field(key, cx)
    }
    fn saved_field(&self, key: &str, cx: &App) -> String {
        if let Some(editor) = self.areas.get(key) {
            editor.read(cx).value().to_string()
        } else {
            self.fields[key].read(cx).value().to_string()
        }
    }
    fn set(&self, key: &str, value: impl Into<String>, w: &mut Window, cx: &mut Context<Self>) {
        let s = value.into();
        if let Some(editor) = self.areas.get(key) {
            editor.update(cx, |e, cx| e.set_value(s, w, cx))
        } else {
            self.fields[key].update(cx, |e, cx| e.set_value(s, w, cx))
        }
    }

    fn task<T, F>(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        run: impl FnOnce(Arc<Backend>) -> F,
        finish: impl FnOnce(&mut Self, Result<T>, &mut Window, &mut Context<Self>) + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        self.quiet_task(w, cx, run, |v, outcome, w, cx| {
            finish(v, outcome, w, cx);
            cx.notify();
        });
    }

    /// Like `task`, but `finish` decides whether the window is drawn again.
    fn quiet_task<T, F>(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        run: impl FnOnce(Arc<Backend>) -> F,
        finish: impl FnOnce(&mut Self, Result<T>, &mut Window, &mut Context<Self>) + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        self.pending += 1;
        let job = self.runtime.spawn(run(self.backend.clone()));
        cx.spawn_in(w, async move |view, cx| {
            let outcome = job.await.map_err(|e| e.to_string()).and_then(|v| v);
            let _ = view.update_in(cx, |v, w, cx| {
                v.pending -= 1;
                if let Err(e) = &outcome {
                    v.message = e.clone();
                    cx.notify();
                }
                finish(v, outcome, w, cx);
            });
        })
        .detach();
    }

    fn cohere_speakers(&self, cx: &App) -> bool {
        self.accounts["nemotron_timed"] == true
            && self.get("speech", cx).trim() == crate::cohere::ID
    }

    fn preload_speakers(&self, cx: &App) {
        let speech = self.get("speech", cx);
        if self.recording
            || self.busy.is_some()
            || !self.prefs.audio[1].enabled
            || !self.prefs.voices
            || self.accounts["nemotron"] != true
            || speech.trim().starts_with("gemini")
            || speech.trim() == crate::cohere::ID
        {
            return;
        }
        let languages = actions::entries(&self.get("languages", cx).to_lowercase());
        if languages.is_empty() || languages.iter().any(|s| matches!(s.as_str(), "en" | "pl")) {
            *self.backend.preload.lock().unwrap() =
                Some(crate::voices::Preload::schedule(&self.runtime, languages));
        }
    }

    fn refresh_history(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.history_request += 1;
        let request = self.history_request;
        self.task(
            w,
            cx,
            |b| async move {
                tokio::task::spawn_blocking(move || crate::history(&b))
                    .await
                    .map_err(|e| e.to_string())
            },
            move |v, r, _, _| v.show_history(request, r.flatten()),
        );
    }

    fn show_history(&mut self, request: u64, result: Result<Vec<store::Meeting>>) {
        if request != self.history_request {
            return;
        }
        match result {
            Ok(meetings) => {
                self.history = meetings;
                self.library = Library::Ready;
            }
            Err(e) => {
                // Keep the last list that could be read.
                if self.library == Library::Loading {
                    self.library = Library::Failed;
                }
                self.message = e;
            }
        }
    }

    // Recording needs devices and accounts. The meeting list arrives on its own.
    fn refresh(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.refresh_history(w, cx);
        self.task(
            w,
            cx,
            |b| async move {
                let other = b.clone();
                let (devices, accounts) = tokio::join!(
                    tokio::task::spawn_blocking(move || crate::devices(&b)),
                    tokio::task::spawn_blocking(move || crate::accounts(&other)),
                );
                Ok((
                    devices.map_err(|e| e.to_string())?,
                    accounts.map_err(|e| e.to_string())?,
                ))
            },
            |v, r, w, cx| {
                if let Ok((devices, accounts)) = r {
                    let initial = v.accounts.is_null();
                    v.inventory(devices);
                    v.accounts = accounts;
                    if initial {
                        crate::startup(&v.backend, "startup_ready");
                        let configured = ["personal", "work"]
                            .into_iter()
                            .filter(|key| {
                                v.accounts["chatgpt"][*key]["allowed"] == true
                                    || v.accounts[*key].as_array().is_some_and(|values| {
                                        values
                                            .iter()
                                            .any(|x| x.as_str().is_some_and(|v| !v.is_empty()))
                                    })
                            })
                            .collect::<Vec<_>>();
                        if !cfg!(test)
                            && v.prefs.account.is_empty()
                            && !crate::cohere::local(&v.get("speech", cx))
                            && let [account] = configured.as_slice()
                            && let Err(error) = v.set_profile(account, w, cx)
                        {
                            v.message = error;
                        }
                        v.cached_models(cx);
                        let view = cx.entity().downgrade();
                        w.on_next_frame(move |_, cx| {
                            let _ = view.update(cx, |v, cx| v.preload_speakers(cx));
                        });
                    }
                    if !cfg!(test) && v.ui.catalog_checked.is_none() {
                        v.sync_models(w, cx);
                    }
                }
            },
        );
    }

    fn can_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.recording || self.working() {
            self.ui.blocked_close = true;
            cx.notify();
            return false;
        }
        if let Err(e) = self.save_personal(cx) {
            self.session.tab = Tab::Personal;
            self.ui.zoom = false;
            self.message = e;
            cx.notify();
            return false;
        }
        if let Err(e) = self.persist(cx).and_then(|_| {
            if self.id.is_some() && self.topic_error.is_none() {
                self.save_topics(cx)
            } else {
                Ok(())
            }
        }) {
            self.message = e;
            cx.notify();
            return false;
        }
        true
    }
}

pub(super) fn run() {
    if let Err(error) = launch() {
        let text = windows::core::HSTRING::from(error);
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                None,
                &text,
                windows::core::w!("Minuta"),
                windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
            );
        }
    }
}

fn is_minuta_title(title: &str) -> bool {
    title
        .strip_prefix("Minuta ")
        .is_some_and(|version| semver::Version::parse(version).is_ok())
}

fn restore_running_window() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetWindowTextW, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    // The session mutex spans builds. Look for an existing GPUI window even
    // when its release, commit or dirty state differs from this executable.
    let class = windows::core::w!("Zed::Window");
    let mut other = std::ptr::null_mut();
    let mut title = [0; 256];
    unsafe {
        loop {
            other = FindWindowExW(
                std::ptr::null_mut(),
                other,
                class.as_ptr(),
                std::ptr::null(),
            );
            if other.is_null() {
                return;
            }
            let len = GetWindowTextW(other, title.as_mut_ptr(), title.len() as i32);
            if is_minuta_title(&String::from_utf16_lossy(&title[..len as usize])) {
                ShowWindow(other, SW_RESTORE);
                SetForegroundWindow(other);
                return;
            }
        }
    }
}

fn launch() -> Result<()> {
    use windows_sys::Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
        System::Threading::CreateMutexW,
    };
    // A replacement process must acquire the instance mutex only after its parent exits.
    if let Some(pid) = std::env::args_os().nth(1).and_then(|a| {
        a.to_str()?
            .strip_prefix("--updated-from=")?
            .parse::<u32>()
            .ok()
    }) {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        };
        unsafe {
            let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if !process.is_null() {
                WaitForSingleObject(process, 30000);
                CloseHandle(process);
            }
        }
    }
    let name: Vec<u16> = format!("{APP_ID}-sim\0").encode_utf16().collect();
    // Hold the per-session instance mutex until process exit.
    let mutex = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
    if mutex.is_null() {
        return Err(std::io::Error::last_os_error().to_string());
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        restore_running_window();
        return Ok(());
    }
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA")?)
        .join(APP_ID)
        .join("Spotkania");
    let app = backend(root)?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let runtime = rt.handle().clone();
    crate::startup(&app, "startup_runtime");
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        gpui_kit::init(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let bounds = Bounds::centered(None, size(px(1100.), px(820.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(760.), px(600.))),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |w, cx| {
            w.set_window_title(crate::WINDOW_TITLE);
            let view = cx.new(|cx| Desktop::new(app.clone(), runtime, w, cx));
            crate::startup(&app, "startup_window");
            // Runs once the window has drawn its first frame.
            w.on_next_frame(move |_, _| crate::startup(&app, "startup_first_frame"));
            let weak = view.downgrade();
            w.on_window_should_close(cx, move |_, cx| {
                weak.update(cx, |v, cx| v.can_close(cx)).unwrap_or(true)
            });
            cx.new(|cx| Shell::new(view, cx))
        })
        .detach_and_log_err(cx);
    });
    Ok(())
}
