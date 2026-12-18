//! Native Minuta window. Backend work stays on Tokio, all view mutations stay on GPUI.
mod actions;
mod assistant;
mod documents;
mod meeting;
mod migration;
mod panels;
mod settings;
#[cfg(test)]
mod tests;
mod view;
mod workspace;
use workspace::*;
include!(concat!(env!("OUT_DIR"), "/native_assets.rs"));
fn t(key: &'static str) -> &'static str {
    static PL: std::sync::LazyLock<BTreeMap<String, String>> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/pl.json"))).unwrap()
    });
    if crate::i18n::current() == crate::i18n::Language::Polish {
        PL.get(key).map_or(key, String::as_str)
    } else {
        key
    }
}
fn prompt(key: &str) -> &'static str {
    t(asset(match key {
        "ask_prompt" => "askEditor",
        "summary_prompt" => "summaryPrompt",
        "hint_prompt" => "hintPrompt",
        "final_prompt" => "finalPrompt",
        _ => "",
    }))
}

use crate::{
    App as Backend, State,
    i18n::tr,
    live,
    store::{self, Result},
};
use assistant::Hint;
use gpui_kit::{
    assets::AllAssets,
    base::{SelectableText, TextSelectionHandle},
    component::{
        Sizable, Theme, ThemeMode,
        input::{Input, InputState, Textarea, TextareaState},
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
type Devices = Vec<(String, String, bool)>;

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    #[serde(skip)]
    temporary: bool,
    light: bool,
    polish: bool,
    teams: bool,
    voices: bool,
    adaptive: bool,
    polish_context: bool,
    account: String,
    ids: Vec<String>,
    fields: BTreeMap<String, String>,
    glossary: BTreeMap<String, String>,
    automatic: bool,
    auto_notes: bool,
    final_notes: bool,
    listen: bool,
    imported: bool,
    analysis: bool,
    metrics: bool,
    use_qa: bool,
    auto_repair: bool,
    panel_width: f32,
    hint_share: f32,
    lang_mode: String,
    term_mode: String,
    catalog: BTreeMap<String, BTreeMap<String, String>>,
    shared_vocabulary: Option<(String, String)>,
    profiles: BTreeMap<String, BTreeMap<String, String>>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            temporary: false,
            light: false,
            polish: false,
            teams: true,
            voices: false,
            adaptive: true,
            polish_context: true,
            account: String::new(),
            ids: vec!["default-mic".into(), "default-output".into()],
            fields: BTreeMap::new(),
            glossary: BTreeMap::new(),
            automatic: true,
            auto_notes: true,
            final_notes: true,
            listen: true,
            imported: false,
            analysis: true,
            metrics: false,
            use_qa: true,
            auto_repair: true,
            panel_width: 0.,
            hint_share: 0.55,
            lang_mode: "auto".into(),
            term_mode: "auto".into(),
            catalog: Default::default(),
            shared_vocabulary: None,
            profiles: Default::default(),
        }
    }
}
const SETTINGS: &[(&str, &str)] = &[
    ("speech", "gpt-live-transcribe"),
    ("languages", "pl, en"),
    ("delay", "medium"),
    ("ask_model", "gpt-4.1-mini"),
    ("hint_model", "gpt-4.1-mini"),
    ("memory_model", "gpt-4.1-mini"),
    ("summary_model", "gpt-4.1-mini"),
    ("final_model", "gpt-4.1"),
    ("hint_seconds", "15"),
    ("summary_seconds", "180"),
    ("hint_prompt", ""),
    ("ask_prompt", ""),
    ("summary_prompt", ""),
    ("final_prompt", ""),
    ("memory_prompt", ""),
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
    Notes,
    Ask,
    Hints,
    Topics,
    Review,
    Models,
    Prompts,
    Costs,
    Tools,
    Keys,
    Update,
    History,
    Locale,
    Transcript,
    Speaker,
}

