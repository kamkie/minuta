//! One reader and one connection per live meeting. Only the board advances
//! the shared parent. A fork holds that parent until the server accepts it.
use super::{Duration, Value, events, json};
use crate::diagnostics::responses;
use futures_util::{SinkExt, StreamExt};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio::{
    sync::mpsc,
    time::{Instant, sleep_until, timeout},
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};

const ROLLOVER: Duration = Duration::from_secs(57 * 60);
const IDLE: Duration = Duration::from_secs(60);

fn cache_key(dir: &Path, body: &mut Value) {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use sha2::{Digest, Sha256};
    let meeting = Sha256::digest(dir.as_os_str().as_encoded_bytes());
    body["prompt_cache_key"] = json!(URL_SAFE_NO_PAD.encode(meeting));
}

#[derive(Clone, Copy)]
pub(super) struct Auth<'a> {
    pub key: &'a str,
    pub plan: bool,
    pub login: Option<[u8; 32]>,
}

#[derive(Clone, Default)]
pub struct Session {
    connection: Arc<Mutex<Option<Connection>>>,
    limit: Option<u64>,
    reset: Arc<Mutex<Option<&'static str>>>,
}

pub(super) fn lane(model: &str, mode: &str) -> Option<&'static str> {
    if super::provider(model) != "openai" {
        return None;
    }
    match mode {
        "memory" => Some("board"),
        "hint" => Some("hints"),
        "ask" => Some("ask"),
        _ => None,
    }
}

#[derive(Clone)]
enum Event {
    Text(String),
    Done(Value),
    Rejected(u16),
}
struct Request {
    lane: &'static str,
    task: String,
    body: Value,
    snapshot: Value,
    board: events::State,
    tx: mpsc::UnboundedSender<Event>,
    started: Instant,
    waiting: bool,
    continued: bool,
    replaying: bool,
    standalone: bool,
    limit: u64,
    streamed: bool,
    board_prefix: Option<String>,
    retried: bool,
    invalidate: Option<&'static str>,
}

struct Connection {
    credential: [u8; 32],
    owner: [u8; 32],
    dir: PathBuf,
    board: SharedBoard,
    plan: bool,
    sender: mpsc::UnboundedSender<Request>,
}

