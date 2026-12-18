//! Application and meeting diagnostics. Store timings, counters and fixed event codes only.
use crate::{App, store};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{LazyLock, mpsc},
};
use tokio::sync::oneshot;

enum Work {
    Write(PathBuf, Value, oneshot::Sender<io::Result<()>>),
    #[cfg(test)]
    Flush(mpsc::Sender<()>),
}

// One bounded queue serializes rotation and writes without blocking either audio lane.
static WRITER: LazyLock<mpsc::SyncSender<Work>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::sync_channel(256);
    let _ = std::thread::Builder::new()
        .name("minuta-log".into())
        .spawn(move || {
            for job in rx {
                match job {
                    Work::Write(dir, row, ack) => {
                        let _ = ack.send(append(&dir, row));
                    }
                    #[cfg(test)]
                    Work::Flush(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
    tx
});

fn queue(dir: &Path, event: Value) -> io::Result<oneshot::Receiver<io::Result<()>>> {
    let row = json!({"at":chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis,true),
        "version":env!("CARGO_PKG_VERSION"),"event":event});
    let (tx, rx) = oneshot::channel();
    WRITER
        .try_send(Work::Write(dir.into(), row, tx))
        .map_err(|_| io::Error::other("Log queue unavailable"))?;
    Ok(rx)
}

pub fn timing(root: &Path, kind: &'static str, start: std::time::Instant, count: Option<usize>) {
    if let Some(dir) = root.parent() {
        let _ = queue(
            dir,
            json!({"kind":kind,"duration_ms":start.elapsed().as_millis(),"count":count}),
        );
    }
}

#[cfg(test)]
pub fn flush() {
    let (tx, rx) = mpsc::channel();
    WRITER.send(Work::Flush(tx)).unwrap();
    rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
}

const LIMIT: u64 = 2 * 1024 * 1024;

fn append(dir: &Path, row: Value) -> io::Result<()> {
    let path = dir.join("app.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() >= LIMIT) {
        // A viewer may temporarily hold the archive open on Windows.
        // Keep appending to the current file and retry rotation on the next event.
        let _ = fs::rename(&path, dir.join("app.log.1"));
    }
    let mut line = serde_json::to_vec(&row)?;
    line.push(b'\n');
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&line)
}

pub fn speech(dir: &Path, event: &'static str, source: usize, ms: u64, interim: bool) {
    let _ = queue(
        dir,
        json!({"kind":event,"source":source,"ms":ms,"interim":interim}),
    );
}

pub fn connection(
    dir: &Path,
    source: usize,
    connected: bool,
    elapsed: std::time::Duration,
    interim: bool,
) {
    let kind = if connected {
        "speech_reconnected"
    } else {
        "speech_disconnected"
    };
    let _ = queue(
        dir,
        json!({"kind":kind,"source":source,"session_ms":elapsed.as_millis(),"interim":interim}),
    );
}

// Only these fields cross from the webview into the diagnostic file. In particular,
// errors from providers can quote meeting text or request URLs.
fn metadata(event: &Value) -> Option<Value> {
    let kind = event.get("kind")?.as_str()?;
    if !matches!(
        kind,
        "start"
            | "resume"
            | "pause"
            | "continue"
            | "stop"
            | "transcript"
            | "long_preview"
            | "speech_warning"
            | "meter_failed"
            | "analysis_started"
            | "analysis_finished"
            | "analysis_invalid"
            | "analysis_failed"
            | "hint_skipped"
            | "hint_started"
            | "hint_finished"
            | "hint_failed"
            | "hint_stale"
            | "hint_invalid"
            | "hint_filtered"
            | "hint_empty"
            | "hint_preview"
            | "hint_cleared"
            | "request_finished"
            | "request_failed"
    ) {
        return None;
    }
    let mut out = json!({"kind":kind});
    for field in [
        "ms",
        "revision",
        "turns",
        "topics",
        "reviews",
        "proposed",
        "shown",
        "pinned",
        "duration_ms",
        "cadence_s",
        "partial_chars",
        "partial_ms",
        "attempt",
        "warnings",
        "changes",
        "checks",
        "duplicates",
        "inactive",
        "quiet",
        "repeated",
    ] {
        if let Some(n) = event[field].as_u64() {
            out[field] = json!(n);
        }
    }
    for field in [
        "manual",
        "listening_enabled",
        "finishing",
        "analysis",
        "priority",
    ] {
        if let Some(b) = event[field].as_bool() {
            out[field] = json!(b);
        }
    }
    for (field, values) in [
        (
            "phase",
            &["discussion", "listening", "tangent", "waiting", "return"][..],
        ),
        (
            "mode",
            &["memory", "hint", "summary", "final", "ask", "followup"][..],
        ),
        ("reason", &["quiet", "no_turn", "finishing"][..]),
        ("provider", &["gemini", "openai", "claude", "whisper"][..]),
    ] {
        if let Some(s) = event[field].as_str().filter(|v| values.contains(v)) {
            out[field] = json!(s);
        }
    }
    Some(out)
}

#[cfg_attr(feature = "webview", tauri::command)]
pub async fn log_event(app: crate::State<'_, App>, id: String, event: Value) -> store::Result<()> {
    let dir = store::folder(&app.root, &id)?;
    if let Some(row) = metadata(&event) {
        queue(&dir, row)
            .map_err(|e| e.to_string())?
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_timings_live_outside_the_meeting_archive() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Spotkania");
        timing(&root, "history", std::time::Instant::now(), Some(4));
        flush();
        let row: Value =
            serde_json::from_slice(&fs::read(dir.path().join("app.log")).unwrap()).unwrap();
        assert_eq!(row["event"]["kind"], "history");
        assert_eq!(row["event"]["count"], 4);
        assert!(row["event"]["duration_ms"].is_u64());
        assert!(!root.exists());
    }

    #[test]
    fn blocked_rotation_keeps_the_current_log_writable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.log");
        fs::File::create(&path).unwrap().set_len(LIMIT).unwrap();
        fs::create_dir(dir.path().join("app.log.1")).unwrap();
        append(dir.path(), json!({"kind":"stop"})).unwrap();
        assert!(fs::metadata(path).unwrap().len() > LIMIT);
    }

    #[test]
    fn logs_only_known_metadata_and_rotates() {
        let dir = tempfile::tempdir().unwrap();
        let event = json!({"kind":"hint_finished","phase":"listening","shown":1,"manual":true,
            "reason":"PRIVATE ERROR","transcript":"PRIVATE TRANSCRIPT","provider":"PRIVATE KEY","ms":"PRIVATE"});
        let row = metadata(&event).unwrap();
        assert_eq!(
            row,
            json!({"kind":"hint_finished","phase":"listening","shown":1,"manual":true})
        );
        assert!(metadata(&json!({"kind":"PRIVATE"})).is_none());
        let file = dir.path().join("app.log");
        fs::File::create(&file).unwrap().set_len(LIMIT).unwrap();
        queue(dir.path(), row.clone())
            .unwrap()
            .blocking_recv()
            .unwrap()
            .unwrap();
        speech(dir.path(), "speech_renew", 1, 2345, true);
        flush();
        let text = fs::read_to_string(file).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(lines[0]["event"], row);
        assert_eq!(lines[1]["event"]["ms"], 2345);
        assert_eq!(
            fs::metadata(dir.path().join("app.log.1")).unwrap().len(),
            LIMIT
        );
    }
}