struct Desktop {
    backend: Arc<Backend>,
    runtime: tokio::runtime::Handle,
    prefs: Preferences,
    fields: BTreeMap<&'static str, Entity<InputState>>,
    areas: BTreeMap<&'static str, Entity<TextareaState>>,
    history: Vec<store::Meeting>,
    devices: Devices,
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
    peaks: [f32; 92],
    last_signal: [u64; 2],
    sampling: bool,
    transcript: String,
    lines: std::rc::Rc<Vec<String>>,
    list: ListState,
    selection: TextSelectionHandle,
    summary: String,
    questions: Vec<store::Question>,
    reply: Option<usize>,
    topics: store::MeetingTopics,
    topic_error: Option<String>,
    hints: Vec<Hint>,
    hover: bool,
    last_tick: Instant,
    last_hint: u64,
    last_summary: u64,
    last_analysis: String,
    suggestions: Vec<Value>,
    editing: Option<usize>,
    speaker_target: Option<(usize, String)>,
    review: Value,
    stream: Option<mpsc::Receiver<String>>,
    output: String,
    processing: Option<&'static str>,
    provider: String,
    models: BTreeMap<String, &'static str>,
    prices: Value,
    spending: Vec<Value>,
    probe: Option<Value>,
    update: Value,
    end_after: bool,
    progress: Option<mpsc::Receiver<(usize, usize)>>,
}

fn backend(root: PathBuf) -> Result<Arc<Backend>> {
    let launched = Instant::now();
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    crate::catalog::load(&root);
    crate::diagnostics::timing(&root, "startup_setup", launched, None);
    Ok(Arc::new(Backend {
        root,
        launched,
        probe: Default::default(),
        recording: Default::default(),
        processing: Default::default(),
        billing: Default::default(),
        question: Default::default(),
    }))
}

