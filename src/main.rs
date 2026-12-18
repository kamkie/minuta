#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
mod i18n;
mod audio;
mod catalog;
mod costs;
mod credentials;
mod diagnostics;
mod discovery;
mod gemini;
mod live;
mod notes;
mod pricing;
mod quality;
mod speakers;
mod store;
mod teams;
mod updates;
mod voices;
mod whisper;

use audio::Recorder;
#[cfg(not(feature = "webview"))]
struct Channel<T> {
    sender: std::sync::mpsc::Sender<T>,
    first: std::sync::Arc<std::sync::OnceLock<Instant>>,
}
#[cfg(not(feature = "webview"))]
impl<T> Channel<T> {
    fn new(sender: std::sync::mpsc::Sender<T>) -> Self {
        Self {
            sender,
            first: Default::default(),
        }
    }
    fn send(&self, value: T) -> std::result::Result<(), std::sync::mpsc::SendError<T>> {
        self.first.get_or_init(Instant::now);
        self.sender.send(value)
    }
}
use std::{fs, path::PathBuf, process::Command, sync::Mutex, time::Instant};
use store::{Document, Meeting, Result};
#[cfg(feature = "webview")]
use tauri::ipc::Channel;
#[cfg(feature = "webview")]
use tauri::{Manager, State};
#[cfg(all(feature = "native", not(feature = "webview")))]
mod desktop;

#[cfg(not(feature = "webview"))]
#[derive(Clone, Copy)]
struct State<'a, T>(&'a T);
#[cfg(not(feature = "webview"))]
impl<T> std::ops::Deref for State<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.0
    }
}

fn runtime_dir(name: &str) -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(home) = std::env::var_os("MINUTA_TEST_HOME") {
        return Some(PathBuf::from(home).join(name));
    }
    Some(std::env::current_exe().ok()?.parent()?.join(name))
}

struct App {
    root: PathBuf,
    launched: Instant,
    probe: Mutex<Option<teams::Watcher>>,
    recording: Mutex<Option<Session>>,
    processing: Mutex<bool>,
    billing: Mutex<Option<(String, costs::Report)>>,
    question: tokio::sync::Mutex<()>,
}

#[cfg_attr(feature = "webview", tauri::command)]
fn teams_test(app: State<App>, action: String, phrase: String) -> Result<serde_json::Value> {
    let mut probe = app.probe.lock().unwrap();
    match action.as_str() {
        "stop" => {
            *probe = None;
            return Ok(serde_json::Value::Null);
        }
        "start" => {
            if app.recording.lock().unwrap().is_some() || *app.processing.lock().unwrap() {
                return Err(
                    crate::i18n::tr("Stop recording first.", "Najpierw zakończ nagranie.").into(),
                );
            }
            *probe = Some(teams::watch());
        }
        "poll" => {}
        _ => return Err(crate::i18n::tr("Unknown test mode.", "Nieznany tryb testu.").into()),
    }
    let watcher = probe
        .as_ref()
        .ok_or(crate::i18n::tr("Test ended.", "Test zakończony."))?;
    let mut data = watcher.diagnostics();
    if !phrase.trim().is_empty() {
        let rows = watcher.snapshot();
        data["matched"] = serde_json::json!(speakers::by_text(&rows, &phrase));
    }
    Ok(data)
}

#[cfg_attr(feature = "webview", tauri::command(async))]
fn devices(app: State<App>) -> Vec<(String, String, bool)> {
    let start = Instant::now();
    let result = audio::devices();
    diagnostics::timing(&app.root, "devices", start, Some(result.len()));
    result
}

#[cfg_attr(feature = "webview", tauri::command(async))]
fn history(app: State<App>) -> Result<Vec<Meeting>> {
    let start = Instant::now();
    let result = store::list(&app.root);
    diagnostics::timing(
        &app.root,
        "history",
        start,
        result.as_ref().ok().map(Vec::len),
    );
    result
}

#[cfg_attr(feature = "webview", tauri::command)]
fn startup_ready(app: State<App>) {
    diagnostics::timing(&app.root, "startup_ready", app.launched, None);
}

