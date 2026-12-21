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

#[derive(Default)]
pub struct HintTiming {
    request_id: u64,
    first_change_ms: u64,
    latest_change_ms: u64,
    request_start_ms: u64,
    start: Option<std::time::Instant>,
    pub first_visible_ms: Option<u64>,
    completed_ms: Option<u64>,
    pub proposed: usize,
    pub shown: usize,
    pub held: bool,
    pub hint_skip: Option<&'static str>,
}
impl HintTiming {
    pub fn start(request_id: u64, ms: u64, wait: Option<u64>, latest: u64) -> Self {
        let first = ms.saturating_sub(wait.unwrap_or_default());
        Self {
            request_id,
            first_change_ms: first,
            latest_change_ms: latest.clamp(first, ms),
            request_start_ms: ms,
            start: Some(std::time::Instant::now()),
            ..Default::default()
        }
    }
    fn now(&self) -> u64 {
        self.request_start_ms + self.start.map_or(0, |t| t.elapsed().as_millis() as u64)
    }
    pub fn visible(&mut self) {
        if self.first_visible_ms.is_none() {
            self.first_visible_ms = Some(self.now());
        }
    }
    pub fn complete(&mut self) {
        self.completed_ms = Some(self.now());
    }
    pub fn record(&self, root: &Path, id: &str, requested: bool, outcome: &'static str) {
        if let Ok(dir) = store::folder(root, id) {
            let _ = queue(
                &dir,
                json!({"kind":"hint_lifecycle","request_id":self.request_id,"manual":requested,"outcome":outcome,"proposed":self.proposed,"shown":self.shown,"held":self.held,
                "hint_skip":self.hint_skip,
                "first_change_ms":self.first_change_ms,"latest_change_ms":self.latest_change_ms,
                "request_start_ms":self.request_start_ms,"first_visible_ms":self.first_visible_ms,"completed_ms":self.completed_ms}),
            );
        }
    }
}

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
        "version":crate::VERSION,"event":event});
    let (tx, rx) = oneshot::channel();
    WRITER
        .try_send(Work::Write(dir.into(), row, tx))
        .map_err(|_| io::Error::other("Log queue unavailable"))?;
    Ok(rx)
}

pub fn responses(dir: &Path, event: &'static str, lane: Option<&'static str>) {
    let _ = queue(
        dir,
        json!({"kind":"responses_ws","event":event,"stream_id":lane}),
    );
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

pub fn capture(dir: &Path, [mic, computer]: [crate::audio::CaptureStats; 2]) {
    let _ = queue(
        dir,
        json!({"kind":"capture_timing","mic":mic,"computer":computer}),
    );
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

// Provider errors can contain meeting text or URLs. Only log the fields below.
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
            | "audio_switched"
            | "audio_switch_failed"
            | "meter_failed"
            | "analysis_started"
            | "analysis_finished"
            | "analysis_invalid"
            | "analysis_failed"
            | "hint_skipped"
            | "hint_deferred"
            | "hint_requested"
            | "hint_started"
            | "hint_finished"
            | "hint_failed"
            | "hint_stale"
            | "hint_invalid"
            | "hint_filtered"
            | "hint_empty"
            | "hint_preview"
            | "hint_cleared"
            | "request_started"
            | "request_finished"
            | "request_failed"
    ) {
        return None;
    }
    let mut out = json!({"kind":kind});
    for field in [
        "ms",
        "revision",
        "request_id",
        "generation",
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
        (
            "reason",
            &[
                "quiet",
                "no_turn",
                "finishing",
                "overlap",
                "user_turn",
                "busy",
                "budget",
                "retry",
                "preview",
                "failed",
            ][..],
        ),
        (
            "trigger",
            &[
                "manual",
                "direct",
                "listening",
                "review",
                "review_followup",
                "automatic",
            ][..],
        ),
        ("provider", &["gemini", "openai", "claude", "whisper"][..]),
    ] {
        if let Some(s) = event[field].as_str().filter(|v| values.contains(v)) {
            out[field] = json!(s);
        }
    }
    Some(out)
}

pub fn log_event(app: &App, id: &str, event: Value) {
    if let Some(row) = metadata(&event)
        && let Ok(dir) = store::folder(&app.root, id)
    {
        let _ = queue(&dir, row);
    }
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