impl Desktop {
    fn new(
        backend: Arc<Backend>,
        runtime: tokio::runtime::Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (mut prefs, mut message) = Preferences::recover(&backend.root);
        if let Err(e) = prefs.import(&backend.root) {
            message = e;
        }
        crate::i18n::set_ui_language(if prefs.polish { "pl" } else { "en" });
        Theme::change(
            if prefs.light {
                ThemeMode::Light
            } else {
                ThemeMode::Dark
            },
            Some(window),
            cx,
        );
        let mut fields = BTreeMap::new();
        let mut areas = BTreeMap::new();
        for &(name, default) in SETTINGS.iter().chain(
            [
                ("title", ""),
                ("context", ""),
                ("manual", ""),
                ("goal", ""),
                ("pair", ""),
                ("question", ""),
                ("attachment", ""),
                ("words", ""),
                ("topic", ""),
                ("speaker", ""),
                ("edit", ""),
                ("stamp", ""),
                ("key", ""),
                ("phrase", ""),
                ("search", ""),
                ("language_search", ""),
                ("term_filter", ""),
                ("term_input", ""),
                ("title_edit", ""),
                ("hint_filter", ""),
                ("model_search", ""),
                ("gemini_key", ""),
                ("claude_key", ""),
                ("openai_key", ""),
                ("review_search", ""),
            ]
            .iter(),
        ) {
            let value = if name == "words" {
                prefs.glossary.get(&prefs.account)
            } else {
                prefs.fields.get(name)
            }
            .cloned()
            .unwrap_or_else(|| default.into());
            let value = if name.ends_with("_prompt") && !prefs.fields.contains_key(name) {
                prompt(name).to_string()
            } else {
                value
            };
            if name.ends_with("_prompt")
                || matches!(
                    name,
                    "goal" | "manual" | "context" | "words" | "edit" | "question"
                )
            {
                areas.insert(
                    name,
                    cx.new(|cx| {
                        TextareaState::new(window, cx)
                            .placeholder(t(match name {
                                "manual" => "Your notes will be saved locally with this meeting.",
                                "question" => "Ask about the meeting or paste an image…",
                                "goal" => "What do you want to achieve? What’s your role?",
                                _ => "",
                            }))
                            .rows(if name == "manual" {
                                8
                            } else if name == "question" {
                                2
                            } else {
                                4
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
                            .placeholder(t(match name {
                                "language_search" => "Search for a language, e.g. German or de",
                                "term_filter" => "Search vocabulary…",
                                "term_input" => "New terms, e.g. Argo CD",
                                "topic" => "What would you like to follow up on?",
                                "context" => "Topic, projects, names…",
                                "hint_filter" => "Search hints",
                                "pair" => "Detect from Teams",
                                _ => "",
                            }))
                            .default_value(value)
                    }),
                );
            }
        }
        // The final row holds the evolving partial transcript, even before the first turn.
        let list = ListState::new(1, ListAlignment::Top, px(160.));
        list.set_follow_mode(FollowMode::Tail);
        let mut v = Self {
            backend,
            runtime,
            prefs,
            fields,
            areas,
            history: vec![],
            devices: vec![],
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
            peaks: [0.; 92],
            last_signal: [0; 2],
            sampling: false,
            transcript: String::new(),
            lines: Default::default(),
            list,
            selection: TextSelectionHandle::new("", cx),
            summary: String::new(),
            questions: vec![],
            reply: None,
            topics: Default::default(),
            topic_error: None,
            hints: vec![],
            hover: false,
            last_tick: Instant::now(),
            last_hint: 0,
            last_summary: 0,
            last_analysis: String::new(),
            suggestions: vec![],
            editing: None,
            speaker_target: None,
            review: Value::Null,
            stream: None,
            output: String::new(),
            processing: None,
            provider: "all".into(),
            models: BTreeMap::new(),
            prices: Value::Null,
            spending: vec![],
            probe: None,
            update: Value::Null,
            end_after: false,
            progress: None,
        };
        window.focus(&v.focus, cx);
        for name in [
            "title",
            "term_input",
            "term_filter",
            "language_search",
            "model_search",
            "hint_filter",
            "title_edit",
            "review_search",
            "speech",
            "languages",
        ] {
            cx.observe(&v.fields[name], |_, _, cx| cx.notify()).detach();
        }
        v.refresh(window, cx);
        if !cfg!(test) {
            v.click("check", window, cx);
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
        self.pending += 1;
        let job = self.runtime.spawn(run(self.backend.clone()));
        cx.spawn_in(w, async move |view, cx| {
            let outcome = job.await.map_err(|e| e.to_string()).and_then(|v| v);
            let _ = view.update_in(cx, |v, w, cx| {
                v.pending -= 1;
                if let Err(e) = &outcome {
                    v.message = e.clone();
                }
                finish(v, outcome, w, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.task(
            w,
            cx,
            |b| async move {
                let devices = crate::devices(State(&b));
                let accounts = crate::accounts(State(&b));
                let meetings = crate::history(State(&b));
                crate::startup_ready(State(&b));
                Ok((devices, accounts, meetings))
            },
            |v, r, w, cx| {
                if let Ok((devices, accounts, meetings)) = r {
                    let initial = v.accounts.is_null();
                    v.devices = devices;
                    v.accounts = accounts;
                    if initial {
                        let configured = ["personal", "work"]
                            .into_iter()
                            .filter(|key| {
                                v.accounts[*key].as_array().is_some_and(|values| {
                                    values
                                        .iter()
                                        .any(|x| x.as_str().is_some_and(|v| !v.is_empty()))
                                })
                            })
                            .collect::<Vec<_>>();
                        if !cfg!(test)
                            && v.prefs.account.is_empty()
                            && v.get("speech", cx) != "whisper"
                            && let [account] = configured.as_slice()
                            && let Err(error) = v.set_profile(account, w, cx)
                        {
                            v.message = error;
                        }
                        v.cached_models(cx);
                    }
                    if !cfg!(test) && v.ui.catalog_checked.is_none() {
                        v.sync_models(w, cx);
                    }
                    match meetings {
                        Ok(h) => v.history = h,
                        Err(e) => v.message = e,
                    }
                }
            },
        );
    }

    fn can_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.recording || self.busy.is_some() || self.processing.is_some() || self.ui.finishing {
            self.message = tr(
                "Stop recording and wait for saving to finish.",
                "Zatrzymaj nagrywanie i poczekaj na zapis.",
            )
            .into();
            cx.notify();
            return false;
        }
        if let Err(e) = self.persist(cx) {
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

fn launch() -> Result<()> {
    use windows_sys::Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
        System::Threading::CreateMutexW,
        UI::WindowsAndMessaging::{FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow},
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
    // Same per-session identity as the webview edition, held until process exit.
    let mutex = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
    if mutex.is_null() {
        return Err(std::io::Error::last_os_error().to_string());
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        let title: Vec<u16> = format!("Minuta {}\0", env!("CARGO_PKG_VERSION"))
            .encode_utf16()
            .collect();
        unsafe {
            let other = FindWindowW(std::ptr::null(), title.as_ptr());
            if !other.is_null() {
                ShowWindow(other, SW_RESTORE);
                SetForegroundWindow(other);
            }
        }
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
    gpui_kit::application()
        .with_assets(AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let bounds = Bounds::centered(None, size(px(1100.), px(820.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(760.), px(600.))),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |w, cx| {
                w.set_window_title(&format!("Minuta {}", env!("CARGO_PKG_VERSION")));
                let view = cx.new(|cx| Desktop::new(app, runtime, w, cx));
                let weak = view.downgrade();
                w.on_window_should_close(cx, move |_, cx| {
                    weak.update(cx, |v, cx| v.can_close(cx)).unwrap_or(true)
                });
                view
            })
            .detach_and_log_err(cx);
        });
    Ok(())
}
