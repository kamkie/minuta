//! Technical diagnostics and a separate meeting timeline with hint proposals.
use crate::{App, store};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{LazyLock, mpsc},
};
use tokio::sync::oneshot;

/// One candidate in the original model order, with the first decisive ranking rule.
#[derive(Clone, serde::Serialize)]
pub struct HintDecision {
    pub index: usize,
    pub reason: &'static str,
    pub history: Option<usize>,
    pub related_candidate: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic_state: Option<&'static str>,
    pub expired_during_update: bool,
    #[serde(skip)]
    proposal: Value,
}

/// A cited caption was corrected after the model read it.
pub const SOURCE_CHANGED: &str = "source_changed";

impl HintDecision {
    pub fn outdated(&self) -> bool {
        self.reason == SOURCE_CHANGED
    }
    pub fn requested(&self) -> bool {
        self.proposal["requested"] == true
    }
    pub fn proposes(&self, text: &str) -> bool {
        self.proposal["text"] == text
    }
    pub fn selected(&self) -> bool {
        matches!(self.reason, "new" | "update" | "unchanged")
    }
    // A requested batch duplicate shares the selected card's wording.
    pub fn handled_request(&self) -> bool {
        self.selected()
            || matches!(
                self.reason,
                "dismissed_during_reply"
                    | "visible_duplicate"
                    | "update_pinned"
                    | "batch_duplicate"
            )
    }
    pub fn new(index: usize, item: &Value, reason: &'static str) -> Self {
        let mut proposal = json!({});
        for (key, limit) in [
            ("kind", 32),
            ("text", 600),
            ("why", 600),
            ("intent", 180),
            ("development", 480),
            ("experiment", 120),
            ("topic", 180),
            ("subject", 180),
        ] {
            if let Some(text) = item[key].as_str() {
                proposal[key] = json!(text.chars().take(limit).collect::<String>());
            }
        }
        for key in ["update", "qa", "ttl_s", "request_turn_id"] {
            if let Some(i) = item[key].as_u64() {
                proposal[key] = json!(i);
            }
        }
        if item["requested"] == true {
            proposal["requested"] = json!(true);
        }
        Self {
            index,
            reason,
            history: None,
            related_candidate: None,
            topic_state: None,
            expired_during_update: false,
            proposal,
        }
    }
    pub fn topic(&mut self, topic: &str) {
        if !topic.is_empty() {
            self.proposal["linked_topic"] = json!(topic.chars().take(180).collect::<String>());
        }
    }
}

#[derive(Clone, Default)]
pub struct HintTiming {
    request_id: u64,
    first_change_ms: u64,
    latest_change_ms: u64,
    request_start_ms: u64,
    start: Option<std::time::Instant>,
    pub first_visible_ms: Option<u64>,
    completed_ms: Option<u64>,
    pub proposed: usize,
    pub decisions: Vec<HintDecision>,
    pub shown: usize,
    pub previewed: usize,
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
            let event = json!({"kind":"hint_lifecycle","request_id":self.request_id,"manual":requested,"outcome":outcome,"proposed":self.proposed,"shown":self.shown,"previewed":self.previewed,"held":self.held,
                "hint_skip":self.hint_skip, "candidates":self.decisions,
                "first_change_ms":self.first_change_ms,"latest_change_ms":self.latest_change_ms,
                "request_start_ms":self.request_start_ms,"first_visible_ms":self.first_visible_ms,"completed_ms":self.completed_ms});
            let mut timeline = event.clone();
            for (index, decision) in self.decisions.iter().enumerate() {
                timeline["candidates"][index]["proposal"] = decision.proposal.clone();
            }
            let _ = enqueue(&dir, Some(event), Some(timeline));
        }
    }
}

