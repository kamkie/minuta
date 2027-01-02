#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
mod i18n;
mod audio;
mod catalog;
mod chatgpt;
mod cohere;
mod costs;
mod credentials;
mod diagnostics;
mod discovery;
mod gemini;
mod live;
mod notes;
mod pricing;
mod quality;
mod recording;
mod speakers;
mod store;
mod teams;
mod updates;
mod voices;
mod whisper;
// An integration test in tests/ would make every `cargo test` link the whole app a second time.
#[cfg(test)]
mod build_version_tests;

use audio::Recorder;
struct ReplyStream<T> {
    sender: std::sync::mpsc::Sender<T>,
    first: std::sync::Arc<std::sync::OnceLock<Instant>>,
}
impl<T> ReplyStream<T> {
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
mod desktop;

const VERSION: &str = env!("MINUTA_VERSION");
const WINDOW_TITLE: &str = concat!("Minuta ", env!("MINUTA_VERSION"));

fn runtime_dir(name: &str) -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(home) = std::env::var_os("MINUTA_TEST_HOME") {
        return Some(PathBuf::from(home).join(name));
    }
    Some(std::env::current_exe().ok()?.parent()?.join(name))
}

struct App {
    preload: Mutex<Option<voices::Preload>>,
    cohere: cohere::Warm,
    root: PathBuf,
    launched: Instant,
    echo: audio::EchoControl,
    probe: Mutex<Option<teams::Watcher>>,
    recording: Mutex<Option<Session>>,
    processing: Mutex<bool>,
    billing: Mutex<Option<(String, costs::Report)>>,
    question: tokio::sync::Mutex<()>,
}

