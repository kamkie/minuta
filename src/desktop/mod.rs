//! Native Minuta window. Backend work stays on Tokio, all view mutations stay on GPUI.
mod actions;
mod assistant;
#[cfg(test)]
mod tests;
mod view;

use crate::{
    App as Backend, State,
    i18n::tr,
    live,
    store::{self, Result},
};
use assistant::Hint;
use gpui_kit::{
    assets::{AllAssets, IconName as Glyph},
    base::{SelectableText, TextSelectionHandle},
    component::{
        Icon, Sizable, Theme, ThemeMode,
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
    learn_words: bool,
    learn_languages: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            temporary: false,
            light: false,
            polish: true,
            teams: false,
            voices: false,
            adaptive: true,
            polish_context: false,
            account: "personal".into(),
            ids: vec!["default-mic".into(), "default-output".into()],
            fields: BTreeMap::new(),
            glossary: BTreeMap::new(),
            automatic: false,
            auto_notes: false,
            final_notes: false,
            listen: true,
            learn_words: false,
            learn_languages: false,
        }
    }
}
const SETTINGS: &[(&str, &str)] = &[
    ("speech", "whisper"),
    ("languages", "pl"),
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
    sidebar: bool,
    message: String,
    meter: Value,
    peaks: [f32; 72],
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
        let (prefs, message) = Preferences::recover(&backend.root);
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
            if name.ends_with("_prompt")
                || matches!(name, "manual" | "context" | "words" | "edit" | "question")
            {
                areas.insert(
                    name,
                    cx.new(|cx| {
                        TextareaState::new(window, cx)
                            .rows(if name == "manual" { 6 } else { 3 })
                            .default_value(value)
                    }),
                );
            } else {
                fields.insert(
                    name,
                    cx.new(|cx| {
                        InputState::new(window, cx)
                            .masked(name == "key")
                            .default_value(value)
                    }),
                );
            }
        }
        let list = ListState::new(0, ListAlignment::Top, px(160.));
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
            sidebar: true,
            message,
            meter: json!({}),
            peaks: [0.; 72],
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
            provider: "openai".into(),
            models: BTreeMap::new(),
            prices: Value::Null,
            spending: vec![],
            probe: None,
            update: Value::Null,
            end_after: false,
            progress: None,
        };
        for name in ["title", "search", "speech", "languages"] {
            cx.observe(&v.fields[name], |_, _, cx| cx.notify()).detach();
        }
        v.refresh(window, cx);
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
            |v, r, _, _| {
                if let Ok((devices, accounts, meetings)) = r {
                    v.devices = devices;
                    v.accounts = accounts;
                    match meetings {
                        Ok(h) => v.history = h,
                        Err(e) => v.message = e,
                    }
                }
            },
        );
    }

    fn can_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.recording || self.busy.is_some() || self.processing.is_some() {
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
            let bounds = Bounds::centered(None, size(px(1180.), px(820.)), cx);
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