enum Work {
    Write(
        PathBuf,
        Option<Value>,
        Option<Value>,
        oneshot::Sender<io::Result<()>>,
    ),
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
                    Work::Write(dir, diagnostic, meeting, ack) => {
                        let first = diagnostic.map_or(Ok(()), |row| append(&dir, "app.log", row));
                        let second =
                            meeting.map_or(Ok(()), |row| append(&dir, "meeting-events.jsonl", row));
                        let _ = ack.send(first.and(second));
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
    enqueue(dir, Some(event), None)
}

fn enqueue(
    dir: &Path,
    diagnostic: Option<Value>,
    meeting: Option<Value>,
) -> io::Result<oneshot::Receiver<io::Result<()>>> {
    let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let wrap = |event: Value| json!({"at":at,"version":crate::VERSION,"event":event});
    let (tx, rx) = oneshot::channel();
    WRITER
        .try_send(Work::Write(
            dir.into(),
            diagnostic.map(wrap),
            meeting.map(wrap),
            tx,
        ))
        .map_err(|_| io::Error::other("Log queue unavailable"))?;
    Ok(rx)
}

pub fn checkpoint(
    dir: &Path,
    lane: &str,
    reason: &'static str,
    prior: Option<u64>,
    threshold: u64,
) {
    let _ = queue(
        dir,
        json!({"kind":"responses_ws","event":"checkpoint","reason":reason,"stream_id":lane,"previous_input_tokens":prior,"threshold":threshold}),
    );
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

/// Time from the Start click, or from enabling a channel, until speech can be
/// recognized. A shared local model reports no source.
pub fn recognizer(
    dir: &Path,
    source: Option<usize>,
    since: std::time::Instant,
    ok: bool,
    reused: bool,
) {
    phase(
        dir,
        json!({"kind":"recognizer_ready","source":source,"ok":ok,"reused":reused,
            "recognizer_ready_ms":since.elapsed().as_millis() as u64}),
    );
}

/// Record a meeting phase. Only the fields known to `metadata` reach the log.
pub fn phase(dir: &Path, event: Value) {
    if let Some(row) = metadata(&event) {
        let _ = queue(dir, row);
    }
}

#[cfg(test)]
pub fn flush() {
    let (tx, rx) = mpsc::channel();
    WRITER.send(Work::Flush(tx)).unwrap();
    rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
}

const LIMIT: u64 = 2 * 1024 * 1024;

fn append(dir: &Path, name: &str, row: Value) -> io::Result<()> {
    let path = dir.join(name);
    if fs::metadata(&path).is_ok_and(|m| m.len() >= LIMIT) {
        // A viewer may temporarily hold the archive open on Windows.
        // Keep appending to the current file and retry rotation on the next event.
        let _ = fs::rename(&path, dir.join(format!("{name}.1")));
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
            | "stop_speakers"
            | "final_material"
            | "draft_superseded"
            | "finish_with_speakers"
            | "speaker_refinement_restarted"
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
            | "hint_expired"
            | "hint_withdrawn"
            | "astra_live"
            | "astra_agent"
            | "agent_audio"
            | "agent_steer"
            | "recording_start"
            | "recognizer_ready"
            | "model_usage"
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
        "clips",
        "timeout_streak",
        "topics",
        "reviews",
        "proposed",
        "shown",
        "pinned",
        "duration_ms",
        "cadence_s",
        "partial_chars",
        "tail_bytes",
        "partial_ms",
        "attempt",
        "warnings",
        "changes",
        "checks",
        "duplicates",
        "inactive",
        "quiet",
        "repeated",
        "history",
        "ttl_s",
        "input_tokens",
        "context_tokens",
        "cached_tokens",
        "output_tokens",
        "reply_bytes",
        "delta_fields",
        "addressed",
        "source",
        "prepare_ms",
        "devices_ms",
        "check_ms",
        "recorder_open_ms",
        "start_capture_ms",
        "recognizer_ready_ms",
    ] {
        if let Some(n) = event[field].as_u64() {
            out[field] = json!(n);
        }
    }
    for field in [
        "manual",
        "reuse_live",
        "draft_used",
        "billing_saved",
        "full_pass",
        "ok",
        "listening_enabled",
        "covered_follow_up",
        "plan",
        "finishing",
        "analysis",
        "priority",
        "resumed",
        "reused",
        "reset",
        "rebuilding",
        "compacted",
    ] {
        if let Some(b) = event[field].as_bool() {
            out[field] = json!(b);
        }
    }
    for (field, values) in [
        (
            "outcome",
            &["accepted", "timeout", "skipped", "unanswered", "error"][..],
        ),
        (
            "phase",
            &["discussion", "listening", "tangent", "waiting", "return"][..],
        ),
        (
            "mode",
            &[
                "memory", "hint", "summary", "digest", "final", "ask", "followup",
            ][..],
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
                "commentary",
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
        let marker = matches!(
            row["kind"].as_str(),
            Some("start" | "resume" | "pause" | "continue" | "stop")
        )
        .then(|| row.clone());
        let _ = enqueue(&dir, Some(row), marker);
    }
}

pub fn meeting_event(root: &Path, id: &str, event: Value) {
    if let Ok(dir) = store::folder(root, id) {
        let _ = enqueue(&dir, None, Some(event));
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
    fn meeting_events_rotate_and_keep_suggestions_out_of_diagnostics() {
        let root = tempfile::tempdir().unwrap();
        let id = "20250102030405000";
        let dir = root.path().join(id);
        fs::create_dir(&dir).unwrap();
        for name in ["app.log", "meeting-events.jsonl"] {
            fs::File::create(dir.join(name))
                .unwrap()
                .set_len(LIMIT)
                .unwrap();
        }
        let mut timing = HintTiming::start(47, 199065, None, 199065);
        timing.decisions.push(HintDecision::new(
            0,
            &json!({
                "kind":"reply","text":"Local proposal","topic":"item-4","intent":"explain",
                "question":"PRIVATE","prompt":"PRIVATE","key":"PRIVATE","qa":{"text":"PRIVATE"}
            }),
            "reply_suppressed",
        ));
        timing.decisions[0].topic_state = Some("covered");
        timing.record(root.path(), id, false, "filtered");
        flush();
        let log = fs::read_to_string(dir.join("app.log")).unwrap();
        let events = fs::read_to_string(dir.join("meeting-events.jsonl")).unwrap();
        assert!(
            log.contains("reply_suppressed")
                && !log.contains("Local proposal")
                && !log.contains("item-4")
        );
        assert!(
            events.contains("reply_suppressed")
                && events.contains("Local proposal")
                && events.contains("item-4")
        );
        assert!(!log.contains("PRIVATE") && !events.contains("PRIVATE"));
        let tech: Value = serde_json::from_str(&log).unwrap();
        let detailed: Value = serde_json::from_str(&events).unwrap();
        assert_eq!(tech["event"]["candidates"][0]["topic_state"], "covered");
        assert_eq!(tech["at"], detailed["at"]);
        assert_eq!(fs::metadata(dir.join("app.log.1")).unwrap().len(), LIMIT);
        assert_eq!(
            fs::metadata(dir.join("meeting-events.jsonl.1"))
                .unwrap()
                .len(),
            LIMIT
        );
        assert!(!root.path().join("app.log").exists());
    }

    #[test]
    fn blocked_rotation_keeps_the_current_log_writable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.log");
        fs::File::create(&path).unwrap().set_len(LIMIT).unwrap();
        fs::create_dir(dir.path().join("app.log.1")).unwrap();
        append(dir.path(), "app.log", json!({"kind":"stop"})).unwrap();
        assert!(fs::metadata(path).unwrap().len() > LIMIT);
    }

    #[test]
    fn board_diagnostics_keep_counts_and_history_links_without_meeting_text() {
        for event in [
            json!({"kind":"hint_expired","history":3,"ttl_s":45,"covered_follow_up":true}),
            json!({"kind":"model_usage","mode":"digest","billing_saved":false,"plan":true,"input_tokens":7100,"cached_tokens":6000,"output_tokens":2}),
            json!({"kind":"analysis_finished","request_id":4,"delta_fields":0,"reply_bytes":2,"addressed":0}),
        ] {
            let mut raw = event.clone();
            raw["text"] = json!("PRIVATE");
            assert_eq!(metadata(&raw), Some(event));
        }
    }

    #[test]
    fn agent_and_start_phases_reach_the_log_without_spoken_content() {
        let dir = tempfile::tempdir().unwrap();
        let events = [
            json!({"kind":"astra_agent","request_id":4,"turns":3,"clips":2,"ok":true,
                "outcome":"accepted","timeout_streak":0,"rebuilding":true,"compacted":false}),
            json!({"kind":"astra_agent","request_id":3,"turns":2,"clips":1,"ok":false,
                "outcome":"timeout","timeout_streak":2,"rebuilding":false,"compacted":true}),
            json!({"kind":"agent_audio","turns":2,"ok":false}),
            json!({"kind":"agent_steer","request_id":7,"ms":1200}),
            json!({"kind":"recording_start","resumed":false,"prepare_ms":12,"devices_ms":40,"check_ms":3,
                "recorder_open_ms":90,"start_capture_ms":145}),
            json!({"kind":"recognizer_ready","source":1,"ok":true,"recognizer_ready_ms":1650}),
        ];
        for event in &events {
            let mut raw = event.clone();
            for field in [
                "text",
                "transcript",
                "title",
                "error",
                "guidance",
                "reason",
                "mode",
            ] {
                raw[field] = json!("PRIVATE");
            }
            // Known names with the wrong type carry nothing either.
            raw["revision"] = json!("PRIVATE");
            raw["manual"] = json!({"text":"PRIVATE"});
            phase(dir.path(), raw);
        }
        phase(dir.path(), json!({"kind":"PRIVATE","ms":1}));
        recognizer(dir.path(), None, std::time::Instant::now(), false, false);
        flush();
        let log = fs::read_to_string(dir.path().join("app.log")).unwrap();
        assert!(!log.contains("PRIVATE"));
        let rows: Vec<Value> = log
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap()["event"].clone())
            .collect();
        assert_eq!(rows[..events.len()], events);
        let shared = &rows[events.len()];
        assert_eq!(rows.len(), events.len() + 1);
        assert_eq!(
            (&shared["ok"], &shared["source"]),
            (&json!(false), &Value::Null)
        );
        assert!(shared["recognizer_ready_ms"].is_u64());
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
