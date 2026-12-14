#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod live;
mod notes;
mod store;

use audio::Recorder;
use std::{fs, path::PathBuf, process::Command, sync::Mutex};
use store::{Document, Meeting, Result};
use tauri::{Manager, State};

struct App {
    root: PathBuf,
    recording: Mutex<Option<Session>>,
    processing: Mutex<bool>,
    export_lock: Mutex<()>,
}

#[tauri::command]
fn outputs() -> Vec<(String, String)> {
    audio::outputs()
}

#[tauri::command]
fn history(app: State<App>) -> Result<Vec<Meeting>> {
    store::list(&app.root)
}

#[tauri::command]
fn open_meeting(app: State<App>, id: String) -> Result<Document> {
    store::document(&store::folder(&app.root, &id)?)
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
    recorder: Recorder,
    meeting: Meeting,
    feed: live::Feed,
    worker: tokio::task::JoinHandle<()>,
}

#[tauri::command]
fn accounts() -> [bool; 2] {
    ["personal", "work"].map(|account| live::key(account).is_ok())
}

#[tauri::command]
async fn start(
    app: State<'_, App>,
    title: String,
    settings: live::Settings,
    mic: bool,
    system: bool,
    output: Option<String>,
) -> Result<String> {
    {
        let slot = app.recording.lock().unwrap();
        let mut busy = app.processing.lock().unwrap();
        if *busy || slot.is_some() {
            return Err("Spotkanie w toku.".into());
        }
        *busy = true;
    }
    let result = async {
        if !mic && !system {
            return Err("Wybierz źródło dźwięku.".into());
        }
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
        let recorder = match Recorder::start(&dir.join("audio.wav"), mic, system, output, tx) {
            Ok(r) => r,
            Err(e) => {
                let _ = fs::remove_dir(&dir);
                return Err(e);
            }
        };
        store::save(&dir, &meeting)?;
        let feed = live::Feed::default();
        let worker = tokio::spawn(live::run(lanes, rx, feed.clone(), dir, settings));
        *app.recording.lock().unwrap() = Some(Session {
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
    Some(serde_json::json!({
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
async fn stop(app: State<'_, App>, manual: String) -> Result<Option<String>> {
    let Session {
        recorder,
        mut meeting,
        worker,
        feed,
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
        let _guard = app.export_lock.lock().unwrap();
        store::export(&dir)?;
        audio?;
        streamed.map_err(|_| "Przerwano zapis transkrypcji.")?;
        Ok(feed.lock().unwrap().error.clone())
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
}

#[tauri::command]
async fn assist(app: State<'_, App>, id: String, request: Request) -> Result<String> {
    let dir = store::folder(&app.root, &id)?;
    let doc = store::document(&dir)?;
    let max = match request.mode.as_str() {
        "hint" => 6000,
        "ask" => 48000,
        _ => 24000,
    };
    let text = &doc.transcript[doc
        .transcript
        .ceil_char_boundary(doc.transcript.len().saturating_sub(max))..];
    if text.trim().is_empty() {
        return Err("Jeszcze nie ma wypowiedzi do analizy.".into());
    }
    let key = live::key(&request.account)?;
    let answer = notes::ask(
        &key,
        &request.model,
        &request.mode,
        &request.prompt,
        &request.previous,
        text,
        &request.question,
    )
    .await?;
    if request.mode == "summary" {
        let _guard = app.export_lock.lock().unwrap();
        store::replace(&dir.join("summary.md"), &answer)?;
        store::export(&dir)?;
    }
    Ok(answer)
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
                export_lock: Mutex::new(()),
                recording: Mutex::default(),
                processing: Mutex::default(),
            });
            Ok(())
        })
        .on_window_event(|w, e| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                let app = w.state::<App>();
                if app.recording.lock().unwrap().is_some() || *app.processing.lock().unwrap() {
                    api.prevent_close();
                    if let Some(view) = w.get_webview_window("main") {
                        let _ = view.eval("window.explainClose()");
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            outputs,
            history,
            open_meeting,
            show_files,
            start,
            meter,
            pause,
            stop,
            accounts,
            assist
        ])
        .run(tauri::generate_context!())
        .expect("Nie udało się uruchomić Minuty");
}
