//! Per-meeting diagnostics. Store timings, counters and fixed event codes only.
use crate::{App, store};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Write},
    path::Path,
    sync::Mutex,
};

static WRITER: Mutex<()> = Mutex::new(());
const LIMIT: u64 = 2 * 1024 * 1024;

fn append(dir: &Path, event: Value) -> io::Result<()> {
    let _guard = WRITER.lock().unwrap_or_else(|e| e.into_inner());
    let path = dir.join("app.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() >= LIMIT) {
        // A viewer may temporarily hold the archive open on Windows.
        // Keep appending to the current file and retry rotation on the next event.
        let _ = fs::rename(&path, dir.join("app.log.1"));
    }
    let row = json!({"at":chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis,true),
        "version":env!("CARGO_PKG_VERSION"),"event":event});
    let mut line = serde_json::to_vec(&row)?;
    line.push(b'\n');
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&line)
}

pub fn speech(dir: &Path, event: &'static str, source: usize, ms: u64, interim: bool) {
    let _ = append(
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
    let _ = append(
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

#[tauri::command]
pub async fn log_event(app: tauri::State<'_, App>, id: String, event: Value) -> store::Result<()> {
    let dir = store::folder(&app.root, &id)?;
    if let Some(row) = metadata(&event) {
        append(&dir, row).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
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
        append(dir.path(), row.clone()).unwrap();
        speech(dir.path(), "speech_renew", 1, 2345, true);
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
