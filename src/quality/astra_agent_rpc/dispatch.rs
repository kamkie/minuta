use super::{Event, Fault, Request, ResumeOutcome, ToolCall, ToolHandler, nonempty};
use crate::quality::astra_codex::usage_delta;
use futures_util::FutureExt;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io,
    panic::AssertUnwindSafe,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    sync::mpsc::{self, UnboundedReceiver, UnboundedSender},
    task::JoinSet,
    time::timeout,
};

pub(super) async fn run(
    reader: impl AsyncRead + Unpin,
    writer: impl AsyncWrite + Unpin,
    requests: UnboundedReceiver<Request>,
    events: UnboundedSender<Event>,
    handler: impl ToolHandler,
    limit: Duration,
) {
    // A blocked stdin write must never prevent draining stdout. An I/O error
    // drops all pending oneshots, including requests still in the queue.
    let (out, lines) = mpsc::unbounded_channel();
    let _ = tokio::try_join!(
        read(reader, requests, events, out, Arc::new(handler), limit),
        write(writer, lines)
    );
}

async fn write(
    mut writer: impl AsyncWrite + Unpin,
    mut lines: UnboundedReceiver<Value>,
) -> io::Result<()> {
    while let Some(message) = lines.recv().await {
        let mut line = serde_json::to_vec(&message)?;
        line.push(b'\n');
        writer.write_all(&line).await?;
        writer.flush().await?;
    }
    writer.shutdown().await
}

// Start and resume responses have effects on this connection even after the caller
// stops waiting. Keep those IDs until the server answers or disconnects.
enum FollowUp {
    TurnStart(String),
    ThreadStart,
    ThreadResume(String),
    None,
}

// Subscriptions are per connection, not per request. A retry can acquire the
// same writer before an abandoned resume answers, or fail after it succeeds.
#[derive(Default)]
struct Subscription {
    opening: usize,
    active: bool,
    needs_release: bool,
}

fn release_orphan(
    subscriptions: &mut HashMap<String, Subscription>,
    thread: &str,
    next_id: &mut u64,
    out: &UnboundedSender<Value>,
) {
    let state = &subscriptions[thread];
    if state.opening == 0 && !state.active {
        if state.needs_release {
            // Best effort only. Ignore the eventual response.
            *next_id += 1;
            let _ = out.send(json!({
                "id":*next_id, "method":"thread/unsubscribe", "params":{"threadId":thread}
            }));
        }
        subscriptions.remove(thread);
    }
}

