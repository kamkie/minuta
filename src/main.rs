#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod costs;
mod credentials;
mod discovery;
mod gemini;
mod live;
mod notes;
mod pricing;
mod speakers;
mod store;
mod teams;
mod whisper;

use audio::Recorder;
use std::{fs, path::PathBuf, process::Command, sync::Mutex};
use store::{Document, Meeting, Result};
use tauri::{Manager, State};

struct App {
    root: PathBuf,
    probe: Mutex<Option<teams::Watcher>>,
    recording: Mutex<Option<Session>>,
    processing: Mutex<bool>,
    billing: Mutex<Option<(String, costs::Report)>>,
    question: tokio::sync::Mutex<()>,
}

#[tauri::command]
fn teams_test(app: State<App>, action: String, phrase: String) -> Result<serde_json::Value> {
    let mut probe = app.probe.lock().unwrap();
    match action.as_str() {
        "stop" => {
            *probe = None;
            return Ok(serde_json::Value::Null);
        }
        "start" => {
            if app.recording.lock().unwrap().is_some() || *app.processing.lock().unwrap() {
                return Err("Najpierw zakończ nagranie.".into());
            }
            *probe = Some(teams::watch());
        }
        "poll" => {}
        _ => return Err("Nieznany tryb testu.".into()),
    }
    let watcher = probe.as_ref().ok_or("Test zakończony.")?;
    let mut data = watcher.diagnostics();
    if !phrase.trim().is_empty() {
        let rows = watcher.snapshot();
        data["matched"] = serde_json::json!(speakers::by_text(&rows, &phrase));
    }
    Ok(data)
}

#[tauri::command]
fn devices() -> Vec<(String, String, bool)> {
    audio::devices()
}

#[tauri::command]
fn history(app: State<App>) -> Result<Vec<Meeting>> {
    store::list(&app.root)
}

#[tauri::command]
fn spending(app: State<App>) -> Result<Vec<serde_json::Value>> {
    Ok(store::list(&app.root)?
        .into_iter()
        .map(|m| {
            let report = costs::Report::load(&app.root.join(&m.id));
            serde_json::json!({"id":m.id,"title":m.title,"duration":m.duration,"costs":report})
        })
        .collect())
}

#[derive(serde::Serialize)]
struct SavedMeeting {
    #[serde(flatten)]
    document: Document,
    questions: Vec<store::Question>,
    questions_error: Option<String>,
}

