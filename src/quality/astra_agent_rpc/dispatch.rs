use super::{Event, Fault, Request, ToolHandler};
use crate::quality::astra_codex::usage_delta;
use futures_util::FutureExt;
use serde_json::{Value, json};
use std::{collections::HashMap, io, panic::AssertUnwindSafe, sync::Arc, time::Duration};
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
    let mut previous = HashMap::new();
    let mut tools = JoinSet::new();
    let mut next_id = 0_u64;
    loop {
        // read_until retains a partial frame across select! cancellation.
        let mut frame = (&mut reader).take((MAX_LINE - line.len()) as u64);
        tokio::select! {
            request = requests.recv() => {
                let Some(request) = request else { break };
                let mut message = json!({"method":request.method});
                message["params"] = request.params;
                if let Some(reply) = request.reply {
                    if reply.is_closed() {
                        continue;
                    }
                    next_id += 1;
                    message["id"] = json!(next_id);
                    pending.insert(next_id, reply);
                    pending.retain(|_, tx| !tx.is_closed());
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
                        && let Some(reply) = pending.remove(&id)
                    {
                        let result = if let Some(error) = message.get_mut("error") {
                            Err(Fault::Server(error.take()))
                        } else {
                            message.get_mut("result")
                                .map(Value::take)
                                .ok_or(Fault::Protocol("result"))
                        };
                        let _ = reply.send(result);
                    }
                    continue;
                };
                let method = method.to_owned();
                let params = message["params"].take();
                if let Some(id) = message.get_mut("id") {
                    let id = id.take();
                    if method == "item/tool/call" {
                        tools.spawn(tool_response(id, params, handler.clone(), limit));
                    } else {
                        let _ = out.send(decision(id, &method));
                    }
                } else {
                    let usage_delta = if method == "thread/tokenUsage/updated" {
                        increment(&params, &mut previous)
                    } else {
                        None
                    };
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

fn increment(params: &Value, previous: &mut HashMap<String, Value>) -> Option<Value> {
    let thread = params["threadId"].as_str()?;
    let total = &params["tokenUsage"]["total"];
    if !total.is_object() {
        return None;
    }
    let prior = previous.insert(thread.to_owned(), total.clone());
    let mut delta = usage_delta(total, prior.as_ref());
    // The existing billing helper only needs the individual token categories.
    if let Some(old) = prior.and_then(|v| v["totalTokens"].as_u64())
        && let Some(new) = total["totalTokens"].as_u64()
    {
        delta["totalTokens"] = json!(new.checked_sub(old).unwrap_or(new));
    }
    Some(delta)
}

fn decision(id: Value, method: &str) -> Value {
    let result = match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            json!({"decision":"decline"})
        }
        "item/permissions/requestApproval" => json!({"permissions":{},"scope":"turn"}),
        "mcpServer/elicitation/request" => json!({"action":"decline","content":null,"_meta":null}),
        "item/tool/requestUserInput" => json!({"answers":{}}),
        "applyPatchApproval" | "execCommandApproval" => json!({"decision":"abort"}),
        _ => {
            return json!({"id":id,"error":{"code":-32601,"message":"Unsupported App Server request"}});
        }
    };
    json!({"id":id,"result":result})
}

async fn tool_response(
    id: Value,
    params: Value,
    handler: Arc<impl ToolHandler>,
    limit: Duration,
) -> Value {
    let failure = |kind: &str, message: &str| {
        let text = json!({"error":{"kind":kind,"message":message}}).to_string();
        json!({"success":false,"contentItems":[{"type":"inputText","text":text}]})
    };
    let result = match serde_json::from_value(params) {
        Err(_) => failure("invalidParams", "Invalid tool call"),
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