impl Session {
    pub fn with_limit(mut self, tokens: u64) -> Self {
        self.limit = Some(tokens);
        self
    }
    fn limit(&self) -> u64 {
        self.limit
            .filter(|n| *n > 0)
            .unwrap_or(crate::pricing::LONG_CONTEXT_INPUT)
            .min(crate::pricing::LONG_CONTEXT_INPUT)
    }
    // A response ID belongs to one socket. The committed board belongs to the login.
    fn channel(
        &self,
        auth: Auth<'_>,
        dir: &Path,
        connect: impl FnOnce(Option<&'static str>, SharedBoard) -> mpsc::UnboundedSender<Request>,
    ) -> mpsc::UnboundedSender<Request> {
        use sha2::{Digest, Sha256};
        let credential: [u8; 32] = Sha256::digest(auth.key.as_bytes()).into();
        let owner = auth.login.unwrap_or(credential);
        let mut current = self.connection.lock().unwrap();
        if let Some(active) = current.as_ref()
            && active.dir == dir
            && active.owner == owner
            && active.credential == credential
            && active.plan == auth.plan
            && !active.sender.is_closed()
        {
            return active.sender.clone();
        }
        let reason = current.as_ref().map(|active| {
            if active.plan != auth.plan {
                "billing_changed"
            } else if active.credential != credential {
                "credential_changed"
            } else {
                "worker_ended"
            }
        });
        // Move only completed history. An old worker finishing later cannot mutate the new chain.
        let prior = current
            .as_ref()
            .filter(|c| c.dir == dir && c.plan == auth.plan && c.owner == owner)
            .and_then(|c| c.board.lock().unwrap().take())
            .map(Parent::detached);
        let board = Arc::new(Mutex::new(prior));
        let sender = connect(reason, board.clone());
        *current = Some(Connection {
            credential,
            owner,
            dir: dir.into(),
            board,
            plan: auth.plan,
            sender: sender.clone(),
        });
        sender
    }

    // A reply may finish on the wire and subsequently fail local validation.
    pub fn detach(&self) {
        if let Some(c) = self.connection.lock().unwrap().as_ref()
            && let Some(p) = c.board.lock().unwrap().as_mut()
        {
            p.id.clear();
            responses(&c.dir, "transient_error", Some("board"));
        }
    }

    pub fn invalidate(&self, reason: &'static str) {
        *self.reset.lock().unwrap() = Some(reason);
        if let Some(c) = self.connection.lock().unwrap().as_ref() {
            *c.board.lock().unwrap() = None;
        }
    }

    // A failed handshake can route this turn over HTTP. Reuse the same journal so
    // both the outage and the return to WebSocket preserve the board prefix.
    pub(super) fn http_request(
        &self,
        auth: Auth<'_>,
        dir: &Path,
        lane: &'static str,
        body: &mut Value,
        turns: &[Value],
    ) -> Option<HttpTurn> {
        use sha2::{Digest, Sha256};
        let credential: [u8; 32] = Sha256::digest(auth.key.as_bytes()).into();
        let board = self
            .connection
            .lock()
            .unwrap()
            .as_ref()
            .filter(|c| {
                c.dir == dir && c.plan == auth.plan && c.owner == auth.login.unwrap_or(credential)
            })
            .map(|c| c.board.clone())?;
        let mut r = Request::new(lane, body, turns, mpsc::unbounded_channel().0);
        r.limit = self.limit();
        r.invalidate = self.reset.lock().unwrap().take();
        {
            let mut saved = board.lock().unwrap();
            r.checkpoint(&mut saved, dir);
            if lane == "board" {
                r.prepare(saved.as_ref(), true);
            } else {
                // A compacted board plus the socket's recent turns can omit older
                // speech. Keep the original question, transcript and attachments.
                let previous = saved.as_ref().filter(|p| {
                    p.model == r.body["model"]
                        && p.snapshot.get("private_direction")
                            == r.snapshot.get("private_direction")
                })?;
                let mut input = previous.history.clone();
                input.push(json!({"role":"developer","content":r.task}));
                match body["input"].take() {
                    Value::Array(items) => input.extend(items),
                    text => input.push(json!({"role":"user","content":text})),
                }
                r.replaying = true;
                r.body["input"] = Value::Array(input);
            }
        }
        cache_key(dir, body);
        body["input"] = r.body["input"].take();
        body["instructions"] = r.body["instructions"].take();
        Some(HttpTurn { request: r, board })
    }

    #[cfg(test)]
    pub(crate) fn plan_request(&self, mode: &str, key: &str, dir: &Path, body: &mut Value) -> bool {
        let auth = Auth {
            key,
            plan: true,
            login: None,
        };
        let turns: Value = serde_json::from_str(body["input"].as_str().unwrap()).unwrap();
        if mode == "memory" {
            self.channel(auth, dir, |_, _| mpsc::unbounded_channel().0);
        }
        let Some(http) = self.http_request(
            auth,
            dir,
            lane("gpt-6.1-terra", mode).unwrap(),
            body,
            turns["transcript"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default(),
        ) else {
            return false;
        };
        let expanded = http.expanded();
        http.complete(body, &json!({"status":"completed"}));
        expanded
    }

    // Start the handshake during speech. The first request still selects
    // its current credential and controls what is sent to the model.
    pub async fn warm(&self, dir: PathBuf, profile: String) {
        let Some(root) = dir.parent() else { return };
        let (key, login) = match crate::chatgpt::credentials(root, &profile, false).await {
            Ok(Some((token, login))) => (token, Some(login)),
            Ok(None) => match crate::live::provider_key("openai", &profile) {
                Ok(key) => (key, None),
                Err(_) => return,
            },
            Err(_) => return,
        };
        self.connect(
            Auth {
                key: key.trim(),
                plan: login.is_some(),
                login,
            },
            &dir,
        );
    }

    fn connect(&self, auth: Auth<'_>, dir: &Path) -> mpsc::UnboundedSender<Request> {
        self.channel(auth, dir, |reason, board| {
            if let Some(reason) = reason {
                responses(dir, reason, None);
            }
            let (tx, rx) = mpsc::unbounded_channel();
            tokio::spawn(run(
                rx,
                dir.into(),
                auth.key.into(),
                auth.plan,
                "wss://api.openai.com/v1/responses".into(),
                ROLLOVER,
                board,
            ));
            tx
        })
    }

    pub(super) async fn send(
        &self,
        auth: Auth<'_>,
        dir: &Path,
        lane: &'static str,
        body: &Value,
        turns: &[Value],
        on_delta: &impl Fn(&str),
    ) -> Result<Option<Value>, super::Failure> {
        let tx = self.connect(auth, dir);
        let (reply, mut rx) = mpsc::unbounded_channel();
        let mut request = Request::new(lane, body, turns, reply);
        request.limit = self.limit();
        request.invalidate = self.reset.lock().unwrap().take();
        let _ = tx.send(request);
        let mut partial = false;
        while let Some(event) = rx.recv().await {
            match event {
                Event::Text(s) => {
                    partial = true;
                    on_delta(&s);
                }
                Event::Done(result) => {
                    return Ok(Some(result));
                }
                Event::Rejected(status) => {
                    return Err(super::Failure::provider(status, "OpenAI", auth.plan));
                }
            }
        }
        // Never concatenate a second answer onto a partially published reply.
        if partial {
            return Err(super::Failure::Transient(
                crate::i18n::tr(
                    "Lost the connection to OpenAI.",
                    "Przerwano połączenie z OpenAI.",
                )
                .into(),
            ));
        }
        responses(dir, "http_fallback", Some(lane));
        Ok(None)
    }
}

// Forks inherit the board, never the preceding hint. Keep the full snapshot
// for a missing-parent retry and only elide data known to that board.
fn compact_hint(data: &mut Value, prev: &Value) {
    let Some(g) = data["guidance"].as_object_mut() else {
        return;
    };
    if let Some(minuta) = g.get_mut("minuta").and_then(Value::as_object_mut) {
        minuta.remove("elapsed_ms");
        if let Some(models) = minuta.get_mut("models").and_then(Value::as_array_mut) {
            for model in models {
                if let Some(m) = model.as_object_mut() {
                    m.remove("last_ms");
                }
            }
        }
        minuta.retain(|key, value| prev["guidance"]["minuta"].get(key) != Some(value));
    }
    if let Some(items) = g.get_mut("current").and_then(Value::as_array_mut) {
        for h in items {
            if let Some(h) = h.as_object_mut() {
                h.remove("remaining_s");
                h.remove("ttl_s");
                h.remove("why");
            }
        }
    }
    if let Some(items) = g.get_mut("resolved").and_then(Value::as_array_mut) {
        for item in items {
            if let Some(h) = item.as_object_mut() {
                h.remove("exact");
                if h.get("intent")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
                {
                    h.remove("text");
                }
            }
        }
    }
    if let (Some(active), Some(current)) = (
        prev["active_hints"].as_array(),
        g.get("current").and_then(Value::as_array),
    ) && active.len() == current.len()
        && active.iter().zip(current).all(|(a, b)| {
            a["index"] == b["index"] && a["text"] == b["text"] && a["intent"] == b["intent"]
        })
    {
        g.remove("current");
    }
    g.retain(|_, v| {
        !(v.is_null() || v == false || v == "" || v.as_object().is_some_and(|o| o.is_empty()))
    });
    if let Some(history) = data["recent_hints"].as_array_mut() {
        let older = history.len().saturating_sub(2);
        for entry in &mut history[..older] {
            if let Some((_, key)) = entry
                .as_str()
                .and_then(|s| s.strip_suffix(']'))
                .and_then(|s| s.rsplit_once(" ["))
            {
                *entry = json!(format!("[{key}]"));
            }
        }
    }
}

fn compact(lane: &str, data: &mut Value, prev: &Value) {
    let old = prev["transcript"].as_array().unwrap();
    // The local recovery snapshot may predate the most recent checkpoint.
    // A hint inherits only this chain. Keep changed and newly appended turns.
    let floor = if lane == "hints" {
        old.iter().filter_map(|t| t["index"].as_u64()).min()
    } else {
        None
    };
    data["transcript"].as_array_mut().unwrap().retain(|t| {
        t["index"]
            .as_u64()
            .zip(floor)
            .is_none_or(|(index, start)| index >= start)
            && !old.contains(t)
    });
    if lane == "hints" {
        compact_hint(data, prev);
    }
    // The parent already contains earlier topics. Send just local changes,
    // including assigned IDs and manual removals.
    if let Some(old) = prev["topics"].as_array()
        && let Some(topics) = data["topics"].as_array_mut()
    {
        let removed = old
            .iter()
            .filter_map(|t| t["id"].as_str())
            .filter(|id| !topics.iter().any(|t| t["id"] == *id))
            .collect::<Vec<_>>();
        topics.retain(|t| !old.contains(t));
        if topics.is_empty() {
            data.as_object_mut().unwrap().remove("topics");
        }
        if !removed.is_empty() {
            data["removed_topic_ids"] = json!(removed);
        }
    }
    data.as_object_mut().unwrap().remove("context");
    data.as_object_mut().unwrap().remove("highlights");
    for name in [
        "previous",
        "goal",
        "[My note]",
        "requirements",
        "active_hints",
    ] {
        if data[name] == prev[name] {
            data.as_object_mut().unwrap().remove(name);
        }
    }
}

pub(super) struct HttpTurn {
    request: Request,
    board: SharedBoard,
}
impl HttpTurn {
    pub(super) fn expanded(&self) -> bool {
        self.request.replaying
    }
    pub(super) fn complete(mut self, body: &Value, result: &Value) {
        if self.request.lane == "board" && result["status"] == "completed" {
            self.request.body["input"] = body["input"].clone();
            self.request
                .commit(&mut self.board.lock().unwrap(), result, None);
        }
    }
}

type SharedBoard = Arc<Mutex<Option<Parent>>>;
struct Parent {
    history: Vec<Value>,
    id: String,
    model: String,
    task: String,
    input_tokens: u64,
    snapshot: Value,
    board: events::State,
}
impl Parent {
    fn detached(mut self) -> Self {
        self.id.clear();
        self
    }
}

impl Request {
    fn new(
        lane: &'static str,
        body: &Value,
        turns: &[Value],
        tx: mpsc::UnboundedSender<Event>,
    ) -> Self {
        let mut body = body.clone();
        let mut input = body["input"].take();
        let mut snapshot: Value = serde_json::from_str(
            input
                .as_str()
                .or_else(|| input[0]["content"][0]["text"].as_str())
                .unwrap(),
        )
        .unwrap();
        snapshot["transcript"] = json!(turns);
        if input.is_string() {
            input = json!([{"role":"user","content":[{"type":"input_text"}]}]);
        }
        // Retain the original request outside this copy for HTTP recovery.
        let instructions = body["instructions"].as_str().unwrap_or_default();
        let mut task = instructions
            .strip_prefix(super::MEETING_INSTRUCTIONS)
            .unwrap_or(instructions)
            .trim_start_matches('\n')
            .to_owned();
        if lane == "hints" && snapshot["guidance"]["direct"] == true {
            task.push_str("\nTreat a short follow-up adding a new detail after Ja's acknowledgment as a request for confirmation, even without a question mark. Give a reply cue that explicitly addresses the new detail.");
        }
        input.as_array_mut().unwrap().insert(
            0,
            json!({"role":"developer","content":[{"type":"input_text"}]}),
        );
        body["instructions"] = json!(super::MEETING_INSTRUCTIONS);
        body["input"] = input;
        body.as_object_mut().unwrap().remove("stream");
        body["type"] = json!("response.create");
        body["stream_id"] = json!(lane);
        Self {
            lane,
            task,
            body,
            snapshot,
            board: events::State::default(),
            tx,
            started: Instant::now(),
            waiting: false,
            continued: false,
            replaying: false,
            standalone: false,
            limit: crate::pricing::LONG_CONTEXT_INPUT,
            streamed: false,
            board_prefix: None,
            retried: false,
            invalidate: None,
        }
    }
    fn checkpoint(&mut self, saved: &mut Option<Parent>, dir: &Path) {
        let lane = self.lane;
        let prior = saved.as_ref().map(|p| p.input_tokens);
        let threshold = lane == "board" && prior.is_some_and(|n| n >= self.limit);
        let model_changed = lane == "board"
            && saved
                .as_ref()
                .is_some_and(|p| p.model != self.body["model"]);
        if let Some(reason) = self
            .invalidate
            .take()
            .or(model_changed.then_some("model_changed"))
            .or(threshold.then_some("input_tokens"))
        {
            *saved = None;
            crate::diagnostics::checkpoint(dir, lane, reason, prior, self.limit);
        }
    }
    fn commit(&mut self, parent: &mut Option<Parent>, result: &Value, response_id: Option<&str>) {
        // An invalidation may have discarded the prefix during a streamed response.
        // Never install a delta as a complete replacement for that missing prefix.
        if (self.continued || self.replaying) && parent.is_none() {
            return;
        }
        let id = response_id.unwrap_or_default();
        let input = result["usage"]["input_tokens"].as_u64().unwrap_or_default();
        // The board's local recovery window moves forward. Keep an
        // index of older turns this chain already contains so a
        // broader question window sends only the missing speech.
        let mut history = Vec::new();
        if (self.continued || self.replaying)
            && let Some(mut old) = parent.take()
        {
            if self.continued {
                history = old.history;
            }
            let current = self.snapshot["transcript"].as_array_mut().unwrap();
            if let Some(first) = current.first().and_then(|t| t["index"].as_u64()) {
                current.extend(
                    old.snapshot["transcript"]
                        .as_array_mut()
                        .unwrap()
                        .drain(..)
                        .filter(|t| t["index"].as_u64().is_some_and(|i| i < first)),
                );
            }
        }
        self.board.completed(result);
        // A replay frame already contains its whole prefix. Commit exactly once,
        // including the model's original output items, after completion.
        history.append(self.body["input"].as_array_mut().unwrap());
        if let Some(items) = result["output"].as_array() {
            for item in items {
                if item["type"] == "reasoning"
                    && item["encrypted_content"].as_str().is_none_or(str::is_empty)
                {
                    continue;
                }
                let mut output = item.clone();
                if let Some(fields) = output.as_object_mut() {
                    fields.remove("id");
                }
                history.push(output);
            }
        }
        *parent = Some(Parent {
            history,
            id: id.into(),
            model: self.body["model"].as_str().unwrap().into(),
            task: std::mem::take(&mut self.task),
            input_tokens: input,
            snapshot: self.snapshot.take(),
            board: std::mem::take(&mut self.board),
        });
    }
    fn frame(&mut self, parent: Option<&Parent>) -> Message {
        self.prepare(parent, false);
        Message::Text(self.body.to_string().into())
    }
    fn prepare(&mut self, parent: Option<&Parent>, http: bool) {
        let parent = parent.filter(|p| {
            self.body["model"] == p.model
                && (self.lane == "board"
                    || self.snapshot.get("private_direction")
                        == p.snapshot.get("private_direction"))
        });
        self.continued = !http && parent.is_some_and(|p| !p.id.is_empty());
        self.replaying = parent.is_some() && !self.continued;
        self.board_prefix = (self.lane == "board"
            && self.snapshot["guidance"]["live_hints"] == true)
            .then(String::new);
        self.waiting = self.continued && self.lane != "board";
        self.started = Instant::now();
        self.body["previous_response_id"] = json!(parent.filter(|_| self.continued).map(|p| &p.id));
        if self.lane == "board" {
            let (board, mut input) =
                events::batch(&self.snapshot, parent.map(|p| (&p.snapshot, &p.board)));
            self.board = board;
            if parent.is_none_or(|p| p.task != self.task) {
                let mut task = self.task.clone();
                if parent.is_none() && self.snapshot["guidance"]["live_hints"].is_null() {
                    task = format!(
                        "Only for a future HINT request, use this protocol:\n{}\nEnd of HINT protocol. Current task: board update.\n{task}",
                        super::HINT_PROTOCOL
                    );
                }
                task.push_str(events::SCHEMA);
                input.insert(
                    0,
                    json!({"role":"developer","content":[{"type":"input_text","text":task}]}),
                );
            }
            if let Some(previous) = parent.filter(|_| self.replaying) {
                input.splice(0..0, previous.history.iter().cloned());
            }
            self.body["input"] = Value::Array(input);
            return;
        }
        let task = match parent {
            Some(p) if self.lane == "hints" => {
                let task = self.task.replacen(super::HINT_PROTOCOL,
                    "HINT request. Apply the HINT protocol. Use active_hints as current if unchanged. Latest guidance replaces prior flags.",1);
                if p.task.contains(super::RESOLUTION_RULES) {
                    task.replacen(super::RESOLUTION_RULES, "", 1)
                } else {
                    task
                }
            }
            _ => self.task.clone(),
        };
        let instructions =
            json!({"role":"developer","content":[{"type":"input_text","text":task}]});
        let mut data = self.snapshot.clone();
        if let Some(parent) = parent {
            compact(self.lane, &mut data, &parent.snapshot);
        }
        // Preserve the final user content block (including any image) on
        // retries. Rebuild all preceding records from the current snapshot.
        let input = self.body["input"].as_array_mut().unwrap();
        let mut current = input.pop().unwrap();
        input.clear();
        if let Some(previous) = parent.filter(|_| self.replaying) {
            input.extend(previous.history.iter().cloned());
        }
        input.push(instructions);
        let mut records = super::board::messages(data);
        current["content"][0]["text"] = records.pop().unwrap()["content"].take();
        input.extend(records);
        input.push(current);
    }
}

#[derive(Default)]
struct Lanes {
    plan: bool,
    queued: VecDeque<Request>,
    active: HashMap<&'static str, Request>,
    parent: SharedBoard,
}

impl Lanes {
    fn next(&mut self) -> Option<Request> {
        // The direct ChatGPT route sends untagged events. Only one request
        // can own the reader at a time, including private question forks.
        if self.plan && !self.active.is_empty() {
            return None;
        }
        let i = self.queued.iter().position(|r| {
            !self.active.contains_key(r.lane)
                && (r.lane != "board" || !self.active.values().any(|a| a.waiting))
        })?;
        self.queued.remove(i)
    }
    fn reject(&mut self, event: Event) {
        for request in self
            .active
            .drain()
            .map(|(_, r)| r)
            .chain(self.queued.drain(..))
        {
            let _ = request.tx.send(event.clone());
        }
    }
    fn event(&mut self, mut e: Value, dir: &Path) -> bool {
        if super::plan_limit(&e["response"]) {
            self.reject(Event::Done(e["response"].take()));
            return false;
        }
        if super::plan_limit(&e) {
            self.reject(Event::Done(e));
            return false;
        }
        let id = if self.plan {
            self.active.keys().next().copied()
        } else {
            e["stream_id"].as_str()
        };
        let status = e["status"].as_u64().or_else(|| e["status_code"].as_u64());
        if let Some(code @ (401 | 403 | 429)) = status {
            let rejection = Event::Rejected(code as u16);
            let Some(id) = id else {
                self.reject(rejection);
                return false;
            };
            if let Some(request) = self.active.remove(id) {
                let _ = request.tx.send(rejection);
            }
            return true;
        }
        let Some(id) = id else {
            return e["type"] != "error";
        };
        let Some(r) = self.active.get_mut(id) else {
            return true;
        };
        let lane = r.lane;
        r.started = Instant::now();
        match e["type"].as_str() {
            Some("response.in_progress") => {
                if r.waiting {
                    responses(dir, "fork_hit", Some(lane));
                    r.waiting = false;
                }
            }
            Some("response.output_text.delta") => {
                if let Some(s) = e["delta"].as_str().filter(|s| !s.is_empty()) {
                    if lane == "board" {
                        // An incomplete JSON prefix has no visible effect. Keep it local
                        // so a reconnect can still replay the request from its snapshot.
                        let Some(prefix) = &mut r.board_prefix else {
                            return true;
                        };
                        let from = prefix.len();
                        prefix.push_str(s);
                        if let Some(items) = super::streamed_hints(prefix, from) {
                            if !items.is_empty() {
                                r.streamed = true;
                                let _ = r.tx.send(Event::Text(std::mem::take(prefix)));
                            }
                            r.board_prefix = None;
                        }
                    } else {
                        r.streamed = true;
                        let _ = r.tx.send(Event::Text(s.into()));
                    }
                }
            }
            Some("response.completed" | "response.failed" | "response.incomplete" | "error") => {
                let mut r = self.active.remove(lane).unwrap();
                let result = e["response"].take();
                let code = e["error"]["code"]
                    .as_str()
                    .or_else(|| result["error"]["code"].as_str())
                    .or_else(|| e["code"].as_str());
                let overflow =
                    code == Some("context_length_exceeded") && (r.continued || r.replaying);
                let rejected = r.replaying
                    && (status == Some(400) || code == Some("invalid_encrypted_content"));
                let missing = overflow
                    || rejected
                    || code == Some("previous_response_not_found") && r.continued;
                let mut parent = self.parent.lock().unwrap();
                // Losing the remote reference does not invalidate completed local turns.
                // A private reply consumes the plan connection's only ID, never the board.
                if (overflow || rejected) && lane == "board" {
                    *parent = None;
                } else {
                    r.standalone = overflow || rejected;
                    if let Some(p) = parent.as_mut()
                        && (self.plan
                            || lane == "board"
                            || missing && !r.standalone && r.body["previous_response_id"] == p.id)
                    {
                        p.id.clear();
                    }
                }
                if missing && !r.streamed {
                    let reason = if code == Some("context_length_exceeded") {
                        "context_length_exceeded"
                    } else if rejected {
                        "replay_rejected"
                    } else {
                        "previous_response_not_found"
                    };
                    responses(dir, reason, Some(lane));
                    r.retried = true;
                    self.queued.push_front(r);
                } else if result.is_object() {
                    if lane == "board" && result["status"] == "completed" {
                        r.commit(&mut parent, &result, result["id"].as_str());
                    }
                    let _ = r.tx.send(Event::Done(result));
                } else {
                    let status = match code {
                        Some("invalid_api_key") => 401,
                        Some("insufficient_quota" | "rate_limit_exceeded") => 429,
                        Some("model_not_found") => 404,
                        _ => return true,
                    };
                    let _ = r.tx.send(Event::Rejected(status));
                }
            }
            _ => {}
        }
        true
    }
    fn reset(&mut self) {
        if let Some(p) = self.parent.lock().unwrap().as_mut() {
            p.id.clear();
        }
        for (_, mut r) in self.active.drain() {
            if !r.streamed && !r.retried {
                r.retried = true;
                self.queued.push_back(r);
            }
        }
    }
}

async fn run(
    mut rx: mpsc::UnboundedReceiver<Request>,
    dir: PathBuf,
    key: String,
    plan: bool,
    url: String,
    lifetime: Duration,
    parent: SharedBoard,
) {
    let mut lanes = Lanes {
        parent,
        plan,
        ..Default::default()
    };
    let mut reconnect = false;
    let mut initial = true;
    loop {
        if !std::mem::take(&mut initial) && lanes.queued.is_empty() {
            let Some(r) = rx.recv().await else {
                return;
            };
            lanes.queued.push_back(r);
        }
        let Ok(mut request) = url.as_str().into_client_request() else {
            return;
        };
        let Ok(auth) = format!("Bearer {key}").parse() else {
            return;
        };
        request.headers_mut().insert("Authorization", auth);
        let handshake = timeout(Duration::from_secs(5), connect_async(request)).await;
        if let Ok(Err(tokio_tungstenite::tungstenite::Error::Http(response))) = &handshake
            && matches!(response.status().as_u16(), 401 | 403 | 429)
        {
            let error = response
                .body()
                .as_deref()
                .and_then(|b| serde_json::from_slice(b).ok())
                .unwrap_or(Value::Null);
            let limit = super::plan_limit(&error);
            // Report persistent refusals to the first caller. A temporary
            // 429 during warm-up belongs only to requests already waiting.
            if (response.status().as_u16() != 429 || limit)
                && lanes.queued.is_empty()
                && let Some(r) = rx.recv().await
            {
                lanes.queued.push_back(r);
            }
            rx.close();
            while let Ok(r) = rx.try_recv() {
                lanes.queued.push_back(r);
            }
            lanes.reject(if limit {
                Event::Done(error)
            } else {
                Event::Rejected(response.status().as_u16())
            });
            return;
        }
        let Ok(Ok((mut ws, _))) = handshake else {
            responses(&dir, "unavailable", None);
            lanes.queued.clear();
            // Fall back immediately for the rest of this burst.
            let until = Instant::now() + Duration::from_secs(30);
            loop {
                tokio::select! {
                    _=sleep_until(until)=>break,
                    r=rx.recv()=>if r.is_none(){return;},
                }
            }
            continue;
        };
        responses(
            &dir,
            if reconnect { "reconnect" } else { "connected" },
            None,
        );
        reconnect = true;
        let expires = Instant::now() + lifetime;
        let reason = 'socket: loop {
            if Instant::now() < expires {
                while let Some(mut r) = lanes.next() {
                    let lane = r.lane;
                    if plan {
                        r.body.as_object_mut().unwrap().remove("stream_id");
                    }
                    cache_key(&dir, &mut r.body);
                    let frame = {
                        let mut saved = lanes.parent.lock().unwrap();
                        r.checkpoint(&mut saved, &dir);
                        r.frame(saved.as_ref().filter(|_| !r.standalone))
                    };
                    responses(
                        &dir,
                        if r.replaying {
                            "replay"
                        } else if r.waiting {
                            "fork"
                        } else if r.continued {
                            "continue"
                        } else {
                            "seed"
                        },
                        Some(lane),
                    );
                    lanes.active.insert(lane, r);
                    if !matches!(
                        timeout(Duration::from_secs(5), ws.send(frame)).await,
                        Ok(Ok(()))
                    ) {
                        break 'socket "write_failed";
                    }
                }
            } else if lanes.active.is_empty() {
                let _ = timeout(Duration::from_secs(1), ws.close(None)).await;
                break "rollover";
            }
            let deadline = lanes
                .active
                .values()
                .map(|r| r.started + IDLE)
                .min()
                .unwrap_or(expires);
            tokio::select! {
                r=rx.recv()=>if let Some(r)=r {lanes.queued.push_back(r);}else{
                    responses(&dir,"closed",None);
                    let _=timeout(Duration::from_secs(1),ws.close(None)).await;
                    return;
                },
                _=sleep_until(deadline)=>if !lanes.active.is_empty(){break "response_timeout";},
                msg=ws.next()=>match msg{
                    Some(Ok(Message::Text(text)))=>{
                        let Ok(event)=serde_json::from_str(&text) else {break "invalid_json";};
                        if !lanes.event(event,&dir){break "event_rejected";}
                    }
                    Some(Ok(Message::Close(_)))=>break "peer_closed",
                    None=>break "stream_ended",
                    Some(Err(_))=>break "read_failed",
                    _=>{}
                }
            }
        };
        responses(&dir, reason, None);
        responses(&dir, "disconnected", None);
        lanes.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::{TcpListener, TcpStream};
    use tokio_tungstenite::{WebSocketStream, accept_async};

    type Server = WebSocketStream<TcpStream>;

    fn submit(
        tx: &mpsc::UnboundedSender<Request>,
        lane: &'static str,
        n: usize,
        note: &str,
    ) -> mpsc::UnboundedReceiver<Event> {
        let (reply, rx) = mpsc::unbounded_channel();
        let data = json!({"[My note]":note,"topics":[{"title":"Release"}],"highlights":[{"text":"Friday"}]});
        let body =
            json!({"model":"gpt-6-luna","stream":true,"store":false,"input":data.to_string()});
        let turns = (0..n)
            .map(|id| json!({"turn_id":id,"index":id,"speaker":"Ja","text":format!("Turn {id}")}))
            .collect::<Vec<_>>();
        tx.send(Request::new(lane, &body, &turns, reply)).unwrap();
        rx
    }
    async fn accept(server: &TcpListener) -> Server {
        accept_async(server.accept().await.unwrap().0)
            .await
            .unwrap()
    }
    async fn read_frame(ws: &mut Server, lane: &str, parent: Option<&str>) -> Value {
        let msg = timeout(Duration::from_secs(3), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let value: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        assert_eq!(value["type"], "response.create");
        assert_eq!(value["store"], false);
        assert!(value.get("stream").is_none());
        assert_eq!(value["stream_id"], lane);
        assert_eq!(value["previous_response_id"], json!(parent));
        assert_eq!(value["instructions"], crate::notes::MEETING_INSTRUCTIONS);
        let first = &value["input"][0]["role"];
        if lane != "board" || parent.is_none() {
            assert_eq!(first, "developer");
        }
        assert_eq!(
            value["input"][usize::from(first == "developer")]["role"],
            "user"
        );
        value
    }
    fn payload(frame: &Value) -> Value {
        let mut data = json!({});
        for message in frame["input"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] != "developer")
        {
            assert_eq!(message["role"], "user");
            let text = message["content"]
                .as_str()
                .or_else(|| message["content"][0]["text"].as_str())
                .unwrap();
            if !text.starts_with('{') {
                for line in text.lines() {
                    let row: Value = serde_json::from_str(&line[1..]).unwrap();
                    match &line[..1] {
                        "T" => {
                            let speaker = match row[2].as_str() {
                                Some("J") => json!("Ja"),
                                Some("R") => json!("Rozmówcy"),
                                _ => row[2].clone(),
                            };
                            if !data["transcript"].is_array() {
                                data["transcript"] = json!([]);
                            }
                            data["transcript"]
                                .as_array_mut()
                                .unwrap()
                                .push(json!({"turn_id":row[0],"index":row[1],"speaker":speaker,"text":row[3]}));
                        }
                        "C" => data
                            .as_object_mut()
                            .unwrap()
                            .extend(row[0].as_object().unwrap().clone()),
                        "G" => data["guidance"] = row[0].clone(),
                        "P" => data["topics"][row[0].as_str().unwrap()] = row[1].clone(),
                        _ => {}
                    }
                }
                continue;
            }
            let part: Value = serde_json::from_str(text).unwrap();
            for (key, value) in part.as_object().unwrap() {
                if let Some(items) = data[key].as_array_mut() {
                    items.extend_from_slice(value.as_array().unwrap());
                } else {
                    data[key] = value.clone();
                }
            }
        }
        data
    }

    async fn read(ws: &mut Server, lane: &str, parent: Option<&str>) -> Value {
        payload(&read_frame(ws, lane, parent).await)
    }
    async fn send(ws: &mut Server, event: Value) {
        ws.send(Message::Text(event.to_string().into()))
            .await
            .unwrap();
    }
    async fn done(ws: &mut Server, lane: &str, rx: &mut mpsc::UnboundedReceiver<Event>) {
        send(ws,json!({"type":"response.completed","stream_id":lane,"response":{"status":"completed","id":format!("id-{lane}")}})).await;
        assert!(matches!(
            timeout(Duration::from_secs(3), rx.recv()).await.unwrap(),
            Some(Event::Done(_))
        ));
    }
    async fn setup_with_plan(
        lifetime: Duration,
        plan: bool,
    ) -> (
        tempfile::TempDir,
        TcpListener,
        mpsc::UnboundedSender<Request>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(run(
            rx,
            dir.path().into(),
            "test".into(),
            plan,
            format!("ws://{}", server.local_addr().unwrap()),
            lifetime,
            Default::default(),
        ));
        (dir, server, tx)
    }

    async fn setup(
        lifetime: Duration,
    ) -> (
        tempfile::TempDir,
        TcpListener,
        mpsc::UnboundedSender<Request>,
    ) {
        setup_with_plan(lifetime, false).await
    }

    #[tokio::test]
    async fn plan_serializes_untagged_replies_and_keeps_private_answers_out_of_the_board() {
        let (_dir, server, tx) = setup_with_plan(ROLLOVER, true).await;
        let mut board = submit(&tx, "board", 1, "mine");
        let mut next = submit(&tx, "board", 2, "mine");
        let mut ask = submit(&tx, "ask", 2, "mine");
        let mut resume = submit(&tx, "board", 3, "mine");
        let mut ws = accept(&server).await;
        let mut cache = None;
        for (rx, parent, id, count) in [
            (&mut board, None, "one", 1),
            (&mut next, Some("one"), "two", 1),
            (&mut ask, Some("two"), "private", 0),
            (&mut resume, None, "three", 3),
        ] {
            let msg = timeout(Duration::from_secs(3), ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let frame: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            assert!(frame.get("stream_id").is_none());
            assert_eq!(frame["store"], false);
            assert_eq!(frame["previous_response_id"], json!(parent));
            let key = frame["prompt_cache_key"].as_str().unwrap();
            assert_eq!(cache.get_or_insert_with(|| key.to_owned()).as_str(), key);
            assert_eq!(
                payload(&frame)["transcript"].as_array().unwrap().len(),
                count
            );
            if id == "private" {
                send(
                    &mut ws,
                    json!({"type":"response.output_text.delta","delta":"answer"}),
                )
                .await;
                assert!(matches!(rx.recv().await, Some(Event::Text(text)) if text == "answer"));
            }
            assert!(timeout(Duration::from_millis(40), ws.next()).await.is_err());
            send(
                &mut ws,
                json!({"type":"response.completed","response":{"status":"completed","id":id}}),
            )
            .await;
            assert!(matches!(rx.recv().await, Some(Event::Done(value)) if value["id"] == id));
        }
    }

    #[tokio::test]
    async fn shared_prefix_and_per_turn_instructions() {
        use crate::notes::{Extra, request_body};
        let (_dir, server, tx) = setup(ROLLOVER).await;
        let mut ws = timeout(Duration::from_secs(3), accept(&server))
            .await
            .unwrap();
        assert!(timeout(Duration::from_millis(40), ws.next()).await.is_err());
        for (lane, mode) in [("board", "memory"), ("hints", "hint"), ("ask", "ask")] {
            let extra = Extra {
                skip_highlights: true,
                guidance: json!({"direct":lane=="hints"}),
                thread: vec![json!({"answer":"history content"})],
                requirements: vec!["document content".into()],
                ..Default::default()
            };
            let custom = format!("custom {mode}");
            let body = request_body(
                "gpt-6.1-terra",
                mode,
                &custom,
                "",
                "",
                "question content",
                &extra,
            )
            .unwrap();
            let (reply, mut rx) = mpsc::unbounded_channel();
            tx.send(Request::new(
                lane,
                &body,
                &[json!({"index":0,"text":"meeting content"})],
                reply,
            ))
            .unwrap();
            let frame = read_frame(&mut ws, lane, (lane != "board").then_some("id-board")).await;
            let task = frame["input"][0]["content"][0]["text"].as_str().unwrap();
            assert!(task.contains(&custom) && task.contains("requirements"));
            assert_eq!(task.contains("Omit independent facts"), lane == "board");
            assert_eq!(task.contains("qa_history"), lane == "ask");
            assert_eq!(task.contains("short follow-up"), lane == "hints");
            for value in [
                "history content",
                "meeting content",
                "question content",
                "document content",
            ] {
                assert!(!task.contains(value));
            }
            let data = payload(&frame).to_string();
            assert!(!data.contains(&custom));
            assert_eq!(data.contains("meeting content"), lane == "board");
            if lane == "ask" {
                assert!(data.contains("history content") && data.contains("question content"));
            }
            done(&mut ws, lane, &mut rx).await;
        }
    }

    #[test]
    fn hint_fork_inherits_protocol_and_preserves_corrections_and_retry() {
        use crate::notes::{Extra, request_body};
        let active = json!({"index":0,"text":"Any changes?","intent":"changes"});
        let make = |lane, mode, extra: &Extra, turns: &[Value]| {
            let body = request_body("gpt-6.1-terra", mode, "custom", "", "", "", extra).unwrap();
            Request::new(lane, &body, turns, mpsc::unbounded_channel().0)
        };
        let old = json!({"turn_id":40,"index":39,"text":"A"});
        let board = make(
            "board",
            "memory",
            &Extra {
                active_hints: vec![active.clone()],
                guidance: json!({"minuta":{"microphone_active":true}}),
                ..Default::default()
            },
            std::slice::from_ref(&old),
        );
        let mut parent = Parent {
            id: "checkpoint".into(),
            history: vec![],
            model: "gpt-6.1-terra".into(),
            task: board.task,
            input_tokens: 0,
            snapshot: board.snapshot,
            board: events::State::default(),
        };
        let corrected = json!({"turn_id":41,"index":40,"text":"B","display_text":"C"});
        parent.snapshot["transcript"]
            .as_array_mut()
            .unwrap()
            .push(json!({"turn_id":41,"index":40,"text":"B"}));
        let mut hint = make(
            "hints",
            "hint",
            &Extra {
                guidance: json!({"current":[active],"minuta":{"microphone_active":true,"elapsed_ms":5000,"models":[{"model":"test","last_ms":400}]},"resolved":[{"text":"long hint","intent":"owner","quote":"Ada"}],"interim":"draft"}),
                recent_hints: vec!["Long hint [owner]".into(), "B".into(), "C".into()],
                ..Default::default()
            },
            &[
                json!({"turn_id":1,"index":0,"text":"pre-checkpoint"}),
                old,
                corrected.clone(),
            ],
        );
        let decode = |frame: Message| {
            let frame: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            let data = payload(&frame);
            (
                frame["input"][0]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
                data,
            )
        };
        let (task, data) = decode(hint.frame(Some(&parent)));
        assert!(
            task.contains("HINT request")
                && task.contains("custom")
                && !task.contains(super::super::HINT_PROTOCOL)
        );
        assert_eq!(data["transcript"], json!([corrected]));
        assert_eq!(data["recent_hints"], json!(["[owner]", "B", "C"]));
        assert_eq!(
            data["guidance"],
            json!({"minuta":{"models":[{"model":"test"}]},"resolved":[{"intent":"owner","quote":"Ada"}],"interim":"draft"})
        );
        let (seed, full) = decode(hint.frame(None));
        assert!(seed.contains(super::super::HINT_PROTOCOL));
        assert_eq!(full, hint.snapshot);
        assert_eq!(full["transcript"][0]["index"], 0);
    }

    #[tokio::test]
    async fn large_boards_continue_until_long_context_and_preserve_local_changes() {
        let (dir, server, tx) = setup(ROLLOVER).await;
        let mut ws = accept(&server).await;
        for (i, input) in [18000, 33000, 272000, 18100, 18700].into_iter().enumerate() {
            let (reply, mut rx) = mpsc::unbounded_channel();
            let seed = matches!(i, 0 | 3);
            let topics = json!([{"id":"release","title":"Release"}]);
            let data = json!({"topics":topics,"recent_hints":["Who signs off?"],"context":{"focus":i},
                "guidance":{"live_hints":true,"interim":i,"resolved":[{"text":"done"}],"opportunities":if i==2{json!([])}else{json!([{"text":"date","history":3}])}}});
            let body = json!({"model":"gpt-6.1-terra","input":data.to_string(),"store":false,"instructions":"board"});
            tx.send(Request::new("board", &body, &[], reply)).unwrap();
            let frame = read_frame(&mut ws, "board", (!seed).then_some("id-board")).await;
            let sent = payload(&frame);
            assert_eq!(sent["context"], data["context"]);
            assert_eq!(sent["guidance"]["interim"], i);
            let wire = frame["input"].as_array().unwrap().last().unwrap()["content"]
                .as_str()
                .unwrap();
            if seed {
                assert_eq!(sent["topics"]["release"], topics[0]);
                assert!(
                    wire.contains("Who signs off?")
                        && wire.contains("done")
                        && wire.contains("date")
                );
            } else {
                assert!(sent.get("topics").is_none());
                assert!(!wire.contains("Who signs off?") && !wire.contains("done"));
                if i == 2 {
                    assert!(wire.contains("O[") && wire.contains("$delete"));
                }
            }
            send(&mut ws,json!({"type":"response.completed","stream_id":"board","response":{"status":"completed","id":"id-board","usage":{"input_tokens":input}}})).await;
            assert!(matches!(rx.recv().await, Some(Event::Done(_))));
        }
        crate::diagnostics::flush();
        let log = std::fs::read_to_string(dir.path().join("app.log")).unwrap();
        let checkpoints: Vec<_> = log
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap()["event"].clone())
            .filter(|e| e["event"] == "checkpoint")
            .collect();
        assert_eq!(checkpoints.len(), 1);
        assert_eq!(checkpoints[0]["reason"], "input_tokens");
        assert_eq!(checkpoints[0]["previous_input_tokens"], 272000);
        assert_eq!(checkpoints[0]["threshold"], 272000);
    }

    #[tokio::test]
    async fn board_reuses_only_unchanged_instructions_and_restores_them_on_retry() {
        let (_dir, server, tx) = setup(ROLLOVER).await;
        let submit_board = |instructions: &str| {
            let (reply, rx) = mpsc::unbounded_channel();
            let body = json!({"model":"gpt-6.1-terra","input":"{}","store":false,"instructions":instructions});
            tx.send(Request::new("board", &body, &[], reply)).unwrap();
            rx
        };
        let mut first = submit_board("Include highlights");
        let mut ws = accept(&server).await;
        let seed = read_frame(&mut ws, "board", None).await;
        done(&mut ws, "board", &mut first).await;
        let mut same = submit_board("Include highlights");
        let delta = read_frame(&mut ws, "board", Some("id-board")).await;
        assert_ne!(delta["input"][0], seed["input"][0]);
        assert_eq!(delta["input"].as_array().unwrap().len(), 1);
        assert!(
            delta["input"][0]["content"]
                .as_str()
                .unwrap()
                .starts_with("B[")
        );
        send(
            &mut ws,
            json!({"type":"error","stream_id":"board","code":"previous_response_not_found"}),
        )
        .await;
        let replay = read_frame(&mut ws, "board", None).await;
        let mut expected = seed["input"].as_array().unwrap().clone();
        expected.extend_from_slice(delta["input"].as_array().unwrap());
        assert_eq!(replay["input"], json!(expected));
        done(&mut ws, "board", &mut same).await;
        let mut changed = submit_board("Omit highlights");
        let update = read_frame(&mut ws, "board", Some("id-board")).await;
        assert_eq!(
            update["input"][0]["content"][0]["text"],
            format!("Omit highlights{}", events::SCHEMA)
        );
        done(&mut ws, "board", &mut changed).await;
    }

    #[tokio::test]
    async fn missing_fork_parent_is_discarded_for_both_lanes() {
        for lane in ["hints", "ask"] {
            let (_dir, server, tx) = setup(ROLLOVER).await;
            let mut board = submit(&tx, "board", 1, "");
            let mut ws = accept(&server).await;
            read(&mut ws, "board", None).await;
            done(&mut ws, "board", &mut board).await;
            let mut fork = submit(&tx, lane, 2, "");
            read(&mut ws, lane, Some("id-board")).await;
            send(
                &mut ws,
                json!({"type":"error","stream_id":lane,"code":"previous_response_not_found"}),
            )
            .await;
            read(&mut ws, lane, None).await;
            done(&mut ws, lane, &mut fork).await;
            let mut next = submit(&tx, lane, 3, "");
            assert_eq!(
                read(&mut ws, lane, None).await["transcript"]
                    .as_array()
                    .unwrap()
                    .len(),
                3
            );
            done(&mut ws, lane, &mut next).await;
        }
    }

    #[tokio::test]
    async fn other_models_get_a_snapshot_without_consuming_the_board_parent() {
        let (_dir, server, tx) = setup(ROLLOVER).await;
        let mut board = submit(&tx, "board", 1, "");
        let mut ws = accept(&server).await;
        read(&mut ws, "board", None).await;
        done(&mut ws, "board", &mut board).await;
        for lane in ["hints", "ask"] {
            let (reply, mut rx) = mpsc::unbounded_channel();
            let data = json!({"topics":[{"title":"Release"}],"context":{"phase":"discussion"}});
            let body = json!({"model":"gpt-6.1-terra","store":false,"input":data.to_string()});
            let turns = [json!({"turn_id":0,"index":0,"speaker":"Ja","text":"Turn 0"})];
            tx.send(Request::new(lane, &body, &turns, reply)).unwrap();
            let seed = read(&mut ws, lane, None).await;
            assert_eq!(seed["transcript"], json!(turns));
            assert_eq!(seed["topics"], data["topics"]);
            assert_eq!(seed["context"], data["context"]);
            done(&mut ws, lane, &mut rx).await;
        }
        let mut next = submit(&tx, "ask", 2, "");
        read(&mut ws, "ask", Some("id-board")).await;
        done(&mut ws, "ask", &mut next).await;
    }

    #[tokio::test]
    async fn replay_restores_ordered_input_and_output_once_then_resumes_deltas() {
        let (dir, server, tx) = setup(ROLLOVER).await;
        let mut first = submit(&tx, "board", 1, "first note");
        let mut ws = accept(&server).await;
        let seed = read_frame(&mut ws, "board", None).await;
        let output = json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":"{}","annotations":[]}]});
        let reasoning = json!({"type":"reasoning","encrypted_content":"opaque","summary":[]});
        let mut wire_output = output.clone();
        wire_output["id"] = json!("msg-old");
        send(
            &mut ws,
            json!({"type":"response.completed","stream_id":"board","response":{
            "id":"a","status":"completed","output":[{"type":"reasoning","summary":[]},reasoning,wire_output],"usage":{"input_tokens":12000}}}),
        )
        .await;
        assert!(matches!(first.recv().await, Some(Event::Done(_))));
        let mut second = submit(&tx, "board", 2, "changed");
        let delta = read_frame(&mut ws, "board", Some("a")).await;
        done(&mut ws, "board", &mut second).await;
        let mut third = submit(&tx, "board", 3, "changed");
        let lost = read_frame(&mut ws, "board", Some("id-board")).await;
        drop(ws);
        let mut ws = accept(&server).await;
        let replay = read_frame(&mut ws, "board", None).await;
        let mut expected = seed["input"].as_array().unwrap().clone();
        expected.push(reasoning);
        expected.push(output);
        expected.extend_from_slice(delta["input"].as_array().unwrap());
        expected.extend_from_slice(lost["input"].as_array().unwrap());
        assert_eq!(replay["input"], json!(expected));
        assert_eq!(replay["prompt_cache_key"], seed["prompt_cache_key"]);
        done(&mut ws, "board", &mut third).await;
        let mut fourth = submit(&tx, "board", 4, "changed");
        let frame = read_frame(&mut ws, "board", Some("id-board")).await;
        assert_eq!(payload(&frame)["transcript"].as_array().unwrap().len(), 1);
        send(
            &mut ws,
            json!({"type":"error","stream_id":"board","code":"previous_response_not_found"}),
        )
        .await;
        let again = read_frame(&mut ws, "board", None).await;
        expected.extend_from_slice(frame["input"].as_array().unwrap());
        assert_eq!(again["input"], json!(expected));
        send(
            &mut ws,
            json!({"type":"error","stream_id":"board","code":"context_length_exceeded"}),
        )
        .await;
        let compact = read_frame(&mut ws, "board", None).await;
        assert!(!compact.to_string().contains("first note"));
        done(&mut ws, "board", &mut fourth).await;
        crate::diagnostics::flush();
        let log = std::fs::read_to_string(dir.path().join("app.log")).unwrap();
        assert_eq!(log.matches("\"event\":\"replay\"").count(), 2);
        assert!(!log.contains("first note"));
    }

    #[tokio::test]
    async fn selected_threshold_replaces_history_even_after_reconnect() {
        let (dir, server, tx) = setup(ROLLOVER).await;
        let mut rx = submit(&tx, "board", 1, "old version");
        let mut ws = accept(&server).await;
        read_frame(&mut ws, "board", None).await;
        send(&mut ws,json!({"type":"response.completed","stream_id":"board","response":{"status":"completed","id":"first","usage":{"input_tokens":64000}}})).await;
        assert!(matches!(rx.recv().await, Some(Event::Done(_))));
        drop(ws);
        let (reply, mut rx) = mpsc::unbounded_channel();
        let body = json!({"model":"gpt-6-luna","store":false,"input":"{}"});
        let mut r = Request::new("board", &body, &[], reply);
        r.limit = Session::default().with_limit(64_000).limit();
        tx.send(r).unwrap();
        let mut ws = accept(&server).await;
        let frame = read_frame(&mut ws, "board", None).await;
        assert!(!frame.to_string().contains("old version"));
        done(&mut ws, "board", &mut rx).await;
        crate::diagnostics::flush();
        let log = std::fs::read_to_string(dir.path().join("app.log")).unwrap();
        assert!(log.contains("\"threshold\":64000"));
    }

    #[test]
    fn a_private_overflow_preserves_an_inflight_board_prefix_and_invalidation_discards_it() {
        let mut lanes = Lanes::default();
        let dir = tempfile::tempdir().unwrap();
        let make = |lane| {
            Request::new(
                lane,
                &json!({"model":"gpt-6.1-terra","input":"{}"}),
                &[],
                mpsc::unbounded_channel().0,
            )
        };
        let mut seed = make("board");
        seed.frame(None);
        seed.commit(&mut lanes.parent.lock().unwrap(), &json!({}), Some("seed"));
        let mut board = make("board");
        board.frame(lanes.parent.lock().unwrap().as_ref());
        let mut ask = make("ask");
        ask.frame(lanes.parent.lock().unwrap().as_ref());
        lanes.active.insert("ask", ask);
        assert!(lanes.event(
            json!({"type":"error","stream_id":"ask","code":"context_length_exceeded"}),
            dir.path()
        ));
        assert!(lanes.queued[0].standalone);
        assert_eq!(lanes.parent.lock().unwrap().as_ref().unwrap().id, "seed");
        let mut lost = None;
        board.commit(&mut lost, &json!({}), Some("orphan"));
        assert!(lost.is_none());
        board.commit(&mut lanes.parent.lock().unwrap(), &json!({}), Some("next"));
        let saved = lanes.parent.lock().unwrap();
        assert_eq!(saved.as_ref().unwrap().history[0]["role"], "developer");
    }

    #[test]
    fn http_between_sockets_preserves_both_sides_of_each_completed_turn() {
        let session = Session::default();
        let dir = tempfile::tempdir().unwrap();
        let auth = Auth {
            key: "one",
            plan: true,
            login: Some([1; 32]),
        };
        let body =
            json!({"model":"gpt-6.1-terra","input":"{}","instructions":"board","store":false});
        let make = |text: &str| json!({"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}]});
        let request = || Request::new("board", &body, &[], mpsc::unbounded_channel().0);
        let mut ws = request();
        ws.frame(None);
        session.channel(auth, dir.path(), |_, shared| {
            ws.commit(
                &mut shared.lock().unwrap(),
                &make("first reply"),
                Some("old-socket-id"),
            );
            mpsc::unbounded_channel().0
        });
        let mut http = body.clone();
        let turn = session
            .http_request(auth, dir.path(), "board", &mut http, &[])
            .unwrap();
        assert!(turn.expanded());
        assert!(http.to_string().contains("first reply"));
        assert!(!http.to_string().contains("old-socket-id"));
        turn.complete(&http, &make("second reply"));
        session.channel(Auth { key: "two", ..auth }, dir.path(), |_, shared| {
            let mut next = request();
            next.frame(shared.lock().unwrap().as_ref());
            assert!(next.replaying);
            assert!(next.body["previous_response_id"].is_null());
            for text in ["first reply", "second reply"] {
                assert_eq!(next.body.to_string().matches(text).count(), 1);
            }
            mpsc::unbounded_channel().0
        });
    }

    #[test]
    fn fallback_question_after_a_checkpoint_keeps_the_original_transcript() {
        let session = Session::default();
        let dir = tempfile::tempdir().unwrap();
        let auth = Auth {
            key: "one",
            plan: false,
            login: None,
        };
        session.channel(auth, dir.path(), |_, _| mpsc::unbounded_channel().0);
        let mut question = json!({"model":"gpt-6.1-terra","instructions":"answer","input":json!({"transcript":"early evidence","question":"private"}).to_string()});
        let original = question.clone();
        assert!(
            session
                .http_request(auth, dir.path(), "ask", &mut question, &[])
                .is_none()
        );
        assert_eq!(question, original);
        let mut board = json!({"model":"gpt-6.1-terra","input":"{}","instructions":"board"});
        let turn = session
            .http_request(auth, dir.path(), "board", &mut board, &[])
            .unwrap();
        turn.complete(&board, &json!({"status":"completed"}));
        let turn = session
            .http_request(auth, dir.path(), "ask", &mut question, &[])
            .unwrap();
        assert_eq!(
            question["input"].as_array().unwrap().last().unwrap()["content"],
            original["input"]
        );
        turn.complete(&question, &json!({"status":"completed"}));
        let binding = session.connection.lock().unwrap();
        let parent = binding.as_ref().unwrap().board.lock().unwrap();
        assert_eq!(
            parent.as_ref().unwrap().history.as_slice(),
            board["input"].as_array().unwrap().as_slice()
        );
    }

    #[test]
    fn only_a_refresh_of_the_same_login_and_meeting_moves_the_history() {
        let session = Session::default();
        let dir = Path::new("meeting");
        let original = Auth {
            key: "one",
            plan: true,
            login: Some([1; 32]),
        };
        let rotated = Auth {
            key: "two",
            ..original
        };
        for (next, path, expected) in [
            (rotated, dir, true),
            (
                Auth {
                    login: Some([2; 32]),
                    ..rotated
                },
                dir,
                false,
            ),
            (rotated, Path::new("other"), false),
            (
                Auth {
                    login: None,
                    plan: false,
                    ..rotated
                },
                dir,
                false,
            ),
        ] {
            let (tx, _rx) = mpsc::unbounded_channel();
            session.channel(original, dir, |_, board| {
                *board.lock().unwrap() = Some(Parent {
                    id: "old-id".into(),
                    history: vec![json!("only here")],
                    model: String::new(),
                    task: String::new(),
                    input_tokens: 17,
                    snapshot: json!({}),
                    board: Default::default(),
                });
                tx
            });
            session.channel(next, path, |_, board| {
                let p = board.lock().unwrap();
                assert_eq!(p.is_some(), expected);
                if let Some(p) = p.as_ref() {
                    assert!(p.id.is_empty());
                    assert_eq!(p.history, [json!("only here")]);
                }
                mpsc::unbounded_channel().0
            });
        }
    }

    #[tokio::test]
    async fn board_sends_each_utterance_once_and_rebuilds_after_missing_parent() {
        let (_dir, server, tx) = setup(ROLLOVER).await;
        let mut first = submit(&tx, "board", 2, "");
        let mut ws = accept(&server).await;
        let seed = read_frame(&mut ws, "board", None).await;
        let indices = |frame: &Value| {
            frame["input"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|m| m["content"].as_str()?.strip_prefix('T'))
                .map(|s| {
                    serde_json::from_str::<Value>(s).unwrap()[1]
                        .as_u64()
                        .unwrap()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(indices(&seed), [0, 1]);
        done(&mut ws, "board", &mut first).await;
        let mut next = submit(&tx, "board", 4, "");
        let delta = read_frame(&mut ws, "board", Some("id-board")).await;
        assert_eq!(indices(&delta), [2, 3]);
        send(
            &mut ws,
            json!({"type":"error","stream_id":"board","code":"previous_response_not_found"}),
        )
        .await;
        let retry = read_frame(&mut ws, "board", None).await;
        assert_eq!(indices(&retry), [0, 1, 2, 3]);
        done(&mut ws, "board", &mut next).await;
    }

    #[tokio::test]
    async fn fork_barrier_and_missing_parent_recovery() {
        let (_dir, server, tx) = setup(ROLLOVER).await;
        let mut board = submit(&tx, "board", 1, "before");
        let mut ws = accept(&server).await;
        assert_eq!(
            read(&mut ws, "board", None).await["transcript"][0]["text"],
            "Turn 0"
        );
        done(&mut ws, "board", &mut board).await;
        let mut hints = submit(&tx, "hints", 2, "edited");
        let mut ask = submit(&tx, "ask", 2, "edited");
        let mut board = submit(&tx, "board", 2, "edited");
        for lane in ["hints", "ask"] {
            let fork = read(&mut ws, lane, Some("id-board")).await;
            assert_eq!(fork["[My note]"], "edited");
            assert_eq!(fork["transcript"].as_array().unwrap().len(), 1);
            assert!(fork.get("topics").is_none());
        }
        for lane in ["hints", "ask"] {
            assert!(timeout(Duration::from_millis(40), ws.next()).await.is_err());
            send(
                &mut ws,
                json!({"type":"response.in_progress","stream_id":lane}),
            )
            .await;
        }
        let delta = read(&mut ws, "board", Some("id-board")).await;
        assert_eq!(
            delta["transcript"],
            json!([{"turn_id":1,"index":1,"speaker":"Ja","text":"Turn 1"}])
        );
        assert_eq!(delta["[My note]"], "edited");
        send(&mut ws,json!({"type":"error","stream_id":"ask","error":{"code":"previous_response_not_found"}})).await;
        let seed = read(&mut ws, "ask", None).await;
        assert_eq!(seed["topics"][0]["title"], "Release");
        assert_eq!(seed["transcript"].as_array().unwrap().len(), 2);
        send(
            &mut ws,
            json!({"type":"response.output_text.delta","stream_id":"hints","delta":"hello"}),
        )
        .await;
        assert!(matches!(hints.recv().await,Some(Event::Text(s)) if s=="hello"));
        done(&mut ws, "ask", &mut ask).await;
        done(&mut ws, "hints", &mut hints).await;
        done(&mut ws, "board", &mut board).await;
        let mut next = submit(&tx, "board", 3, "edited");
        let delta = read(&mut ws, "board", Some("id-board")).await;
        assert!(delta.get("[My note]").is_none());
        done(&mut ws, "board", &mut next).await;
    }

    #[tokio::test]
    async fn questions_include_the_backlog_beyond_the_board_window() {
        let (_dir, server, tx) = setup(ROLLOVER).await;
        let mut board = submit(&tx, "board", 12, "");
        let mut ws = accept(&server).await;
        read(&mut ws, "board", None).await;
        done(&mut ws, "board", &mut board).await;
        let (reply, mut board) = mpsc::unbounded_channel();
        let turns = (1..13)
            .map(|id| json!({"turn_id":id,"index":id,"speaker":"Ja","text":format!("Turn {id}")}))
            .collect::<Vec<_>>();
        tx.send(Request::new(
            "board",
            &json!({"model":"gpt-6-luna","input":"{}","store":false}),
            &turns,
            reply,
        ))
        .unwrap();
        let delta = read(&mut ws, "board", Some("id-board")).await;
        assert_eq!(delta["transcript"].as_array().unwrap().len(), 1);
        done(&mut ws, "board", &mut board).await;
        let mut ask = submit(&tx, "ask", 35, "");
        let delta = read(&mut ws, "ask", Some("id-board")).await;
        assert_eq!(delta["transcript"].as_array().unwrap().len(), 22);
        assert_eq!(delta["transcript"][0]["turn_id"], 13);
        done(&mut ws, "ask", &mut ask).await;
    }

    #[tokio::test]
    async fn live_board_disconnect_during_hint_prefix_replays_cleanly() {
        let (_dir, server, tx) = setup(ROLLOVER).await;
        let (reply, mut rx) = mpsc::unbounded_channel();
        let data = json!({"guidance":{"live_hints":true}});
        let body = json!({"model":"gpt-6-luna","store":false,"input":data.to_string()});
        tx.send(Request::new("board", &body, &[], reply)).unwrap();
        let mut ws = accept(&server).await;
        let seed = read(&mut ws, "board", None).await;
        send(
            &mut ws,
            json!({"type":"response.output_text.delta","stream_id":"board","delta":"{\"phase\":"}),
        )
        .await;
        drop(ws);
        let mut ws = timeout(Duration::from_secs(3), accept(&server))
            .await
            .unwrap();
        assert_eq!(read(&mut ws, "board", None).await, seed);
        let prefix = r#"{"phase":"discussion","hints":[{"kind":"reply","text":"Friday"}]"#;
        send(
            &mut ws,
            json!({"type":"response.output_text.delta","stream_id":"board","delta":prefix}),
        )
        .await;
        assert!(
            matches!(timeout(Duration::from_secs(3),rx.recv()).await.unwrap(),Some(Event::Text(s)) if s==prefix)
        );
        done(&mut ws, "board", &mut rx).await;
    }

    #[tokio::test]
    async fn rollover_and_disconnect_restore_local_state() {
        let (_dir, server, tx) = setup(Duration::from_millis(300)).await;
        let mut board = submit(&tx, "board", 1, "mine");
        let mut ws = accept(&server).await;
        read(&mut ws, "board", None).await;
        done(&mut ws, "board", &mut board).await;
        let close = timeout(Duration::from_secs(3), ws.next()).await.unwrap();
        assert!(matches!(close, Some(Ok(Message::Close(_)))));
        let mut board = submit(&tx, "board", 2, "mine");
        let mut ws = accept(&server).await;
        let seed = read(&mut ws, "board", None).await;
        drop(ws);
        let mut ws = accept(&server).await;
        assert_eq!(read(&mut ws, "board", None).await, seed);
        assert_eq!(seed["highlights"][0]["text"], "Friday");
        assert_eq!(seed["[My note]"], "mine");
        assert_eq!(seed["transcript"].as_array().unwrap().len(), 2);
        done(&mut ws, "board", &mut board).await;
    }

    #[tokio::test]
    async fn temporary_warmup_refusal_retires_the_channel_before_future_turns() {
        use tokio::io::AsyncWriteExt;
        for plan in [false, true] {
            let (_dir, server, tx) = setup_with_plan(ROLLOVER, plan).await;
            let (mut stream, _) = server.accept().await.unwrap();
            stream
                .write_all(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
            timeout(Duration::from_secs(3), tx.closed()).await.unwrap();
        }
    }

    #[tokio::test]
    async fn plan_limit_during_warmup_reaches_the_first_request_without_http_fallback() {
        use tokio::io::AsyncWriteExt;
        let (_dir, server, tx) = setup_with_plan(ROLLOVER, true).await;
        let (mut stream, _) = server.accept().await.unwrap();
        let error = r#"{"error":{"code":"subscription_sharing_usage_limit_exceeded"}}"#;
        let response = format!(
            "HTTP/1.1 429 Too Many Requests\r\nContent-Length: {}\r\n\r\n{error}",
            error.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
        let mut reply = submit(&tx, "board", 1, "mine");
        let event = timeout(Duration::from_secs(3), reply.recv()).await.unwrap();
        assert!(matches!(event, Some(Event::Done(e)) if super::super::plan_limit(&e)));
    }

    #[tokio::test]
    async fn rejected_plan_sign_in_uses_the_same_guidance_as_http() {
        let dir = tempfile::tempdir().unwrap();
        let session = Session::default();
        let auth = Auth {
            key: "token",
            plan: true,
            login: Some([1; 32]),
        };
        let (tx, mut requests) = mpsc::unbounded_channel();
        session.channel(auth, dir.path(), |_, _| tx);
        for status in [401, 403, 429] {
            let body = json!({"input":"{}"});
            let reject = async {
                let mut lanes = Lanes {
                    plan: true,
                    ..Default::default()
                };
                lanes.active.insert("board", requests.recv().await.unwrap());
                assert!(lanes.event(json!({"type":"error","status":status}), dir.path()));
            };
            let ignore = |_: &str| panic!();
            let send = session.send(auth, dir.path(), "board", &body, &[], &ignore);
            let (result, ()) = tokio::join!(send, reject);
            let failure = result.unwrap_err();
            assert!(matches!(failure, super::super::Failure::Other(_)));
            assert_eq!(
                failure.message(),
                super::super::Failure::provider(status, "OpenAI", true).message()
            );
        }
    }

    #[tokio::test]
    async fn unavailable_socket_returns_original_http_request() {
        let dir = tempfile::tempdir().unwrap();
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        let session = Session::default();
        let auth = Auth {
            key: "key",
            plan: true,
            login: Some([1; 32]),
        };
        session.channel(auth, dir.path(), |_, _| tx);
        tokio::spawn(run(
            rx,
            dir.path().into(),
            "key".into(),
            auth.plan,
            format!("ws://{}", server.local_addr().unwrap()),
            ROLLOVER,
            Default::default(),
        ));
        tokio::spawn(async move {
            drop(server.accept().await.unwrap());
        });
        let body = json!({"stream":true,"store":false,"input":"{}"});
        let result = session
            .send(auth, dir.path(), "hints", &body, &[], &|_| panic!())
            .await
            .unwrap();
        assert_eq!(result, None);
        assert!(body.get("stream_id").is_none());
        assert_eq!(body["stream"], true);
    }

    #[test]
    fn refresh_or_billing_change_drops_the_old_authenticated_channel() {
        let session = Session::default();
        let (first, mut rx) = mpsc::unbounded_channel();
        let auth = Auth {
            key: "plan",
            plan: true,
            login: Some([1; 32]),
        };
        let dir = Path::new("one");
        session.channel(Auth { key: "old", ..auth }, dir, |reason, _| {
            assert_eq!(reason, None);
            mpsc::unbounded_channel().0
        });
        session.channel(auth, dir, |reason, _| {
            assert_eq!(reason, Some("credential_changed"));
            first
        });
        session.channel(auth, dir, |_, _| {
            panic!("same credential should reuse the socket")
        });
        assert!(!rx.is_closed());
        let (next, _rx) = mpsc::unbounded_channel();
        session.channel(
            Auth {
                plan: false,
                ..auth
            },
            dir,
            |reason, _| {
                assert_eq!(reason, Some("billing_changed"));
                next
            },
        );
        assert!(rx.is_closed());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn request_rejection_preserves_other_streams_and_the_queue() {
        for plan in [false, true] {
            let mut lanes = Lanes {
                plan,
                ..Default::default()
            };
            let (tx, mut requests) = mpsc::unbounded_channel();
            let mut ask = submit(&tx, "ask", 1, "mine");
            let mut board = submit(&tx, "board", 1, "mine");
            lanes.active.insert("ask", requests.try_recv().unwrap());
            if plan {
                lanes.queued.push_back(requests.try_recv().unwrap());
            } else {
                lanes.active.insert("board", requests.try_recv().unwrap());
            }
            let mut error = json!({"type":"error","status":429});
            if !plan {
                error["stream_id"] = json!("ask");
            }
            assert!(lanes.event(error, Path::new(".")));
            assert!(matches!(ask.try_recv(), Ok(Event::Rejected(429))));
            assert!(matches!(
                board.try_recv(),
                Err(mpsc::error::TryRecvError::Empty)
            ));
            if plan {
                assert_eq!(lanes.next().unwrap().lane, "board");
            } else {
                assert!(lanes.active.contains_key("board"));
            }
        }
    }

    #[test]
    fn usage_limit_stops_pending_lanes_without_http_retry() {
        let dir = tempfile::tempdir().unwrap();
        let mut lanes = Lanes::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        lanes
            .queued
            .push_back(Request::new("ask", &json!({"input":"{}"}), &[], tx));
        assert!(!lanes.event(
            json!({"type":"error","error":{"code":"subscription_sharing_usage_limit_exceeded"}}),
            dir.path()
        ));
        let Event::Done(body) = rx.try_recv().unwrap() else {
            panic!()
        };
        assert!(super::super::plan_limit(&body));
    }

    #[test]
    fn only_live_openai_uses_named_lanes() {
        for mode in ["memory", "hint", "ask"] {
            for model in ["gemini-example", "claude-example"] {
                assert_eq!(lane(model, mode), None);
            }
        }
        assert_eq!(lane("gpt-6-luna", "final"), None);
        assert_eq!(lane("gpt-6-luna", "memory"), Some("board"));
    }
}