#[cfg_attr(feature = "webview", tauri::command)]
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
    #[serde(flatten)]
    topics: store::MeetingTopics,
    topics_error: Option<String>,
}

#[cfg_attr(feature = "webview", tauri::command)]
fn open_meeting(app: State<App>, id: String) -> Result<SavedMeeting> {
    let dir = store::folder(&app.root, &id)?;
    let (questions, questions_error) = match store::questions(&dir) {
        Ok(items) => (items, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let (topics, topics_error) = match store::topics(&dir) {
        Ok(items) => (items, None),
        Err(e) => (store::MeetingTopics::default(), Some(e)),
    };
    Ok(SavedMeeting {
        topics,
        topics_error,
        document: store::document(&dir)?,
        questions,
        questions_error,
    })
}

#[cfg_attr(feature = "webview", tauri::command)]
fn save_topics(app: State<App>, id: String, memory: store::MeetingTopics) -> Result<()> {
    let dir = store::folder(&app.root, &id)?;
    let _guard = app.billing.lock().unwrap();
    store::save_topics(&dir, &memory)
}

#[cfg_attr(feature = "webview", tauri::command)]
fn correct_speaker(
    app: State<App>,
    id: String,
    index: usize,
    expected: String,
    name: String,
    live: bool,
    channel: Option<bool>,
) -> Result<Option<String>> {
    let dir = store::folder(&app.root, &id)?;
    let slot = app.recording.lock().unwrap();
    if live {
        let session = slot
            .as_ref()
            .filter(|s| s.meeting.id == id)
            .ok_or(crate::i18n::tr("Recording ended.", "Nagranie zakończone."))?;
        if channel.unwrap_or(false) {
            session
                .feed
                .lock()
                .unwrap()
                .assign_channel(&dir, name.trim())?;
            return Ok(None);
        }
        session
            .feed
            .lock()
            .unwrap()
            .correct(&dir, index, &expected, name.trim())?;
        return Ok(None);
    }
    if slot.is_some() || *app.processing.lock().unwrap() {
        return Err(crate::i18n::tr(
            "Recording or saving a meeting.",
            "Trwa nagranie lub zapis spotkania.",
        )
        .into());
    }
    let _guard = app.billing.lock().unwrap();
    let original = store::document(&dir)?.transcript;
    let updated = store::correct_saved(&dir, index, &expected, name.trim())?;
    if let Err(e) = quality::remember_speaker(&dir, &original, index, &updated) {
        eprintln!("Could not save speaker name history: {e}");
    }
    Ok(Some(updated))
}

#[cfg_attr(feature = "webview", tauri::command)]
fn rename_meeting(app: State<App>, id: String, title: String) -> Result<()> {
    let dir = store::folder(&app.root, &id)?;
    let _guard = app.billing.lock().unwrap();
    store::rename_meeting(&dir, &title)
}

#[cfg_attr(feature = "webview", tauri::command)]
fn set_note_selection(
    app: State<App>,
    id: String,
    index: usize,
    part: store::NotePart,
    selected: bool,
) -> Result<()> {
    let dir = store::folder(&app.root, &id)?;
    let _guard = app.billing.lock().unwrap();
    store::set_note_selection(&dir, index, part, selected)
}

#[cfg_attr(feature = "webview", tauri::command)]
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
    audio_file: String,
    settings: tokio::sync::watch::Sender<live::Settings>,
    additions: tokio::sync::mpsc::UnboundedSender<live::Lanes>,
    recorder: Recorder,
    meeting: Meeting,
    feed: live::Feed,
    worker: tokio::task::JoinHandle<()>,
}

#[cfg_attr(feature = "webview", tauri::command(async))]
fn accounts(app: State<App>) -> serde_json::Value {
    let start = Instant::now();
    let result = account_status();
    diagnostics::timing(&app.root, "accounts", start, None);
    result
}

fn account_status() -> serde_json::Value {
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
    serde_json::json!({"personal":status("personal"),"work":status("work"),"whisper":whisper::check().is_ok(),"voices":voices::installed()})
}

fn groups(ids: &[String]) -> Result<[bool; 2]> {
    let devices = audio::devices();
    let mut enabled = [false; 2];
    for id in ids {
        let (_, _, mic) = devices.iter().find(|d| d.0 == *id).ok_or(crate::i18n::tr(
            "Device disconnected. Refresh the list.",
            "Urządzenie odłączone. Odśwież listę.",
        ))?;
        enabled[usize::from(!mic)] = true;
    }
    if ids.is_empty() {
        return Err(crate::i18n::tr("Choose an audio source.", "Wybierz źródło dźwięku.").into());
    }
    Ok(enabled)
}

#[cfg_attr(feature = "webview", tauri::command)]
async fn switch_audio(app: State<'_, App>, id: String, ids: Vec<String>) -> Result<()> {
    let [mic, system] = groups(&ids)?;
    let (connected, config) = {
        let slot = app.recording.lock().unwrap();
        let s = slot
            .as_ref()
            .filter(|s| s.meeting.id == id)
            .ok_or(crate::i18n::tr("Meeting ended.", "Spotkanie zakończone."))?;
        (
            s.feed.lock().unwrap().connected,
            s.settings.borrow().clone(),
        )
    };
    let lanes = live::open(&config, mic && !connected[0], system && !connected[1]).await?;
    let mut slot = app.recording.lock().unwrap();
    let s = slot
        .as_mut()
        .filter(|s| s.meeting.id == id)
        .ok_or(crate::i18n::tr("Meeting ended.", "Spotkanie zakończone."))?;
    s.recorder.select(ids)?;
    let mut c = s.feed.lock().unwrap();
    let mut lanes = lanes;
    lanes.retain(|(i, _)| !c.connected[*i]);
    let mut enabled = c.connected;
    for (i, _) in &lanes {
        enabled[*i] = true;
    }
    s.additions
        .send(lanes)
        .map_err(|_| crate::i18n::tr("Transcription finished.", "Zakończono transkrypcję."))?;
    c.connected = enabled;
    Ok(())
}

#[cfg_attr(feature = "webview", tauri::command)]
fn vocabulary(
    app: State<App>,
    id: String,
    languages: Vec<String>,
    keywords: Vec<String>,
    polish_context: bool,
) -> Result<()> {
    let mut slot = app.recording.lock().unwrap();
    let s = slot
        .as_mut()
        .filter(|s| s.meeting.id == id)
        .ok_or(crate::i18n::tr("Meeting ended.", "Spotkanie zakończone."))?;
    s.meeting.language = languages.join(", ");
    s.settings.send_if_modified(|current| {
        if current.languages == languages
            && current.keywords == keywords
            && current.polish_context == polish_context
        {
            return false;
        }
        current.languages = languages;
        current.keywords = keywords;
        current.polish_context = polish_context;
        true
    });
    Ok(())
}

fn previous(dir: &std::path::Path, id: &str) -> Result<(Meeting, live::Feed)> {
    let meeting = store::read(dir)?;
    if meeting.id != id {
        return Err(crate::i18n::tr(
            "The meeting ID does not match the folder.",
            "Identyfikator spotkania nie pasuje do folderu.",
        )
        .into());
    }
    let doc = store::document(dir)?;
    costs::Report::load_for_update(dir)?;
    let feed = live::Captions::resume(doc.transcript, meeting.duration);
    Ok((meeting, feed))
}

fn next_segment(dir: &std::path::Path) -> Result<PathBuf> {
    // Keep an exact copy of the previous export, including user edits. Both the
    // backup and the recorder use create_new so an old segment cannot be replaced.
    let original = match fs::read(dir.join("Minuta.md")) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    for n in 2u64.. {
        let audio = dir.join(format!("audio-{n:04}.wav"));
        let backup = dir.join(format!("Minuta-przed-{n:04}.md"));
        if audio.try_exists().map_err(|e| e.to_string())?
            || backup.try_exists().map_err(|e| e.to_string())?
        {
            continue;
        }
        if let Some(bytes) = &original {
            use std::io::Write;
            fs::File::create_new(backup)
                .and_then(|mut file| file.write_all(bytes))
                .map_err(|e| {
                    localized_format!(
                        crate::i18n::current(),
                        "Could not back up Minuta.md: {e}",
                        "Nie można zapisać kopii Minuta.md: {e}"
                    )
                })?;
        }
        return Ok(audio);
    }
    Err(crate::i18n::tr(
        "No recording filename available.",
        "Brak wolnej nazwy nagrania.",
    )
    .into())
}

#[test]
#[ignore = "reads local account availability, audio devices and meeting metadata"]
fn profile_startup() {
    let root = PathBuf::from(std::env::var_os("MINUTA_TEST_MEETINGS").unwrap());
    for _ in 0..3 {
        let start = Instant::now();
        let _ = account_status();
        let lookup_time = start.elapsed();
        let start = Instant::now();
        let devices = audio::devices().len();
        let device_time = start.elapsed();
        let start = Instant::now();
        let meetings = store::list(&root).unwrap().len();
        let list_time = start.elapsed();
        println!(
            "accounts {lookup_time:?}, devices ({devices}) {device_time:?}, history ({meetings}) {list_time:?}"
        );
    }
}

#[cfg(test)]
#[test]
fn resume_preserves_the_archive_and_appends_timestamped_captions() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("_scratch");
    fs::create_dir_all(&root).unwrap();
    let dir = root.join(format!(
        "resume-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_micros()
    ));
    fs::create_dir(&dir).unwrap();
    let id = "20261214120000999";
    let meeting = Meeting {
        id: id.into(),
        context: "Projekt".into(),
        title: "Sprint".into(),
        duration: 59_800,
        language: "pl, en".into(),
        manual: "Moje notatki".into(),
    };
    store::save(&dir, &meeting).unwrap();
    let prefix = "[00:05] Ewa · poprzednia rozmowa\r\n";
    for (name, data) in [
        ("audio.wav", "original"),
        ("audio-0002.wav", "resumed"),
        ("Minuta.md", "Ręczna korekta"),
        ("summary.md", "Podsumowanie"),
        ("questions.json", "[]"),
        ("transcript.txt", prefix),
    ] {
        fs::write(dir.join(name), data).unwrap();
    }
    let read = |file: &str| fs::read_to_string(dir.join(file)).unwrap();
    assert!(previous(&dir, "20261214120000998").is_err());
    fs::write(dir.join("costs.json"), "invalid").unwrap();
    assert!(previous(&dir, id).is_err());
    assert_eq!(read("costs.json"), "invalid");
    costs::Report::new("whisper").save(&dir).unwrap();
    let (prior, feed) = previous(&dir, id).unwrap();
    assert_eq!(prior.manual, meeting.manual);
    assert_eq!(prior.title, meeting.title);
    assert_eq!(feed.lock().unwrap().transcript(), prefix);
    assert_eq!(feed.lock().unwrap().revision, 0);
    assert_eq!(next_segment(&dir).unwrap(), dir.join("audio-0003.wav"));
    assert_eq!(next_segment(&dir).unwrap(), dir.join("audio-0004.wav"));
    live::complete(&feed, &dir, 1, 1500, "Later").unwrap();
    live::complete(&feed, &dir, 0, 250, "Now").unwrap();
    store::export(&dir).unwrap();
    assert_eq!(
        read("transcript.txt"),
        format!("{prefix}[01:00] Ja · Now\n[01:01] Rozmówcy · Later")
    );
    assert_eq!(read("Minuta-przed-0003.md"), "Ręczna korekta");
    assert_eq!(read("summary.md"), "Podsumowanie");
    assert_eq!(read("questions.json"), "[]");
    assert_eq!(read("audio.wav"), "original");
    assert_eq!(read("audio-0002.wav"), "resumed");
    for file in [
        "audio.wav",
        "audio-0002.wav",
        "Minuta.md",
        "summary.md",
        "questions.json",
        "transcript.txt",
        "meeting.json",
        "costs.json",
        "Minuta-przed-0003.md",
        "Minuta-przed-0004.md",
    ] {
        fs::remove_file(dir.join(file)).unwrap();
    }
    fs::remove_dir(dir).unwrap();
}