#[tauri::command]
fn open_meeting(app: State<App>, id: String) -> Result<SavedMeeting> {
    let dir = store::folder(&app.root, &id)?;
    let (questions, questions_error) = match store::questions(&dir) {
        Ok(items) => (items, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    Ok(SavedMeeting {
        document: store::document(&dir)?,
        questions,
        questions_error,
    })
}

#[tauri::command]
fn show_files(app: State<App>, id: Option<String>) -> Result<()> {
    let path = match id {
        Some(id) => store::folder(&app.root, &id)?,
        None => app.root.clone(),
    };
    Command::new("explorer.exe")
        .arg(path)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

struct Session {
    settings: tokio::sync::watch::Sender<live::Settings>,
    additions: tokio::sync::mpsc::UnboundedSender<live::Lanes>,
    connected: [bool; 2],
    recorder: Recorder,
    meeting: Meeting,
    feed: live::Feed,
    worker: tokio::task::JoinHandle<()>,
}

#[tauri::command]
fn accounts() -> serde_json::Value {
    let status = |account: &str| {
        ["openai", "gemini", "claude"].map(|p| {
            if credentials::load(p, account).ok().flatten().is_some() {
                "Windows"
            } else if live::provider_key(p, account).is_ok() {
                "ENV"
            } else {
                ""
            }
        })
    };
    serde_json::json!({"personal":status("personal"),"work":status("work"),"whisper":whisper::check().is_ok()})
}

fn groups(ids: &[String]) -> Result<[bool; 2]> {
    let devices = audio::devices();
    let mut enabled = [false; 2];
    for id in ids {
        let (_, _, mic) = devices
            .iter()
            .find(|d| d.0 == *id)
            .ok_or("Urządzenie odłączone. Odśwież listę.")?;
        enabled[usize::from(!mic)] = true;
    }
    if ids.is_empty() {
        return Err("Wybierz źródło dźwięku.".into());
    }
    Ok(enabled)
}

#[tauri::command]
async fn switch_audio(app: State<'_, App>, id: String, ids: Vec<String>) -> Result<()> {
    let [mic, system] = groups(&ids)?;
    let (connected, config) = {
        let slot = app.recording.lock().unwrap();
        let s = slot
            .as_ref()
            .filter(|s| s.meeting.id == id)
            .ok_or("Spotkanie zakończone.")?;
        (s.connected, s.settings.borrow().clone())
    };
    let lanes = live::open(&config, mic && !connected[0], system && !connected[1]).await?;
    let mut slot = app.recording.lock().unwrap();
    let s = slot
        .as_mut()
        .filter(|s| s.meeting.id == id)
        .ok_or("Spotkanie zakończone.")?;
    s.recorder.select(ids)?;
    s.additions
        .send(lanes)
        .map_err(|_| "Zakończono transkrypcję.")?;
    s.connected = [mic || connected[0], system || connected[1]];
    Ok(())
}

#[tauri::command]
fn vocabulary(
    app: State<App>,
    id: String,
    languages: Vec<String>,
    keywords: Vec<String>,
) -> Result<()> {
    let mut slot = app.recording.lock().unwrap();
    let s = slot
        .as_mut()
        .filter(|s| s.meeting.id == id)
        .ok_or("Spotkanie zakończone.")?;
    s.meeting.language = languages.join(", ");
    s.settings.send_if_modified(|current| {
        if current.languages == languages && current.keywords == keywords {
            return false;
        }
        current.languages = languages;
        current.keywords = keywords;
        true
    });
    Ok(())
}

#[tauri::command]
async fn start(
    app: State<'_, App>,
    title: String,
    settings: live::Settings,
    ids: Vec<String>,
    teams: bool,
) -> Result<String> {
    {
        let probe = app.probe.lock().unwrap();
        if probe.is_some() {
            return Err("Zamknij test Teams przed nagraniem.".into());
        }
        let slot = app.recording.lock().unwrap();
        let mut busy = app.processing.lock().unwrap();
        if *busy || slot.is_some() {
            return Err("Spotkanie w toku.".into());
        }
        *busy = true;
    }
    let result = async {
        let [mic, system] = groups(&ids)?;
        let lanes = live::open(&settings, mic, system).await?;
        let now = chrono::Local::now();
        let id = now.format("%Y%m%d%H%M%S%3f").to_string();
        let title = if title.trim().is_empty() {
            now.format("Spotkanie %d.%m · %H:%M").to_string()
        } else {
            title.trim().to_owned()
        };
        let meeting = Meeting {
            id: id.clone(),
            title,
            language: settings.languages.join(", "),
            manual: String::new(),
            duration: 0,
        };
        let dir = store::folder(&app.root, &id)?;
        fs::create_dir(&dir).map_err(|e| e.to_string())?;
        let (tx, rx) = std::sync::mpsc::sync_channel(240);
        let recorder = match Recorder::start(&dir.join("audio.wav"), ids, tx) {
            Ok(r) => r,
            Err(e) => {
                let _ = fs::remove_dir(&dir);
                return Err(e);
            }
        };
        store::save(&dir, &meeting)?;
        let feed = live::Feed::default();
        *app.billing.lock().unwrap() = Some((id.clone(), costs::Report::new(&settings.model)));
        let (settings, updates) = tokio::sync::watch::channel(settings);
        let (additions, receiver) = tokio::sync::mpsc::unbounded_channel();
        additions.send(lanes).map_err(|_| "Brak sesji audio.")?;
        let worker = tokio::spawn(live::run(receiver, rx, feed.clone(), dir, updates, teams));
        *app.recording.lock().unwrap() = Some(Session {
            connected: [mic, system],
            settings,
            additions,
            recorder,
            meeting,
            feed,
            worker,
        });
        Ok(id)
    }
    .await;
    *app.processing.lock().unwrap() = false;
    result
}

#[tauri::command]
fn meter(app: State<App>, revision: u64) -> Option<serde_json::Value> {
    let slot = app.recording.lock().unwrap();
    let s = slot.as_ref()?;
    let c = s.feed.lock().unwrap();
    let mut billing = app.billing.lock().unwrap();
    let (_, report) = billing.as_mut()?;
    report.audio(c.sent_ms);
    Some(serde_json::json!({
        "costs":report,
        "speaker":c.panel.last().map(|row|&row.name),
        "suggestions":(revision!=c.revision).then(||c.discovery.candidates()),
        "ms":s.recorder.elapsed_ms(),"levels":s.recorder.levels(),"error":s.recorder.error().or_else(||c.error.clone()),
        "revision":c.revision,"preview":c.preview(),"text":(revision!=c.revision).then(||c.transcript())
    }))
}

#[tauri::command]
fn pause(app: State<App>, paused: bool) {
    if let Some(s) = app.recording.lock().unwrap().as_ref() {
        s.recorder.pause(paused)
    }
}

#[tauri::command]
async fn stop(app: State<'_, App>, manual: String) -> Result<serde_json::Value> {
    let Session {
        recorder,
        mut meeting,
        worker,
        feed,
        settings: _settings,
        additions: _additions,
        ..
    } = {
        let mut slot = app.recording.lock().unwrap();
        let s = slot.take().ok_or("Brak nagrania.")?;
        *app.processing.lock().unwrap() = true;
        s
    };
    meeting.duration = recorder.elapsed_ms();
    meeting.manual = manual;
    let audio = recorder.stop();
    let result = async {
        let dir = store::folder(&app.root, &meeting.id)?;
        let save = store::save(&dir, &meeting);
        let streamed = worker.await;
        save?;
        let c = feed.lock().unwrap();
        let mut billing = app.billing.lock().unwrap();
        if let Some((_, report)) = billing.as_mut() {
            report.audio(c.sent_ms);
            report.save(&dir)?;
        }
        store::export(&dir)?;
        audio?;
        streamed.map_err(|_| "Przerwano zapis transkrypcji.")?;
        Ok(serde_json::json!({"error":c.error,"suggestions":c.discovery.candidates()}))
    }
    .await;
    *app.processing.lock().unwrap() = false;
    result
}

#[derive(serde::Deserialize)]
struct Request {
    account: String,
    model: String,
    mode: String,
    prompt: String,
    previous: String,
    question: String,
    #[serde(default)]
    extra: notes::Extra,
    reply_to: Option<usize>,
    #[serde(default)]
    after: bool,
}

fn update_bill(
    app: &App,
    dir: &std::path::Path,
    id: &str,
    change: impl FnOnce(&mut costs::Report) -> Result<()>,
) -> Result<()> {
    let mut slot = app.billing.lock().unwrap();
    let mut saved;
    let report = if let Some((_, active)) = slot.as_mut().filter(|(meeting, _)| meeting == id) {
        active
    } else {
        saved = costs::Report::load_for_update(dir)?;
        &mut saved
    };
    change(report)?;
    report.save(dir)
}

#[tauri::command]
fn record_timing(
    app: State<App>,
    id: String,
    mode: String,
    model: String,
    sample: costs::Sample,
) -> Result<()> {
    let dir = store::folder(&app.root, &id)?;
    update_bill(&app, &dir, &id, |report| {
        report.record_timing(&mode, model.trim(), sample)
    })
}

#[tauri::command]
async fn assist(
    app: State<'_, App>,
    id: String,
    mut request: Request,
    on_delta: tauri::ipc::Channel<String>,
) -> Result<String> {
    let dir = store::folder(&app.root, &id)?;
    let asking = request.mode == "ask";
    let _guard = if asking {
        Some(
            app.question
                .try_lock()
                .map_err(|_| "Trwa odpowiedź na poprzednie pytanie.")?,
        )
    } else {
        None
    };
    let after = asking && request.after;
    if after {
        store::read(&dir)?;
        costs::Report::load_for_update(&dir)?;
    }
    let doc = store::document(&dir)?;
    let mut questions = Vec::new();
    if asking {
        questions = store::questions(&dir)?;
        request.extra.thread = store::question_context(&questions, request.reply_to)?;
    }
    if after {
        request.previous = doc.summary;
    }
    let max = match request.mode.as_str() {
        "hint" => 6000,
        "ask" => 48000,
        _ => 24000,
    };
    let text = &doc.transcript[doc
        .transcript
        .ceil_char_boundary(doc.transcript.len().saturating_sub(max))..];
    if text.trim().is_empty()
        && !(asking
            && (request.extra.image.is_some()
                || !request.extra.thread.is_empty()
                || !request.previous.trim().is_empty()))
    {
        return Err("Jeszcze nie ma wypowiedzi do analizy.".into());
    }
    let key = live::provider_key(notes::provider(&request.model), &request.account)?;
    if asking {
        questions.push(store::Question {
            at: chrono::Local::now().to_rfc3339(),
            model: request.model.trim().into(),
            question: request.question.clone(),
            answer: None,
            image: request.extra.image.is_some(),
            after,
            reply_to: request.reply_to,
        });
        store::save_questions(&dir, &questions)?;
    }
    let reply = notes::ask(
        &key,
        &request.model,
        &request.mode,
        &request.prompt,
        &request.previous,
        text,
        &request.question,
        &request.extra,
        |part| {
            let _ = on_delta.send(part.to_owned());
        },
    )
    .await?;
    let save_answer = if let (Some(entry), Ok(answer)) = (questions.last_mut(), &reply.text) {
        entry.answer = Some(answer.clone());
        store::save_questions(&dir, &questions)
    } else {
        Ok(())
    };
    let mode = if after { "followup" } else { &request.mode };
    update_bill(&app, &dir, &id, |report| {
        report.add(mode, request.model.trim(), reply.charge);
        Ok(())
    })?;
    save_answer?;
    if after {
        return reply.text;
    }
    if request.mode == "summary"
        && let Ok(answer) = &reply.text
    {
        store::replace(&dir.join("summary.md"), answer)?;
    }
    let _billing = app.billing.lock().unwrap();
    store::export(&dir)?;
    reply.text
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .setup(|app| {
            let root = app.path().app_local_data_dir()?.join("Spotkania");
            fs::create_dir_all(&root)?;

            app.manage(App {
                root,
                probe: Mutex::default(),
                billing: Mutex::default(),
                question: tokio::sync::Mutex::default(),
                recording: Mutex::default(),
                processing: Mutex::default(),
            });
            Ok(())
        })
        .on_window_event(|w, e| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                let app = w.state::<App>();
                if app.recording.lock().unwrap().is_some()
                    || *app.processing.lock().unwrap()
                    || app.question.try_lock().is_err()
                {
                    api.prevent_close();
                    if let Some(view) = w.get_webview_window("main") {
                        let _ = view.eval("window.explainClose()");
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            teams_test,
            devices,
            switch_audio,
            vocabulary,
            credentials::save_key,
            credentials::forget_key,
            history,
            spending,
            open_meeting,
            show_files,
            start,
            meter,
            pause,
            stop,
            accounts,
            notes::list_models,
            record_timing,
            assist
        ])
        .run(tauri::generate_context!())
        .expect("Nie udało się uruchomić Minuty");
}