async fn read(
    reader: impl AsyncRead + Unpin,
    mut requests: UnboundedReceiver<Request>,
    events: UnboundedSender<Event>,
    out: UnboundedSender<Value>,
    handler: Arc<impl ToolHandler>,
    limit: Duration,
) -> io::Result<()> {
    const MAX_LINE: usize = 64 * 1024 * 1024;
    let mut reader = BufReader::new(reader);
    let mut line = Vec::new();
    let mut pending = HashMap::new();
    let mut subscriptions = HashMap::<String, Subscription>::new();
    let mut usage: HashMap<String, Usage> = HashMap::new();
    let mut tools = JoinSet::new();
    let mut next_id = 0_u64;
    loop {
        // read_until retains a partial frame across select! cancellation.
        let mut frame = (&mut reader).take((MAX_LINE - line.len()) as u64);
        tokio::select! {
            request = requests.recv() => {
                let (method, params, reply) = match request {
                    None => break,
                    Some(Request::EndResume { thread, outcome }) => {
                        let state = subscriptions.get_mut(&thread).unwrap();
                        state.opening -= 1;
                        match outcome {
                            ResumeOutcome::Accepted => state.active = true,
                            ResumeOutcome::TimedOut => state.needs_release = true,
                            ResumeOutcome::Abandoned => {}
                        }
                        release_orphan(&mut subscriptions, &thread, &mut next_id, &out);
                        continue;
                    }
                    Some(Request::Call { method, params, reply }) => (method, params, reply),
                };
                let mut message = json!({"method":method});
                message["params"] = params;
                if let Some(reply) = reply {
                    let thread = message["params"]["threadId"].as_str();
                    // Balance EndResume even if cancelled before dispatch.
                    if let ("thread/resume", Some(id)) = (method, thread) {
                        subscriptions.entry(id.to_owned()).or_default().opening += 1;
                    }
                    if reply.is_closed() {
                        continue;
                    }
                    next_id += 1;
                    let follow_up = match (method, thread) {
                        ("turn/start", Some(id)) => FollowUp::TurnStart(id.to_owned()),
                        ("thread/start", _) => FollowUp::ThreadStart,
                        ("thread/resume", Some(id)) => {
                            // History can be replayed before the response.
                            if !subscriptions[id].active {
                                usage.insert(id.to_owned(), Usage::resumed());
                            }
                            FollowUp::ThreadResume(id.to_owned())
                        }
                        ("thread/unsubscribe", Some(id)) => {
                            if let Some(state) = subscriptions.get_mut(id) {
                                state.active = false;
                                state.needs_release = false;
                                release_orphan(&mut subscriptions, id, &mut next_id, &out);
                            }
                            FollowUp::None
                        }
                        _ => FollowUp::None,
                    };
                    message["id"] = json!(next_id);
                    pending.insert(next_id, (reply, follow_up));
                    pending.retain(|_, (tx, action)| !tx.is_closed() || !matches!(action, FollowUp::None));
                }
                let _ = out.send(message);
            }
            result = tools.join_next(), if !tools.is_empty() => {
                if let Some(Ok(response)) = result {
                    let _ = out.send(response);
                }
            }
            count = frame.read_until(b'\n', &mut line) => {
                if count? == 0 && line.is_empty() {
                    break;
                }
                if line.last() != Some(&b'\n') {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                let mut message: Value = serde_json::from_slice(&line)?;
                line.clear();
                let Some(method) = message["method"].as_str() else {
                    if let Some(id) = message["id"].as_u64()
                        && let Some((reply, action)) = pending.remove(&id)
                    {
                        let result = if let Some(error) = message.get_mut("error") {
                            Err(Fault::Server(error.take()))
                        } else {
                            message.get_mut("result")
                                .map(Value::take)
                                .ok_or(Fault::Protocol("result"))
                        };
                        if let (FollowUp::TurnStart(thread), Ok(response)) = (&action, &result) {
                            if let Some(state) = usage.get_mut(thread) {
                                state.started(response);
                            }
                            handler.observe(
                                "turn/start",
                                &json!({"threadId":thread,"turn":response["turn"]}),
                            );
                        }
                        let opened = result.as_ref().ok().and_then(|response| {
                            let id = nonempty(&response["thread"]["id"], "thread.id").ok();
                            match &action {
                                FollowUp::ThreadStart => id.map(str::to_owned),
                                FollowUp::ThreadResume(thread) => Some(id.unwrap_or(thread).to_owned()),
                                _ => None,
                            }
                        });
                        let delivered = reply.send(result).is_ok();
                        if let Some(thread) = opened {
                            let state = subscriptions.entry(thread.clone()).or_default();
                            state.needs_release = true;
                            if delivered && matches!(action, FollowUp::ThreadStart) {
                                state.active = true;
                            }
                            release_orphan(&mut subscriptions, &thread, &mut next_id, &out);
                        }
                    }
                    continue;
                };
                let method = method.to_owned();
                let params = message["params"].take();
                if let Some(id) = message.get_mut("id") {
                    let id = id.take();
                    if method == "item/tool/call" {
                        let call = match serde_json::from_value::<ToolCall>(params) {
                            Err(_) => Err(("invalidParams", "Invalid tool call".to_owned())),
                            Ok(call) => match handler.admit(&call) {
                                Err(message) => Err(("handler", message)),
                                Ok(()) => Ok(call),
                            },
                        };
                        tools.spawn(tool_response(id, call, handler.clone(), limit));
                    } else {
                        let _ = out.send(decision(id, &method));
                    }
                } else {
                    let mut usage_delta = None;
                    if let Some(thread) = params["threadId"].as_str() {
                        if method == "thread/tokenUsage/updated" {
                            usage_delta = usage.entry(thread.to_owned()).or_default().increment(&params);
                        } else if method == "turn/started"
                            && pending.values().any(|(_, action)| matches!(action, FollowUp::TurnStart(id) if id == thread))
                            && let Some(state) = usage.get_mut(thread)
                        {
                            state.started(&params);
                        }
                    }
                    handler.observe(&method, &params);
                    let _ = events.send(Event { method, params, usage_delta });
                }
            }
        }
    }
    // Release callers immediately on EOF, but finish replies already owed
    // to the server before closing its input.
    drop(requests);
    drop(pending);
    while let Some(result) = tools.join_next().await {
        if let Ok(response) = result {
            let _ = out.send(response);
        }
    }
    Ok(())
}

#[derive(Default)]
struct Usage {
    previous: Option<Value>,
    // Only resumed threads may have a pre-existing, already billed history.
    local_turns: Option<HashSet<String>>,
    local_reported: bool,
}

impl Usage {
    fn resumed() -> Self {
        Self {
            local_turns: Some(HashSet::new()),
            ..Self::default()
        }
    }

    fn started(&mut self, response: &Value) {
        if let Some(turns) = &mut self.local_turns
            && let Some(id) = response["turn"]["id"].as_str()
        {
            turns.insert(id.to_owned());
        }
    }

    fn increment(&mut self, params: &Value) -> Option<Value> {
        let total = &params["tokenUsage"]["total"];
        if !total.is_object() {
            return None;
        }
        if let Some(turns) = &self.local_turns {
            if !turns.contains(params["turnId"].as_str()?) {
                // A delayed history replay must not roll back a newer baseline.
                if !self.local_reported {
                    self.previous = Some(total.clone());
                }
                return None;
            }
            self.local_reported = true;
            if self.previous.is_none() {
                self.previous = Some(total.clone());
                let last = &params["tokenUsage"]["last"];
                return last.is_object().then(|| last.clone());
            }
        }
        let prior = self.previous.replace(total.clone());
        let mut delta = usage_delta(total, prior.as_ref());
        // The existing billing helper only needs the individual token categories.
        if let Some(old) = prior.and_then(|v| v["totalTokens"].as_u64())
            && let Some(new) = total["totalTokens"].as_u64()
        {
            delta["totalTokens"] = json!(new.checked_sub(old).unwrap_or(new));
        }
        Some(delta)
    }
}

fn decision(id: Value, method: &str) -> Value {
    let result = match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            json!({"decision":"decline"})
        }
        "item/permissions/requestApproval" => json!({"permissions":{},"scope":"turn"}),
        "mcpServer/elicitation/request" => json!({"action":"decline","content":null,"_meta":null}),
        "item/tool/requestUserInput" => json!({"answers":{}}),
        "applyPatchApproval" | "execCommandApproval" => {
            json!({"decision":{"denied":{"rejection":"Declined by Minuta"}}})
        }
        _ => {
            return json!({"id":id,"error":{"code":-32601,"message":"Unsupported App Server request"}});
        }
    };
    json!({"id":id,"result":result})
}

async fn tool_response(
    id: Value,
    call: Result<ToolCall, (&'static str, String)>,
    handler: Arc<impl ToolHandler>,
    limit: Duration,
) -> Value {
    let failure = |kind: &str, message: &str| {
        let text = json!({"error":{"kind":kind,"message":message}}).to_string();
        json!({"success":false,"contentItems":[{"type":"inputText","text":text}]})
    };
    let result = match call {
        Err((kind, message)) => failure(kind, &message),
        Ok(call) => {
            let invoke = AssertUnwindSafe(async { handler.call(call).await }).catch_unwind();
            match timeout(limit, invoke).await {
                Err(_) => failure("timeout", "Tool deadline exceeded"),
                Ok(Err(_)) => failure("panic", "Tool failed"),
                Ok(Ok(Err(message))) => failure("handler", &message),
                Ok(Ok(Ok(items))) => json!({"success":true,"contentItems":items}),
            }
        }
    };
    json!({"id":id,"result":result})
}