#[cfg_attr(feature = "webview", tauri::command)]
async fn start(
    app: State<'_, App>,
    title: String,
    settings: live::Settings,
    ids: Vec<String>,
    teams: bool,
    pair: Option<String>,
    resume: Option<String>,
) -> Result<String> {
    {
        let probe = app.probe.lock().unwrap();
        if probe.is_some() {
            return Err(crate::i18n::tr(
                "Close the Teams test before recording.",
                "Zamknij test Teams przed nagraniem.",
            )
            .into());
        }
        let slot = app.recording.lock().unwrap();
        let mut busy = app.processing.lock().unwrap();
        if *busy || slot.is_some() {
            return Err(crate::i18n::tr("Meeting in progress.", "Spotkanie w toku.").into());
        }
        *busy = true;
    }
    let result = async {
        let [mic, system] = groups(&ids)?;
        let now = chrono::Local::now();
        let resuming = resume.is_some();
        let id = resume.unwrap_or_else(|| now.format("%Y%m%d%H%M%S%3f").to_string());
        let dir = store::folder(&app.root, &id)?;
        let (meeting, feed) = if resuming {
            previous(&dir, &id)?
        } else {
            let meeting = Meeting {
                id: id.clone(),
                title: if title.trim().is_empty() {
                    now.format(crate::i18n::tr(
                        "Meeting %Y-%m-%d · %H:%M",
                        "Spotkanie %d.%m · %H:%M",
                    ))
                    .to_string()
                } else {
                    title.trim().to_owned()
                },
                language: settings.languages.join(", "),
                context: settings.context.clone(),
                manual: String::new(),
                duration: 0,
            };
            (meeting, live::Feed::default())
        };
        if let Some(name) = pair {
            feed.lock().unwrap().set_pair(name.trim())?;
        }
        let lanes = live::open(&settings, mic, system).await?;
        let (tx, rx) = std::sync::mpsc::sync_channel(240);
        let (recorder, audio_file) = {
            // A follow-up may have finished during connection. Snapshot its bill
            // under the same lock as update_bill, then activate the new segment.
            let mut slot = app.billing.lock().unwrap();
            let (path, report) = if resuming {
                let mut report = costs::Report::load_for_update(&dir)?;
                report.resume(&settings.model);
                (next_segment(&dir)?, report)
            } else {
                fs::create_dir(&dir).map_err(|e| e.to_string())?;
                (dir.join("audio.wav"), costs::Report::new(&settings.model))
            };
            let recorder = match Recorder::start(&path, ids, tx) {
                Ok(r) => r,
                Err(e) => {
                    if !resuming {
                        let _ = fs::remove_dir(&dir);
                    }
                    return Err(e);
                }
            };
            if !resuming {
                store::save(&dir, &meeting)?;
            }
            *slot = Some((id.clone(), report));
            (
                recorder,
                path.file_name().unwrap().to_string_lossy().into_owned(),
            )
        };
        let (settings, updates) = tokio::sync::watch::channel(settings);
        let (additions, receiver) = tokio::sync::mpsc::unbounded_channel();
        feed.lock().unwrap().connected = [mic, system];
        additions
            .send(lanes)
            .map_err(|_| crate::i18n::tr("No audio session.", "Brak sesji audio."))?;
        let worker = tokio::spawn(live::run(receiver, rx, feed.clone(), dir, updates, teams));
        *app.recording.lock().unwrap() = Some(Session {
            audio_file,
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

#[cfg_attr(feature = "webview", tauri::command)]
fn meter(app: State<App>, revision: u64, voice_revision: u64) -> Option<serde_json::Value> {
    let slot = app.recording.lock().unwrap();
    let s = slot.as_ref()?;
    let c = s.feed.lock().unwrap();
    let mut billing = app.billing.lock().unwrap();
    let (_, report) = billing.as_mut()?;
    report.audio(c.sent_ms);
    if c.recognition.commits != [0, 0] {
        report.recognition = Some(c.recognition.clone());
    }
    Some(serde_json::json!({
        "costs":report,
        "speaker":c.panel.last().map(|row|&row.name),
        "voices":c.voices.status,"voiceCount":c.voices.last_number(),"voiceRevision":c.voices.revision,
        "suggestions":(revision!=c.revision).then(||c.discovery.candidates()),
        "ms":s.meeting.duration.saturating_add(s.recorder.elapsed_ms()),"levels":s.recorder.levels(),"error":s.recorder.error().or_else(||c.warning()),
        "revision":c.revision,"preview":c.preview(),"text":(revision!=c.revision||voice_revision!=c.voices.revision).then(||c.transcript())
    }))
}

#[cfg_attr(feature = "webview", tauri::command)]
fn pause(app: State<App>, paused: bool) {
    if let Some(s) = app.recording.lock().unwrap().as_ref() {
        s.recorder.pause(paused)
    }
}

#[cfg_attr(feature = "webview", tauri::command)]
async fn stop(app: State<'_, App>, manual: String) -> Result<serde_json::Value> {
    let Session {
        audio_file,
        recorder,
        mut meeting,
        worker,
        feed,
        settings: _settings,
        additions: _additions,
        ..
    } = {
        let mut slot = app.recording.lock().unwrap();
        let s = slot
            .take()
            .ok_or(crate::i18n::tr("No recording.", "Brak nagrania."))?;
        *app.processing.lock().unwrap() = true;
        s
    };
    recorder.pause(true);
    meeting.duration = meeting.duration.saturating_add(recorder.elapsed_ms());
    meeting.manual = manual;
    let audio = recorder.stop();
    let result = async {
        let dir = store::folder(&app.root, &meeting.id)?;
        let save = store::save(&dir, &meeting);
        let streamed = worker.await;
        let transcript = live::finish_transcript(&feed, &dir).await;
        let c = std::mem::take(&mut *feed.lock().unwrap());
        let settings=_settings.borrow().clone();
        let folder=dir.clone();
        let (c,quality)=tokio::task::spawn_blocking(move||{
            let result=quality::capture(&folder,&c,&audio_file,&settings);
            (c,result)
        }).await.map_err(|e|e.to_string())?;
        let mut errors: Vec<_> = [
            save.err(),
            transcript,
            audio.err(),
            streamed
                .err()
                .map(|_| crate::i18n::tr("Transcript save interrupted.", "Przerwano zapis transkrypcji.").to_string()),
            c.error.clone(),
        ]
        .into_iter()
        .flatten()
        .collect();
        let mut billing = app.billing.lock().unwrap();
        if let Some((_, report)) = billing.as_mut() {
            report.audio(c.sent_ms);
            if c.recognition.commits != [0, 0] {
                report.recognition = Some(c.recognition.clone());
            }
            errors.extend(report.save(&dir).err());
        }
        let ready=quality.is_ok();
        errors.extend(quality.err());
        errors.extend(store::export(&dir).err());
        let warning = (!errors.is_empty()).then(|| errors.join(" "));
        Ok(serde_json::json!({"error":warning,"suggestions":c.discovery.candidates(),"quality":ready}))
    }
    .await;
    *app.processing.lock().unwrap() = false;
    result
}

#[derive(serde::Deserialize)]
struct Request {
    request_id: Option<String>,
    #[serde(default)]
    glossary: Vec<String>,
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

#[cfg_attr(feature = "webview", tauri::command)]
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

#[derive(serde::Serialize)]
struct AssistReply {
    text: String,
    question_index: Option<usize>,
    suggested_title: Option<String>,
}

#[cfg_attr(feature = "webview", tauri::command)]
async fn assist(
    app: State<'_, App>,
    id: String,
    mut request: Request,
    on_delta: Channel<String>,
) -> Result<AssistReply> {
    let dir = store::folder(&app.root, &id)?;
    let asking = request.mode == "ask";
    let _guard = if asking || request.mode == "final" {
        Some(app.question.try_lock().map_err(|_| {
            crate::i18n::tr(
                "Preparing an answer or full notes.",
                "Trwa przygotowywanie odpowiedzi lub pełnej notatki.",
            )
        })?)
    } else {
        None
    };
    let after = asking && request.after;
    if after {
        store::read(&dir)?;
        costs::Report::load_for_update(&dir)?;
    }
    let doc = store::document(&dir)?;
    let key = live::provider_key(notes::provider(&request.model), &request.account)?;
    if request.mode == "final" {
        if doc.transcript.trim().is_empty() {
            return Err(
                crate::i18n::tr("No meeting transcript.", "Brak transkrypcji spotkania.").into(),
            );
        }
        let material = store::final_material(&dir, &doc, &request.glossary)?;
        let mut text = notes::compose(&material, |mode, previous, part| {
            let (app, dir, id) = (&app, &dir, &id);
            let extra = &request.extra;
            let (key, model, prompt) = (&key, &request.model, &request.prompt);
            if mode == "digest" {
                let _ = on_delta.send(
                    crate::i18n::tr(
                        "Processing the next part of this long meeting…",
                        "Opracowuję kolejną część długiego spotkania…",
                    )
                    .into(),
                );
            }
            async move {
                let reply = notes::ask(
                    key,
                    model,
                    mode,
                    prompt,
                    &previous,
                    &part,
                    "",
                    extra,
                    |_| {},
                )
                .await?;
                update_bill(app, dir, id, |report| {
                    report.add("final", model.trim(), reply.charge);
                    Ok(())
                })?;
                Ok(reply.text?)
            }
        })
        .await?;
        let suggested_title = notes::take_title(&mut text);
        let _billing = app.billing.lock().unwrap();
        store::replace(&dir.join("summary.md"), &text)?;
        store::export(&dir)?;
        return Ok(AssistReply {
            text,
            question_index: None,
            suggested_title,
        });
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
    let question_index = if asking {
        let _guard = app.billing.lock().unwrap();
        let mut questions = store::questions(&dir)?;
        request.extra.thread = store::question_context(&questions, request.reply_to)?;
        if text.trim().is_empty()
            && request.extra.image.is_none()
            && request.extra.thread.is_empty()
            && request.previous.trim().is_empty()
        {
            return Err(crate::i18n::tr(
                "No speech to analyze yet.",
                "Jeszcze nie ma wypowiedzi do analizy.",
            )
            .into());
        }
        let entry = store::Question {
            request_id: request.request_id,
            at: chrono::Local::now().to_rfc3339(),
            model: request.model.trim().into(),
            question: request.question.clone(),
            answer: None,
            image: request.extra.image.is_some(),
            after,
            reply_to: request.reply_to,
            in_note: false,
            question_in_note: false,
        };
        let index = store::reserve_question(&mut questions, entry)?;
        store::save_questions(&dir, &questions)?;
        Some(index)
    } else if text.trim().is_empty() && !(request.mode == "hint" && request.extra.has_interim()) {
        return Err(crate::i18n::tr(
            "No speech to analyze yet.",
            "Jeszcze nie ma wypowiedzi do analizy.",
        )
        .into());
    } else {
        None
    };
    let task = request.mode.as_str();
    let reply = notes::ask(
        &key,
        &request.model,
        task,
        &request.prompt,
        &request.previous,
        text,
        &request.question,
        &request.extra,
        |part| {
            let _ = on_delta.send(part.to_owned());
        },
    )
    .await
    .map_err(notes::Failure::message)?;
    let save_answer = if let (Some(index), Ok(answer)) = (question_index, &reply.text) {
        // A previous answer may have been added to the note during this request.
        let _guard = app.billing.lock().unwrap();
        let mut questions = store::questions(&dir)?;
        let entry = questions.get_mut(index).ok_or(crate::i18n::tr(
            "Question not found.",
            "Nie znaleziono pytania.",
        ))?;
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
    let response = reply.text.map(|mut text| {
        let suggested_title = if task == "summary" {
            notes::take_title(&mut text)
        } else {
            None
        };
        AssistReply {
            text,
            question_index,
            suggested_title,
        }
    });
    if after || matches!(task, "hint" | "memory") {
        return response;
    }
    if task == "summary"
        && let Ok(answer) = &response
    {
        store::replace(&dir.join("summary.md"), &answer.text)?;
    }
    let _billing = app.billing.lock().unwrap();
    store::export(&dir)?;
    response
}

#[cfg(not(any(feature = "native", feature = "webview")))]
fn main() {
    compile_error!("Select the native or webview frontend with --features");
}
#[cfg(all(feature = "native", not(feature = "webview")))]
fn main() {
    desktop::run()
}

#[cfg(feature = "webview")]
fn main() {
    let launched = Instant::now();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .setup(move |app| {
            if let Some(window) = app.get_webview_window("main") {
                window.set_title(&format!("Minuta {}", app.package_info().version))?;
            }
            let root = app.path().app_local_data_dir()?.join("Spotkania");
            fs::create_dir_all(&root)?;
            catalog::load(&root);
            diagnostics::timing(&root, "startup_setup", launched, None);

            app.manage(App {
                root,
                launched,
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
            i18n::set_ui_language,
            updates::check_update,
            updates::install_update,
            updates::open_releases,
            teams_test,
            devices,
            startup_ready,
            switch_audio,
            vocabulary,
            credentials::save_key,
            credentials::forget_key,
            history,
            spending,
            open_meeting,
            save_topics,
            correct_speaker,
            quality_check,
            rename_meeting,
            set_note_selection,
            show_files,
            start,
            meter,
            pause,
            stop,
            accounts,
            notes::list_models,
            catalog::model_prices,
            catalog::refresh_prices,
            diagnostics::log_event,
            record_timing,
            assist
        ])
        .run(tauri::generate_context!())
        .expect("Could not start Minuta");
}

#[cfg_attr(feature = "webview", tauri::command)]
async fn quality_check(
    app: State<'_, App>,
    id: String,
    expected: String,
    action: quality::Action,
    on_progress: Channel<(usize, usize)>,
) -> Result<serde_json::Value> {
    let _guard = app.question.try_lock().map_err(|_| {
        crate::i18n::tr(
            "Preparing an answer or notes.",
            "Trwa przygotowywanie odpowiedzi lub notatki.",
        )
    })?;
    {
        let slot = app.recording.lock().unwrap();
        let mut busy = app.processing.lock().unwrap();
        if *busy || slot.is_some() {
            return Err(crate::i18n::tr(
                "Recording or saving in progress.",
                "Trwa nagranie lub zapis.",
            )
            .into());
        }
        *busy = true;
    }
    let result = async {
        let dir = store::folder(&app.root, &id)?;
        let meeting = store::read(&dir)?;
        let doc = store::document(&dir)?;
        if doc.transcript != expected {
            return Err(crate::i18n::tr(
                "The transcript has changed. Reopen the meeting.",
                "Transkrypcja zmieniła się. Otwórz spotkanie ponownie.",
            )
            .into());
        }
        let mut archive =
            quality::Archive::load(&dir, &expected, meeting.duration, &meeting.language)?;
        let before = archive.clone();
        let old_cost = costs::Report::load(&dir);
        let mut warning = None;
        match action {
            quality::Action::Inspect => {}
            quality::Action::Repair {
                settings,
                latest,
                id: turn,
            } => {
                costs::Report::load_for_update(&dir)?;
                warning = archive
                    .repair(
                        &dir,
                        settings,
                        latest,
                        turn,
                        |n, count| {
                            let _ = on_progress.send((n, count));
                        },
                        |ms| {
                            update_bill(&app, &dir, &id, |report| {
                                report.repair(ms);
                                Ok(())
                            })
                        },
                    )
                    .await
                    .err();
            }
            other => archive.edit(other)?,
        }
        let _billing = app.billing.lock().unwrap();
        archive.commit(&dir, &before, &expected)?;
        if let (Some(prior), Some(current)) = (old_cost, costs::Report::load(&dir))
            && prior.repair_ms != current.repair_ms
        {
            let path = dir.join("Minuta.md");
            if let Ok(md) = fs::read_to_string(&path)
                && let Some(lang) = [i18n::Language::English, i18n::Language::Polish]
                    .into_iter()
                    .find(|lang| md.contains(&prior.markdown(*lang)))
            {
                store::replace(
                    &path,
                    md.replacen(&prior.markdown(lang), &current.markdown(lang), 1),
                )?;
            }
        }
        let mut view = archive.view();
        view["warning"] = serde_json::json!(warning);
        Ok(view)
    }
    .await;
    *app.processing.lock().unwrap() = false;
    result
}