fn teams_test(app: &App, action: String, phrase: String) -> Result<serde_json::Value> {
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

fn devices(app: &App) -> audio::Inventory {
    let start = Instant::now();
    let result = audio::devices();
    diagnostics::timing(
        &app.root,
        "devices",
        start,
        Some(result.channels.iter().map(Vec::len).sum()),
    );
    result
}

fn history(app: &App) -> Result<Vec<Meeting>> {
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

/// Record a startup milestone, counted from launch.
fn startup(app: &App, phase: &'static str) {
    diagnostics::timing(&app.root, phase, app.launched, None);
}

fn spending(app: &App) -> Result<Vec<serde_json::Value>> {
    Ok(store::list(&app.root)?
        .into_iter()
        .map(|m| {
            let report = costs::Report::load(&app.root.join(&m.id));
            serde_json::json!({"id":m.id,"title":m.title,"duration":m.duration,"costs":report})
        })
        .collect())
}

struct SavedMeeting {
    document: Document,
    questions: Vec<store::Question>,
    questions_error: Option<String>,
    topics: store::MeetingTopics,
    topics_error: Option<String>,
}

fn open_meeting(app: &App, id: String) -> Result<SavedMeeting> {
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

fn export_live_notes(app: &App, id: &str) -> Result<()> {
    let dir = store::folder(&app.root, id)?;
    let _guard = app.billing.lock().unwrap();
    store::export(&dir).map(|_| ())
}

fn save_topics(app: &App, id: String, memory: store::MeetingTopics) -> Result<()> {
    let dir = store::folder(&app.root, &id)?;
    let _guard = app.billing.lock().unwrap();
    store::save_topics(&dir, &memory)
}

fn name_voice(app: &App, id: &str, number: u64, name: &str) -> Result<()> {
    let dir = store::folder(&app.root, id)?;
    let slot = app.recording.lock().unwrap();
    let session = slot
        .as_ref()
        .filter(|s| s.meeting.id == id)
        .ok_or(crate::i18n::tr("Recording ended.", "Nagranie zakończone."))?;
    session.feed.lock().unwrap().name_voice(&dir, number, name)
}

fn correct_speaker(
    app: &App,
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

fn correct_words(
    app: &App,
    id: &str,
    changes: &[store::TranscriptTurn],
    expected: (&str, &[store::TranscriptTurn]),
) -> Result<()> {
    let dir = store::folder(&app.root, id)?;
    // Recognition may have replaced a provisional row or inserted an
    // interruption since the UI read its snapshot. Compare the entire
    // coupled range again under the writer lock before amending any row.
    let check = |text: &str, rows: &[store::TranscriptTurn]| -> Result<()> {
        for change in changes.iter().filter(|r| r.attribution.is_some()) {
            let at = |turns: &[store::TranscriptTurn]| {
                turns.iter().position(|r| r.turn_id == change.turn_id)
            };
            if let Some(old) = at(expected.1)
                && let Some(now) = at(rows)
                && expected.1[old] == rows[now]
                && expected.0.lines().nth(old) == text.lines().nth(now)
            {
                continue;
            }
            return Err(i18n::tr("The turn has changed.", "Wypowiedź uległa zmianie.").into());
        }
        for segment in changes.iter().filter_map(|r| r.resegment.as_ref()) {
            let range = |rows: &[store::TranscriptTurn]| {
                let first = rows
                    .iter()
                    .position(|r| Some(&r.turn_id) == segment.group.first())?;
                let last = rows
                    .iter()
                    .position(|r| Some(&r.turn_id) == segment.group.last())?;
                (first <= last).then_some(first..=last)
            };
            if let Some(old) = range(expected.1)
                && let Some(now) = range(rows)
                && expected.1[old.clone()] == rows[now.clone()]
                && expected
                    .0
                    .lines()
                    .skip(*old.start())
                    .take(old.count())
                    .eq(text.lines().skip(*now.start()).take(now.count()))
            {
                continue;
            }
            return Err(i18n::tr("The turn has changed.", "Wypowiedź uległa zmianie.").into());
        }
        Ok(())
    };
    let recording = app.recording.lock().unwrap();
    if let Some(session) = recording.as_ref().filter(|s| s.meeting.id == id) {
        let mut feed = session.feed.lock().unwrap();
        if changes
            .iter()
            .any(|r| r.resegment.is_some() || r.attribution.is_some())
        {
            check(&feed.transcript(), &feed.turns())?;
        }
        return feed.correct_words(&dir, changes);
    }
    let _guard = app.billing.lock().unwrap();
    let meeting = store::read(&dir)?;
    let doc = store::document(&dir)?;
    check(&doc.transcript, &doc.turns)?;
    let mut archive =
        quality::Archive::load(&dir, &doc.transcript, meeting.duration, &meeting.language)?;
    let before = archive.clone();
    archive.correct_words(changes);
    archive.commit(&dir, &before, &doc.transcript)
}

fn rename_meeting(app: &App, id: String, title: String) -> Result<()> {
    let dir = store::folder(&app.root, &id)?;
    let _guard = app.billing.lock().unwrap();
    store::rename_meeting(&dir, &title)
}

/// Remember the persisted Codex thread of a meeting. An active recording saves
/// its own copy of the meeting at Stop, so that copy needs the link as well.
fn link_codex(app: &App, id: &str, thread: &store::CodexThread) -> Result<()> {
    let dir = store::folder(&app.root, id)?;
    let mut recording = app.recording.lock().unwrap();
    if let Some(session) = recording.as_mut().filter(|s| s.meeting.id == id) {
        session.meeting.set_codex_thread(thread);
    }
    let _guard = app.billing.lock().unwrap();
    let mut meeting = store::read(&dir)?;
    meeting.set_codex_thread(thread);
    store::save(&dir, &meeting)
}

/// Save the meeting as Stop leaves it. Its copy was taken when the recording
/// started, so a thread linked since then exists only on disk.
fn save_stopped(app: &App, dir: &std::path::Path, meeting: &mut Meeting) -> Result<()> {
    let _guard = app.billing.lock().unwrap();
    if let Some(thread) = store::read(dir).ok().and_then(|m| m.codex_thread()) {
        meeting.set_codex_thread(&thread);
    }
    store::save(dir, meeting)
}

fn set_note_selection(
    app: &App,
    id: String,
    index: usize,
    part: store::NotePart,
    selected: bool,
) -> Result<()> {
    let dir = store::folder(&app.root, &id)?;
    let _guard = app.billing.lock().unwrap();
    store::set_note_selection(&dir, index, part, selected)
}

fn show_files(app: &App, id: Option<String>) -> Result<()> {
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
    engine: Option<cohere::Engine>,
    rolling: Option<quality::Rolling>,
    audio_file: String,
    settings: tokio::sync::watch::Sender<live::Settings>,
    additions: tokio::sync::mpsc::UnboundedSender<live::Lanes>,
    recorder: Recorder,
    meeting: Meeting,
    feed: live::Feed,
    worker: tokio::task::JoinHandle<()>,
}

fn accounts(app: &App) -> serde_json::Value {
    let start = Instant::now();
    let mut result = account_status();
    for account in ["personal", "work"] {
        result["chatgpt"][account] = chatgpt::status(&app.root, account);
    }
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
    serde_json::json!({"personal":status("personal"),"work":status("work"),"whisper":whisper::check().is_ok(),"cohere":cohere::check().is_ok(),"voices":voices::installed(),"nemotron":voices::enhanced(),"nemotron_timed":voices::timed_available()})
}

fn switch_audio(app: &App, id: String, ids: audio::Choices) -> Result<audio::Routes> {
    let [mic, system] = ids.each_ref().map(|group| !group.is_empty());
    let mut slot = app.recording.lock().unwrap();
    let s = slot
        .as_mut()
        .filter(|s| s.meeting.id == id)
        .ok_or(crate::i18n::tr("Meeting ended.", "Spotkanie zakończone."))?;
    let connected = s.feed.lock().unwrap().connected;
    let config = s.settings.borrow().clone();
    let lanes = live::open(
        &config,
        mic && !connected[0],
        system && !connected[1],
        Instant::now(),
    )?;
    s.recorder.select(ids)?;
    let mut c = s.feed.lock().unwrap();
    for (i, lane) in &lanes {
        c.connected[*i] = true;
        c.starting[*i] = matches!(lane, live::Lane::Remote(..));
    }
    drop(c);
    s.additions
        .send(lanes)
        .map_err(|_| crate::i18n::tr("Transcription finished.", "Zakończono transkrypcję."))?;
    Ok(s.recorder.routes())
}

fn live_settings(app: &App, id: String, next: live::Settings) -> Result<()> {
    let mut slot = app.recording.lock().unwrap();
    let s = slot
        .as_mut()
        .filter(|s| s.meeting.id == id)
        .ok_or(crate::i18n::tr("Meeting ended.", "Spotkanie zakończone."))?;
    let live::Settings {
        languages,
        keywords,
        polish_context,
        mic_boost,
        noise_reduction,
        delay,
        ..
    } = next;
    s.meeting.language = languages.join(", ");
    s.feed.lock().unwrap().languages = languages.clone();
    s.settings.send_if_modified(|current| {
        if current.languages == languages
            && current.keywords == keywords
            && current.polish_context == polish_context
            && current.mic_boost == mic_boost
            && current.noise_reduction == noise_reduction
            && current.delay == delay
        {
            return false;
        }
        current.languages = languages;
        current.keywords = keywords;
        current.polish_context = polish_context;
        current.mic_boost = mic_boost;
        current.noise_reduction = noise_reduction;
        current.delay = delay;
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
    let expanded = store::dialogue(&doc.transcript, &doc.turns);
    let feed = live::Captions::resume(doc.transcript, meeting.duration);
    feed.lock().unwrap().voices.reserve_labels(&expanded);
    feed.lock().unwrap().prefix_turns = doc.turns;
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
            || audio
                .with_extension("flac")
                .try_exists()
                .map_err(|e| e.to_string())?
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
        let devices: usize = audio::devices().channels.iter().map(Vec::len).sum();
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
        private_meeting: false,
        id: id.into(),
        context: "Projekt".into(),
        title: "Sprint".into(),
        duration: 59_800,
        language: "pl, en".into(),
        manual: "Moje notatki".into(),
        ..Default::default()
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
        "turns.json",
        "meeting.json",
        "costs.json",
        "Minuta-przed-0003.md",
        "Minuta-przed-0004.md",
    ] {
        fs::remove_file(dir.join(file)).unwrap();
    }
    fs::remove_dir(dir).unwrap();
}

fn default_meeting_title(start: chrono::NaiveDateTime) -> String {
    start
        .format(crate::i18n::tr(
            "Meeting %Y-%m-%d · %H:%M",
            "Spotkanie %d.%m · %H:%M",
        ))
        .to_string()
}

struct Recording {
    title: String,
    settings: live::Settings,
    ids: audio::Choices,
    teams: teams::Options,
    pair: Option<String>,
    resume: Option<String>,
    clicked: Instant,
    /// When the interface had checked and saved the settings.
    prepared: Instant,
}

/// Begin capture. The recognizer loads or connects afterwards while its audio
/// waits in order, so the opening words are neither lost nor delayed.
fn start(app: &App, recording: Recording) -> Result<String> {
    let Recording {
        title,
        settings,
        ids,
        teams,
        pair,
        resume,
        clicked,
        prepared,
    } = recording;
    let entered = Instant::now();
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
    let result = (|| {
        let [mic, system] = ids.each_ref().map(|group| !group.is_empty());
        if !mic && !system {
            return Err(audio::no_source());
        }
        let now = chrono::Local::now();
        let resuming = resume.is_some();
        let id = resume.unwrap_or_else(|| now.format("%Y%m%d%H%M%S%3f").to_string());
        let dir = store::folder(&app.root, &id)?;
        let (mut meeting, feed) = if resuming {
            previous(&dir, &id)?
        } else {
            let meeting = Meeting {
                private_meeting: settings.private_meeting,
                id: id.clone(),
                title: if title.trim().is_empty() {
                    default_meeting_title(now.naive_local())
                } else {
                    title.trim().to_owned()
                },
                language: settings.languages.join(", "),
                context: settings.context.clone(),
                manual: String::new(),
                duration: 0,
                ..Default::default()
            };
            (meeting, live::Feed::default())
        };
        if (meeting.private_meeting || settings.private_meeting)
            && !crate::cohere::local(&settings.model)
        {
            return Err(crate::i18n::tr(
                "Private meetings require local transcription.",
                "Spotkania prywatne wymagają lokalnej transkrypcji.",
            )
            .into());
        }
        meeting.private_meeting |= settings.private_meeting;
        if let Some(name) = pair {
            feed.lock().unwrap().set_pair(name.trim())?;
        }
        // Report a missing runtime, model or key before anything is recorded.
        let lanes = live::open(&settings, mic, system, clicked)?;
        let checked = Instant::now();
        let (tx, rx) = std::sync::mpsc::sync_channel(240);
        let (recorder, audio_file) = {
            // A follow-up may still be finishing. Snapshot its bill under the
            // same lock as update_bill, then activate the new segment.
            let mut slot = app.billing.lock().unwrap();
            let (path, report) = if resuming {
                let mut report = costs::Report::load_for_update(&dir)?;
                report.resume(&settings.model);
                (next_segment(&dir)?, report)
            } else {
                fs::create_dir(&dir).map_err(|e| e.to_string())?;
                (dir.join("audio.wav"), costs::Report::new(&settings.model))
            };
            let recorder = match Recorder::start(&path, ids, tx, app.echo.clone()) {
                Ok(r) => {
                    diagnostics::phase(
                        &dir,
                        serde_json::json!({"kind":"recording_start","resumed":resuming,
                            "prepare_ms":(prepared - clicked).as_millis() as u64,
                            "devices_ms":(entered - prepared).as_millis() as u64,
                            "check_ms":(checked - entered).as_millis() as u64,
                            "recorder_open_ms":checked.elapsed().as_millis() as u64,
                            "start_capture_ms":clicked.elapsed().as_millis() as u64}),
                    );
                    r
                }
                Err(e) => {
                    if !resuming {
                        let _ = fs::remove_dir(&dir);
                    }
                    return Err(e);
                }
            };
            if !resuming || meeting.private_meeting {
                store::save(&dir, &meeting)?;
            }
            *slot = Some((id.clone(), report));
            (
                recorder,
                path.file_name().unwrap().to_string_lossy().into_owned(),
            )
        };
        let engine = if settings.model == cohere::ID {
            // Set before the load, which clears it.
            feed.lock().unwrap().starting = [mic, system];
            Some(app.cohere.launch(&feed, &dir, clicked))
        } else {
            // Another recognizer may need the memory.
            app.cohere.clear();
            None
        };
        let preload = app.preload.lock().unwrap().take();
        if settings.voices && system && !settings.model.starts_with("gemini") {
            feed.lock().unwrap().preload = preload;
        }
        let (settings, updates) = tokio::sync::watch::channel(settings);
        let (additions, receiver) = tokio::sync::mpsc::unbounded_channel();
        {
            let mut c = feed.lock().unwrap();
            c.audio_file.clone_from(&audio_file);
            c.connected = [mic, system];
            if !cohere::local(&settings.borrow().model) {
                c.starting = [mic, system];
            }
        }
        // The lanes are ready before the worker takes the first packet.
        additions
            .send(lanes)
            .map_err(|_| crate::i18n::tr("No audio session.", "Brak sesji audio."))?;
        let worker = tokio::spawn(live::run(
            receiver,
            audio::Incoming {
                packets: rx,
                clock: recorder.clock(),
            },
            feed.clone(),
            dir,
            updates,
            teams,
            engine.clone(),
        ));
        *app.recording.lock().unwrap() = Some(Session {
            engine,
            rolling: None,
            audio_file,
            settings,
            additions,
            recorder,
            meeting,
            feed,
            worker,
        });
        Ok(id)
    })();
    *app.processing.lock().unwrap() = false;
    result
}

fn start_rolling(app: &std::sync::Arc<App>, id: &str) {
    let mut slot = app.recording.lock().unwrap();
    let Some(s) = slot.as_mut().filter(|s| s.meeting.id == id) else {
        return;
    };
    let id = id.to_owned();
    let dir = app.root.join(&id);
    let weak = std::sync::Arc::downgrade(app);
    s.rolling = Some(quality::Rolling::start(
        s.feed.clone(),
        dir.clone(),
        s.audio_file.clone(),
        s.settings.subscribe(),
        move |charge| {
            let Some(app) = weak.upgrade() else {
                return Ok(());
            };
            update_bill(&app, &dir, &id, |report| {
                report.rolling_astra(charge);
                Ok(())
            })
        },
    ));
}

/// The words of one revision. The window shares the turns with every request
/// it sends instead of copying them.
struct Transcript {
    text: String,
    turns: std::sync::Arc<Vec<store::TranscriptTurn>>,
    mixed_voices: std::collections::BTreeMap<u64, String>,
}

/// What the window reads eight times a second. The transcript comes only when
/// its revision changed.
struct Sample {
    status: serde_json::Value,
    transcript: Option<Transcript>,
}

impl Sample {
    /// Whether more than the gauges changed since the status on screen. Costs,
    /// waiting times and countdowns show whole seconds.
    fn repaints(&self, shown: &serde_json::Value) -> bool {
        const GAUGED: &[&str] = &[
            "ms",
            "levels",
            "costs",
            "audio_lane",
            "defer_turn",
            "remote_speech_end",
            "remote_processed",
            "agent_speaking",
            // Comes only with a new transcript.
            "suggestions",
        ];
        let second = |v: &serde_json::Value| v["ms"].as_u64().unwrap_or(0) / 1000;
        self.transcript.is_some()
            || second(shown) != second(&self.status)
            || self
                .status
                .as_object()
                .into_iter()
                .flatten()
                .any(|(key, value)| !GAUGED.contains(&key.as_str()) && shown[key] != *value)
    }
}

fn meter(app: &App, revision: u64, voice_revision: u64) -> Option<Sample> {
    let slot = app.recording.lock().unwrap();
    let s = slot.as_ref()?;
    let c = s.feed.lock().unwrap();
    let mut billing = app.billing.lock().unwrap();
    let (_, report) = billing.as_mut()?;
    report.audio(c.sent_ms);
    if c.recognition.commits != [0, 0] {
        report.recognition = Some(c.recognition.clone());
    }
    let elapsed = s.recorder.elapsed_ms();
    if let Some(rolling) = &s.rolling {
        rolling.tick(elapsed);
    }
    let audio_lane = s
        .rolling
        .as_ref()
        .and_then(|r| r.lane(&c, &s.audio_file, elapsed))
        .map(|from| serde_json::json!({"from":from}));
    let changed = revision != c.revision || voice_revision != c.voices.revision;
    let transcript = changed.then(|| Transcript {
        text: c.transcript(),
        turns: c.turns().into(),
        mixed_voices: c.mixed_voices(),
    });
    let status = serde_json::json!({
        "costs":report, "muted":c.mute.state,"starting":c.starting.contains(&true),
        "speaker":c.panel.last().map(|row|&row.name),
        "self_name":c.local_name(),
        "voices":c.voices.status,"voiceCount":c.voices.last_number(),"voiceRevision":c.voices.revision,
        "currentVoice":c.current_voice(elapsed),
        "voiceChoices":c.voice_choices(),"splitDeferred":c.voices.deferred,
        "suggestions":(revision!=c.revision).then(||c.discovery.candidates()),
        "mic_signal":s.recorder.mic_signal(),"audio_lane":audio_lane,
        "ms":s.meeting.duration.saturating_add(elapsed),"levels":s.recorder.levels(),"error":s.recorder.error().or_else(||c.warning()),
        "local_draft":s.settings.borrow().model == cohere::ID, "stable":c.stable,"defer_turn":c.defer_turn,
        "remote_speech_end":c.remote_speech_end.map(|t|t+c.offset_ms),
        "remote_processed":c.remote_processed.map(|t|t+c.offset_ms),
        "agent_speaking":c.agent_speaking(elapsed),
        "revision":c.revision,"interrupted":c.interrupted(),"preview":c.preview()
    });
    Some(Sample { status, transcript })
}

fn pause(app: &App, paused: bool) {
    if let Some(s) = app.recording.lock().unwrap().as_ref() {
        s.recorder.pause(paused);
        if let Some(activity) = &mut s.feed.lock().unwrap().agent_activity {
            *activity = Default::default();
        }
        if !paused {
            let elapsed = s.recorder.elapsed_ms();
            s.feed.lock().unwrap().voices.resumed(elapsed);
        }
    }
}

async fn stop(app: &App, manual: String) -> Result<serde_json::Value> {
    let Session {
        engine,
        rolling,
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
    let capture_stats = recorder.capture_stats();
    meeting.duration = meeting.duration.saturating_add(recorder.elapsed_ms());
    meeting.manual = manual;
    let audio = recorder.stop();
    let result = async {
        let dir = store::folder(&app.root, &meeting.id)?;
        diagnostics::capture(&dir, capture_stats);
        let save = save_stopped(app, &dir, &mut meeting);
        let rolling_error = if let Some(rolling) = rolling {
            // Persist the latest visible state before waiting on a remote
            // request. The stream and any late correction checkpoint again.
            feed.lock().unwrap().checkpoint(&dir);
            rolling.finish().await.err()
        } else {
            None
        };
        let path = dir.join(&audio_file);
        let compression = audio.is_ok().then(|| tokio::task::spawn_blocking(move || recording::compress(&path)));
        let streamed = worker.await;
        if let Some(engine) = engine {
            app.cohere.park(engine);
        }
        let transcript = live::finish_transcript(&feed, &dir).await;
        let c = std::mem::take(&mut *feed.lock().unwrap());
        let settings=_settings.borrow().clone();
        let mut compression_error = None;
        let mut file = audio_file;
        if let Some(task) = compression {
            match task.await.map_err(|e| e.to_string()).and_then(|r| r) {
                Ok(recording::Outcome::Empty) => {}
                Ok(recording::Outcome::Compressed { wav_kept }) => {
                    file = file.replace(".wav", ".flac");
                    if wav_kept {
                        compression_error = Some(crate::i18n::tr(
                            "FLAC saved. The original WAV could not be removed.",
                            "Zapisano FLAC. Nie udało się usunąć oryginalnego pliku WAV."
                        ).to_string());
                    }
                }
                Err(_) => compression_error = Some(crate::i18n::tr(
                    "Could not finish FLAC conversion. Kept the WAV recording.",
                    "Nie udało się zakończyć konwersji do FLAC. Zachowano nagranie WAV."
                ).to_string()),
            }
        }
        let use_speakers=settings.voices && voices::enhanced();
        let folder=dir.clone();
        let (c,quality)=tokio::task::spawn_blocking(move||{
            let result=quality::capture(&folder,&c,&file,&settings);
            (c,result)
        }).await.map_err(|e|e.to_string())?;
        let mut errors: Vec<_> = [
            save.err(),
            transcript,
            audio.err(),
            compression_error,
            streamed
                .err()
                .map(|_| crate::i18n::tr("Transcript save interrupted.", "Przerwano zapis transkrypcji.").to_string()),
            c.recognition_warning(false),
            rolling_error.clone(),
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
        let last_computer=c.spans.iter().filter_map(|(&(_,src),&(end,_))|(src==1).then_some(end)).max();
        let speakers=ready && use_speakers && last_computer.is_some();
        let live_track=speakers && last_computer.is_some_and(|end|voices::reusable(&c, end));
        Ok(serde_json::json!({"error":warning,"suggestions":c.discovery.candidates(),"quality":ready,"speakers":speakers,"live_track":live_track,"ms":meeting.duration,"astra_failed":rolling_error.is_some()}))
    }
    .await;
    *app.processing.lock().unwrap() = false;
    result
}

struct Request {
    snapshot: String,
    request_id: Option<String>,
    glossary: Vec<String>,
    account: String,
    model: String,
    mode: String,
    prompt: String,
    previous: String,
    question: String,
    extra: notes::Extra,
    reply_to: Option<usize>,
    topic_id: Option<String>,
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

/// Like update_bill, but a report that cannot be saved stays unchanged. The
/// caller keeps the charge and records it again later.
fn bill_once(
    app: &App,
    dir: &std::path::Path,
    id: &str,
    change: impl FnOnce(&mut costs::Report) -> Result<()>,
) -> Result<()> {
    let mut slot = app.billing.lock().unwrap();
    let Some((_, active)) = slot.as_mut().filter(|(meeting, _)| meeting == id) else {
        drop(slot);
        return update_bill(app, dir, id, change);
    };
    let mut next = active.clone();
    change(&mut next)?;
    next.save(dir)?;
    *active = next;
    Ok(())
}

fn record_timing(
    app: &App,
    id: String,
    mode: String,
    model: String,
    sample: costs::Sample,
) -> Result<()> {
    let dir = store::folder(&app.root, &id)?;
    update_bill(app, &dir, &id, |report| {
        report.record_timing(&mode, model.trim(), sample)
    })
}

struct AssistReply {
    text: String,
    suggested_title: Option<String>,
}

async fn assist(
    app: &App,
    id: String,
    request: &mut Request,
    on_delta: &ReplyStream<String>,
) -> std::result::Result<AssistReply, notes::Failure> {
    let dir = store::folder(&app.root, &id)?;
    if store::read(&dir)?.private_meeting {
        return Err(crate::i18n::tr("Private meeting", "Spotkanie prywatne")
            .to_owned()
            .into());
    }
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
    let key = notes::Account {
        root: &app.root,
        profile: &request.account,
    };
    if matches!(request.mode.as_str(), "summary" | "final" | "ask")
        && let Some(report) = costs::Report::load(&dir)
    {
        let mut measured = serde_json::to_value(report).map_err(|e| e.to_string())?;
        if let Some(tasks) = measured["tasks"].as_array_mut() {
            for task in tasks {
                if task["plan_calls"].as_u64().unwrap_or_default() > 0
                    && task["plan_equivalent"].is_null()
                {
                    task["plan_equivalent"] =
                        serde_json::json!(costs::PlanEstimate::from_task(task));
                }
                if let Some(input) = task["input"].as_u64().filter(|n| *n > 0)
                    && let Some(hit) = task["cached"].as_u64()
                {
                    task["input_cache_percent"] =
                        serde_json::json!((hit as f64 * 1000. / input as f64).round() / 10.);
                }
            }
        }
        request.extra.diagnostics["measured"] = measured;
    }
    if request.mode == "final" {
        let mut doc = store::document(&dir)?;
        if live::meeting_speech(&doc.transcript).trim().is_empty() {
            return Err(
                crate::i18n::tr("No meeting transcript.", "Brak transkrypcji spotkania.").into(),
            );
        }
        let mut seed = String::new();
        if let Some(draft) = request.extra.draft.take() {
            let speech = notes::speech(&doc.transcript, &doc.turns);
            if draft.tail(&speech).is_some() {
                doc.transcript =
                    notes::timed_speech(&doc.transcript, &doc.turns, draft.speech.lines().count());
                doc.turns.clear(); // Already expanded and timed.
                seed = draft.text;
            }
        }
        diagnostics::log_event(
            app,
            &id,
            serde_json::json!({"kind":"final_material","draft_used":!seed.is_empty(),"tail_bytes":doc.transcript.len()}),
        );
        if let Some(listener) = &request.extra.listener {
            let mut interrupted = false;
            let incomplete = listener.as_agent().is_some_and(|agent| {
                agent.recovery_pending()
                    || request
                        .extra
                        .delta
                        .as_ref()
                        .is_some_and(|delta| !quality::Agent::missing_layers(delta).is_empty())
            });
            if !doc.transcript.is_empty() || seed.is_empty() || incomplete {
                let current = store::document(&dir)?;
                let mut material = serde_json::json!({
                    "speech":notes::timed_speech(&current.transcript,&current.turns,0),
                    "terms":request.glossary,"note_style":request.extra.note_style,
                    "meeting_context":request.extra.meeting_context,"goal":request.extra.goal,
                    "user_notes":request.extra.manual
                });
                if listener.is_delta() {
                    material["state"] = serde_json::json!(request.extra.delta);
                    if !seed.is_empty() {
                        material["unseen"] = serde_json::json!(doc.transcript);
                    }
                }
                match listener
                    .reconcile(
                        app,
                        &dir,
                        &id,
                        material.to_string(),
                        request.extra.explicit_live_request,
                    )
                    .await
                {
                    Ok(note) => seed = note,
                    Err(error) => {
                        // Corrections at Stop can invalidate the draft. The
                        // accepted note is still the best one there is.
                        let kept = listener.session().and_then(|s| s.working_note());
                        // Until this recording has a note of its own, the one
                        // from earlier recordings still stands.
                        let previous = listener.session().and_then(|s| s.previous_note());
                        let agent = listener.as_agent();
                        let noted = if kept.is_some() {
                            agent.map(|agent| agent.noted())
                        } else if previous.is_some() {
                            match store::read(&dir)?.note_through {
                                Some(last) => Some(
                                    current
                                        .turns
                                        .iter()
                                        .map(|t| t.turn_id)
                                        .filter(|id| *id <= last)
                                        .collect(),
                                ),
                                None => agent.map(|agent| agent.previous().clone()),
                            }
                        } else {
                            None
                        };
                        let remaining = if let Some(noted) = noted {
                            notes::unnoted_speech(&current.transcript, &current.turns, &noted)
                        } else if seed.is_empty() {
                            notes::timed_speech(&current.transcript, &current.turns, 0)
                        } else {
                            doc.transcript
                        };
                        diagnostics::log_event(
                            app,
                            &id,
                            serde_json::json!({"kind":"final_interrupted","note_kept":kept.is_some(),
                                "previous_note":previous.is_some(),
                                "remaining_bytes":remaining.len()}),
                        );
                        let name = if agent.is_some() {
                            "Astra Agent"
                        } else {
                            "Astra Live"
                        };
                        seed = notes::interrupted(
                            &kept.unwrap_or(seed),
                            &previous.unwrap_or_default(),
                            name,
                            &error.message(),
                            &remaining,
                        );
                        interrupted = true;
                    }
                }
            }
            // A complete text draft can bypass reconciliation even when the
            // last attempts to deliver its clips failed.
            if let (Some(agent), Some(delta)) = (listener.as_agent(), &request.extra.delta) {
                agent.check_final_audio(app, &dir, &id, delta).await;
            }
            if listener
                .as_agent()
                .is_some_and(quality::Agent::recovery_pending)
                && let Some(session) = listener.session()
            {
                let warning = crate::i18n::tr(
                    "Astra analysis is incomplete. Some audio or note updates may be missing. Check the saved transcript.",
                    "Analiza Astry jest niepełna. Może brakować części weryfikacji nagrania lub zmian notatki. Sprawdź zapisany transkrypt.",
                );
                session.notify(warning.into());
                if !interrupted {
                    seed.push_str(&format!("\n\n> {warning}\n"));
                }
            }
            let suggested_title = notes::take_title(&mut seed);
            let _guard = app.billing.lock().unwrap();
            if let Some(session) = listener.session() {
                let saved = store::saved_summary(&dir)?;
                if session.conflicts(&saved) {
                    // The edited note stays in place, next to the new one.
                    let name = store::keep_generated(&dir, &seed)?;
                    session.kept_beside(&name);
                    store::export(&dir)?;
                    session.notify(localized_format!(
                        crate::i18n::current(),
                        "The saved note changed during recording and was kept. The new note is in {name}.",
                        "Zapisana notatka zmieniła się podczas nagrywania i została zachowana. Nowa notatka jest w {name}."
                    ));
                    return Ok(AssistReply {
                        text: String::from_utf8_lossy(&saved).into_owned(),
                        suggested_title,
                    });
                }
            }
            store::save_note(&dir, &seed)?;
            store::export(&dir)?;
            return Ok(AssistReply {
                text: seed,
                suggested_title,
            });
        }
        let material = store::final_material(&dir, &doc, &request.glossary)?;
        let mut text = notes::compose(&material, |mode, previous, part| {
            let previous = if previous.is_empty() {
                seed.clone()
            } else {
                previous
            };
            let (dir, id) = (&dir, &id);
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
                    report.record("final", model.trim(), reply.charge, reply.plan);
                    Ok(())
                })?;
                Ok(reply.text?)
            }
        })
        .await?;
        let suggested_title = notes::take_title(&mut text);
        let _billing = app.billing.lock().unwrap();
        store::save_note(&dir, &text)?;
        store::export(&dir)?;
        return Ok(AssistReply {
            text,
            suggested_title,
        });
    }
    if after {
        request.previous = store::document(&dir)?.summary;
    }
    // Remove whole rows before truncation, including the first partial line.
    let snapshot = live::meeting_speech(&request.snapshot);
    let max = match request.mode.as_str() {
        "hint" if request.model.starts_with("gemini-") => {
            24000 + snapshot.len().saturating_sub(24000) % 12000
        }
        "hint" => 6000,
        "ask" => notes::question_window(&request.model, snapshot.len()),
        _ => 24000,
    };
    let text = &snapshot[snapshot.ceil_char_boundary(snapshot.len().saturating_sub(max))..];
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
            merge_topics: None,
            request_id: request.request_id.clone(),
            at: chrono::Local::now().to_rfc3339(),
            model: request.model.trim().into(),
            question: request.question.clone(),
            answer: None,
            image: request.extra.image.is_some(),
            after,
            reply_to: request.reply_to,
            in_note: false,
            question_in_note: false,
            topic_id: request.topic_id.clone().or_else(|| {
                request
                    .reply_to
                    .and_then(|i| questions.get(i)?.topic_id.clone())
            }),
        };
        let index = store::reserve_question(&mut questions, entry)?;
        store::save_questions(&dir, &questions)?;
        Some(index)
    } else if text.trim().is_empty()
        && !(request.mode == "memory" && !request.extra.manual.trim().is_empty())
        && !(matches!(request.mode.as_str(), "hint" | "memory") && request.extra.has_interim())
    {
        return Err(crate::i18n::tr(
            "No speech to analyze yet.",
            "Jeszcze nie ma wypowiedzi do analizy.",
        )
        .into());
    } else {
        None
    };
    let task = request.mode.as_str();
    let mut reply = if let Some(listener) = &request.extra.listener {
        if asking && let Some(agent) = listener.as_agent() {
            agent.ask(app, &dir, &id, request, text).await?
        } else {
            listener.update(app, &dir, &id, request).await?
        }
    } else {
        notes::ask(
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
        .await?
    };
    let save_answer = if let (Some(index), Ok(answer)) = (question_index, &mut reply.text) {
        // A previous answer may have been added to the note during this request.
        let _guard = app.billing.lock().unwrap();
        let mut questions = store::questions(&dir)?;
        let entry = questions.get_mut(index).ok_or(crate::i18n::tr(
            "Question not found.",
            "Nie znaleziono pytania.",
        ))?;
        // Always strip the model marker. Only an explicit Ask privately choice outranks it.
        if let Some(topic) =
            notes::take_topic(answer, &request.extra.topics, &mut entry.merge_topics)
            && request.topic_id.is_none()
        {
            entry.topic_id = Some(topic);
        }
        entry.answer = Some(answer.clone());
        store::save_questions(&dir, &questions)
    } else {
        Ok(())
    };
    let mode = if after { "followup" } else { &request.mode };
    diagnostics::log_event(
        app,
        &id,
        serde_json::json!({
            "kind":"model_usage","mode":mode,"plan":reply.plan,
            "input_tokens":reply.charge.input,"cached_tokens":reply.charge.cached,"output_tokens":reply.charge.output
        }),
    );
    if reply.billed {
        // Counting it again would report a request that never happened.
    } else if !after
        && let Some(session) = request.extra.listener.as_ref().and_then(|l| l.session())
    {
        // The tools have already applied this update, so it cannot fail here.
        let charge = reply.charge.clone();
        if let Err(error) = bill_once(app, &dir, &id, |report| {
            report.record(mode, request.model.trim(), charge, reply.plan);
            Ok(())
        }) {
            session.owe(if asking { "ask" } else { "memory" }, reply.charge);
            session.notify(error);
        }
    } else {
        update_bill(app, &dir, &id, |report| {
            report.record(mode, request.model.trim(), reply.charge, reply.plan);
            Ok(())
        })?;
    }
    save_answer?;
    let response = reply.text.map(|text| AssistReply {
        text,
        suggested_title: None,
    });
    if asking && !after {
        let _billing = app.billing.lock().unwrap();
        store::export(&dir)?;
    }
    response.map_err(Into::into)
}

fn main() {
    desktop::run()
}

async fn quality_check(
    app: &App,
    id: String,
    expected: String,
    action: quality::Action,
    proofreader: Option<String>,
    speakers: bool,
    on_progress: ReplyStream<(usize, usize)>,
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
        if meeting.private_meeting
            && matches!(action, quality::Action::Astra { .. } | quality::Action::Repair { .. } | quality::Action::ApplyReview(_))
        {
            return Err(crate::i18n::tr("Private meeting", "Spotkanie prywatne").into());
        }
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
        let mut astra_warning = None;
        let mut cleanup_warning = false;
        let mut run_speakers = speakers;
        let astra = matches!(&action, quality::Action::Astra { .. } | quality::Action::ApplyReview(_));
        let action = if let quality::Action::Astra {
            backend,
            settings,
            checks,
            fallback_repair,
        } = action
        {
            costs::Report::load_for_update(&dir)?;
            match archive
                .transcribe_astra(
                    &dir,
                    &settings,
                    quality::AstraPass::Automatic(backend),
                    |n, count| {
                        let _ = on_progress.send((n, count));
                    },
                    |charge| {
                        update_bill(app, &dir, &id, |report| {
                            report.astra(charge, backend != quality::AstraBackend::Api);
                            Ok(())
                        })
                    },
                    &mut cleanup_warning,
                )
                .await
            {
                Ok(unresolved) => {
                    if unresolved > 0 {
                        astra_warning = Some(format!("{} {unresolved}",crate::i18n::tr(
                            "Kept the transcript for unclear speaker boundaries or invalid Astra responses. Affected intervals:",
                            "Zachowano transkrypcję przy niejasnej zmianie rozmówcy lub błędnej odpowiedzi Astry. Liczba fragmentów:"
                        )));
                    }
                    run_speakers &= backend == quality::AstraBackend::Rolling;
                    quality::Action::Inspect
                }
                Err(reason) => {
                    astra_warning = Some(format!(
                        "{} {reason}",
                        if backend == quality::AstraBackend::Rolling {crate::i18n::tr(
                            "Astra could not finish checking the recording. Kept the transcript and any completed corrections.",
                            "Astra nie ukończyła sprawdzania nagrania. Zachowano transkrypcję i wszystkie gotowe korekty."
                        )}else if archive.has_astra_results(){crate::i18n::tr(
                            "Kept completed Astra results. Using standard processing for the rest.",
                            "Zachowano gotowe wyniki Astry. Pozostałe wypowiedzi przetwarzam standardowo."
                        )}else{crate::i18n::tr(
                            "Astra transcription unavailable. Using standard processing.",
                            "Transkrypcja Astry niedostępna. Użyto standardowego przetwarzania."
                        )}
                    ));
                    if fallback_repair && backend != quality::AstraBackend::Rolling {
                        quality::Action::Repair {
                            settings,
                            latest: true,
                            checks,
                            id: None,
                        }
                    } else {
                        quality::Action::Inspect
                    }
                }
            }
        } else {
            action
        };
        match action {
            quality::Action::Inspect | quality::Action::FinishSpeakers => {}
            quality::Action::ImproveSpeakers => {
                let changed = archive
                    .improve_speakers(&dir, |n, count| {
                        let _ = on_progress.send((n, count));
                    })
                    .await?;
                if changed == 0 {
                    warning = Some(
                        crate::i18n::tr(
                            "No clearer speaker matches found.",
                            "Nie znaleziono pewniejszych dopasowań mówców.",
                        )
                        .into(),
                    );
                }
            }
            quality::Action::Repair {
                settings,
                latest,
                checks,
                id: turn,
            } => {
                costs::Report::load_for_update(&dir)?;
                warning = archive
                    .repair(
                        &dir,
                        settings.clone(),
                        latest.then_some(&checks),
                        turn,
                        |n, count| {
                            let _ = on_progress.send((n, count));
                        },
                        |ms| {
                            update_bill(app, &dir, &id, |report| {
                                report.repair(ms);
                                Ok(())
                            })
                        },
                    )
                    .await
                    .err();
                if latest
                    && warning.is_none()
                    && let Some(model) = proofreader.as_deref()
                {
                    warning = archive
                        .proofread(
                            (&before, &checks),
                            &dir,
                            &app.root,
                            &settings,
                            model,
                            |usage| {
                                update_bill(app, &dir, &id, |report| {
                                    match usage {
                                        quality::ProofUsage::Audio(ms) => report.repair(ms),
                                        quality::ProofUsage::Model(charge, plan) => {
                                            report.record("proofread", model.trim(), charge, plan)
                                        }
                                    }
                                    Ok(())
                                })
                            },
                        )
                        .await
                        .err();
                }
            }
            other => archive.edit(other)?,
        }
        if run_speakers
            && let Err(error) = archive
                .analyze_speakers(&dir, true, |n, count| {
                    let _ = on_progress.send((n, count));
                })
                .await
        {
            warning =
                Some(warning.map_or_else(|| error.clone(), |prior| format!("{prior} {error}")));
        }
        let _billing = app.billing.lock().unwrap();
        if astra && store::document(&dir)?.turns != doc.turns {
            return Err(crate::i18n::tr(
                "The transcript has changed. Reopen the meeting.",
                "Transkrypcja zmieniła się. Otwórz spotkanie ponownie.",
            )
            .into());
        }
        archive.commit(&dir, &before, &expected)?;
        if let (Some(prior), Some(current)) = (old_cost, costs::Report::load(&dir))
            && (prior.repair_ms != current.repair_ms || proofreader.is_some() || astra)
        {
            let path = dir.join("Minuta.md");
            if let Ok(md) = fs::read_to_string(&path)
                && let Some(updated) = prior.update_markdown(&md, &current)
            {
                store::replace(&path, updated)?;
            }
        }
        let mut view = archive.view();
        if let Some(message) = astra_warning {
            warning =
                Some(warning.map_or_else(|| message.clone(), |other| format!("{message} {other}")));
        }
        if cleanup_warning {
            let cleanup = crate::i18n::tr(
                "OpenAI file deletion was not confirmed. Uploads expire after one hour.",
                "Brak potwierdzenia usunięcia pliku z OpenAI. Pliki wygasają po godzinie.",
            );
            warning = Some(
                warning.map_or_else(|| cleanup.to_string(), |other| format!("{other} {cleanup}")),
            );
        }
        view["warning"] = serde_json::json!(warning);
        Ok(view)
    }
    .await;
    *app.processing.lock().unwrap() = false;
    result
}
