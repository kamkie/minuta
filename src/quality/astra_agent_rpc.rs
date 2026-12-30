//! Bidirectional App Server transport for persisted Astra agent sessions.
//! The caller owns the event stream independently of outstanding RPCs.
use super::astra_codex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    process::{Child, Command},
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::timeout,
};

mod dispatch;
#[cfg(test)]
mod tests;

const LAUNCH: &[&str] = &[
    "app-server",
    "--disable",
    "hooks",
    "--disable",
    "apps",
    "--disable",
    "plugins",
    "--stdio",
];
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const DELETE_TIMEOUT: Duration = Duration::from_secs(90);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq)]
pub enum Fault {
    Launch(String),
    Disconnected,
    Timeout,
    Protocol(&'static str),
    Server(Value),
    ActiveWriter,
    NotSteerable,
}

type Result<T> = std::result::Result<T, Fault>;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub thread_id: String,
    pub turn_id: String,
    pub call_id: String,
    pub namespace: Option<String>,
    pub tool: String,
    pub arguments: Value,
    pub supported_result_format: Option<String>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum Content {
    #[serde(rename = "inputText")]
    Text { text: String },
    #[serde(rename = "inputImage")]
    Image { image_url: String },
    #[serde(rename = "inputAudio")]
    Audio { audio_url: String },
}

pub trait ToolHandler: Send + Sync + 'static {
    fn call(
        &self,
        call: ToolCall,
    ) -> impl Future<Output = std::result::Result<Vec<Content>, String>> + Send;
}

#[derive(Debug)]
pub struct Event {
    pub method: String,
    pub params: Value,
    /// Increment since the preceding report for this thread. Sum once per event.
    pub usage_delta: Option<Value>,
}

pub type Events = mpsc::UnboundedReceiver<Event>;

struct Request {
    method: &'static str,
    params: Value,
    reply: Option<oneshot::Sender<Result<Value>>>,
}

pub struct Rpc {
    requests: mpsc::UnboundedSender<Request>,
    pump: JoinHandle<()>,
    child: Option<Child>,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WebSearch {
    Disabled,
    Cached,
    Live,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Function {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defer_loading: Option<bool>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ToolSpec {
    Function(Function),
    Namespace {
        name: String,
        description: String,
        tools: Vec<NamespaceTool>,
    },
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum NamespaceTool {
    Function(Function),
}

pub struct ThreadOptions<'a> {
    pub model: &'a str,
    /// Persistent working directory chosen by the caller for start and resume.
    pub cwd: &'a Path,
    pub runtime_workspace_roots: Option<&'a [PathBuf]>,
    pub instructions: &'a str,
    pub allowed_mcp: &'a [&'a str],
    pub web_search: WebSearch,
}

#[derive(Debug, PartialEq)]
pub struct Thread {
    pub id: String,
    pub instruction_sources: Vec<PathBuf>,
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Approval {
    Never,
    OnRequest,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Low,
    Medium,
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "lowercase")]
pub enum Context {
    Application(String),
    Untrusted(String),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Turn {
    pub thread_id: String,
    pub input: Vec<Value>,
    pub effort: Effort,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<BTreeMap<String, Context>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
}

impl Rpc {
    pub async fn launch(cwd: &Path, handler: impl ToolHandler) -> Result<(Self, Events)> {
        let exe = astra_codex::executable().map_err(|e| Fault::Launch(e.into()))?;
        let mut cmd = Command::new(exe);
        cmd.args(LAUNCH)
            .current_dir(cwd)
            .env_remove("OPENAI_API_KEY")
            .env_remove("CODEX_API_KEY")
            .env_remove("OPENAI_BASE_URL")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000);
        let mut child = cmd.spawn().map_err(|e| Fault::Launch(e.to_string()))?;
        let (mut rpc, events) = Self::connect(
            child.stdout.take().ok_or(Fault::Disconnected)?,
            child.stdin.take().ok_or(Fault::Disconnected)?,
            handler,
            Duration::from_secs(2),
        );
        rpc.child = Some(child);
        rpc.initialize().await?;
        Ok((rpc, events))
    }

    fn connect(
        reader: impl AsyncRead + Unpin + Send + 'static,
        writer: impl AsyncWrite + Unpin + Send + 'static,
        handler: impl ToolHandler,
        tool_timeout: Duration,
    ) -> (Self, Events) {
        let (requests, incoming) = mpsc::unbounded_channel();
        let (events, receiver) = mpsc::unbounded_channel();
        let pump = tokio::spawn(dispatch::run(
            reader,
            writer,
            incoming,
            events,
            handler,
            tool_timeout,
        ));
        (
            Self {
                requests,
                pump,
                child: None,
            },
            receiver,
        )
    }

    async fn call(&self, method: &'static str, params: Value) -> Result<Value> {
        self.call_with_timeout(method, params, CALL_TIMEOUT).await
    }

    async fn call_with_timeout(
        &self,
        method: &'static str,
        params: Value,
        limit: Duration,
    ) -> Result<Value> {
        let (reply, response) = oneshot::channel();
        self.requests
            .send(Request {
                method,
                params,
                reply: Some(reply),
            })
            .map_err(|_| Fault::Disconnected)?;
        timeout(limit, response)
            .await
            .map_err(|_| Fault::Timeout)?
            .map_err(|_| Fault::Disconnected)?
    }

    async fn initialize(&self) -> Result<()> {
        self.call(
            "initialize",
            json!({
                "clientInfo":{"name":"minuta","title":"Minuta","version":env!("CARGO_PKG_VERSION")},
                "capabilities":{
                    "experimentalApi":true, "requestAttestation":false,
                    "optOutNotificationMethods":[
                        "item/agentMessage/delta","item/reasoning/summaryTextDelta",
                        "item/reasoning/summaryPartAdded","item/reasoning/textDelta"
                    ]
                }
            }),
        )
        .await?;
        self.requests
            .send(Request {
                method: "initialized",
                params: json!({}),
                reply: None,
            })
            .map_err(|_| Fault::Disconnected)
    }

    async fn mcp_config(&self, allowed: &[&str]) -> Result<Value> {
        let mut config = json!({"notify":[]});
        let mut params = json!({"detail":"toolsAndAuthOnly"});
        let mut seen = HashSet::new();
        loop {
            let page = self.call("mcpServerStatus/list", params.clone()).await?;
            for server in page["data"].as_array().ok_or(Fault::Protocol("data"))? {
                let name = nonempty(&server["name"], "name")?;
                if !allowed.contains(&name) {
                    config[format!("mcp_servers.{name}.enabled")] = json!(false);
                }
            }
            if page["nextCursor"].is_null() {
                return Ok(config);
            }
            let cursor = nonempty(&page["nextCursor"], "nextCursor")?;
            if !seen.insert(cursor.to_owned()) {
                return Err(Fault::Protocol("repeated nextCursor"));
            }
            params["cursor"] = json!(cursor);
        }
    }

    async fn thread_params(&self, options: &ThreadOptions<'_>) -> Result<Value> {
        if !options.cwd.is_absolute() {
            return Err(Fault::Protocol("cwd"));
        }
        let mut config = self.mcp_config(options.allowed_mcp).await?;
        config["web_search"] = json!(options.web_search);
        let mut params = json!({
            "model":options.model, "modelProvider":"openai", "cwd":options.cwd.to_str().ok_or(Fault::Protocol("cwd"))?,
            "sandbox":"read-only", "approvalPolicy":Approval::Never, "approvalsReviewer":"user",
            "useSearchMcp":false, "config":config, "developerInstructions":options.instructions
        });
        if let Some(roots) = options.runtime_workspace_roots {
            params["runtimeWorkspaceRoots"] = serde_json::to_value(roots)
                .map_err(|_| Fault::Protocol("runtimeWorkspaceRoots"))?;
        }
        Ok(params)
    }

    pub async fn start_thread(
        &self,
        options: &ThreadOptions<'_>,
        tools: Option<&[ToolSpec]>,
    ) -> Result<Thread> {
        let mut params = self.thread_params(options).await?;
        params["allowProviderModelFallback"] = json!(false);
        params["ephemeral"] = json!(false);
        params["historyMode"] = json!("paginated");
        params["serviceName"] = json!("minuta_astra_agent");
        if let Some(tools) = tools {
            params["dynamicTools"] = json!(tools);
        }
        verify_thread(self.call("thread/start", params).await?, options, None)
    }

    pub async fn resume(&self, id: &str, options: &ThreadOptions<'_>) -> Result<Thread> {
        let mut params = self.thread_params(options).await?;
        params["threadId"] = json!(id);
        params["excludeTurns"] = json!(true);
        verify_thread(self.call("thread/resume", params).await?, options, Some(id))
    }

    pub async fn set_name(&self, id: &str, name: &str) -> Result<()> {
        self.call("thread/name/set", json!({"threadId":id,"name":name}))
            .await?;
        Ok(())
    }

    pub async fn update_settings(&self, id: &str, approval: Approval) -> Result<()> {
        self.call(
            "thread/settings/update",
            json!({"threadId":id,"approvalPolicy":approval}),
        )
        .await?;
        Ok(())
    }

    pub async fn inject_items(&self, id: &str, items: Vec<Value>) -> Result<()> {
        let mut params = json!({"threadId":id});
        params["items"] = Value::Array(items);
        self.call("thread/inject_items", params).await?;
        Ok(())
    }

    pub async fn delete(&self, id: &str, limit: Duration) -> Result<()> {
        match self
            .call_with_timeout(
                "thread/delete",
                json!({"threadId":id}),
                limit.max(DELETE_TIMEOUT),
            )
            .await
        {
            Err(Fault::Server(error))
                if error["code"] == -32600
                    && error["message"]
                        .as_str()
                        .is_some_and(|s| s.to_ascii_lowercase().contains("active writer")) =>
            {
                Err(Fault::ActiveWriter)
            }
            result => result.map(drop),
        }
    }

    pub async fn start_turn(&self, turn: Turn) -> Result<String> {
        let response = self.call("turn/start", json!(turn)).await?;
        Ok(nonempty(&response["turn"]["id"], "turn.id")?.to_owned())
    }

    pub async fn steer(&self, thread: &str, expected: &str, input: Vec<Value>) -> Result<()> {
        if expected.trim().is_empty() {
            return Err(Fault::Protocol("expectedTurnId"));
        }
        let mut params = json!({"threadId":thread,"expectedTurnId":expected});
        params["input"] = Value::Array(input);
        match self.call("turn/steer", params).await {
            Ok(reply) if reply["turnId"] == expected => Ok(()),
            Ok(_) => Err(Fault::NotSteerable),
            Err(Fault::Server(error)) if non_steerable(&error) => Err(Fault::NotSteerable),
            Err(error) => Err(error),
        }
    }

    pub async fn interrupt(&self, thread: &str, turn: &str) -> Result<()> {
        self.call("turn/interrupt", json!({"threadId":thread,"turnId":turn}))
            .await?;
        Ok(())
    }

    pub async fn shutdown(self) -> Result<()> {
        self.shutdown_with_timeout(SHUTDOWN_TIMEOUT).await
    }

    async fn shutdown_with_timeout(self, limit: Duration) -> Result<()> {
        let Self {
            requests,
            mut pump,
            mut child,
        } = self;
        drop(requests);
        // Draining the writer closes stdin. Allow the server to release its
        // persisted thread writer before resorting to process termination.
        let graceful = async {
            (&mut pump).await.map_err(|_| Fault::Disconnected)?;
            if let Some(process) = &mut child {
                process.wait().await.map_err(|_| Fault::Disconnected)?;
            }
            Ok(())
        };
        match timeout(limit, graceful).await {
            Ok(result) => result,
            Err(_) => {
                pump.abort();
                if let Some(process) = &mut child {
                    let _ = process.start_kill();
                }
                Err(Fault::Timeout)
            }
        }
    }
}

fn nonempty<'a>(value: &'a Value, field: &'static str) -> Result<&'a str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(Fault::Protocol(field))
}

fn non_steerable(error: &Value) -> bool {
    let info = &error["data"]["codexErrorInfo"];
    if info.get("activeTurnNotSteerable").is_some() || info == "activeTurnNotSteerable" {
        return true;
    }
    let message = error["message"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    message.contains("turn")
        && [
            "mismatch",
            "does not match",
            "expected",
            "not active",
            "no active",
            "finished",
            "completed",
            "not steerable",
            "cannot steer",
        ]
        .iter()
        .any(|reason| message.contains(reason))
}

fn verify_thread(
    mut response: Value,
    options: &ThreadOptions<'_>,
    expected: Option<&str>,
) -> Result<Thread> {
    let id = nonempty(&response["thread"]["id"], "thread.id")?.to_owned();
    if expected.is_some_and(|expected| id != expected)
        || response["thread"]["ephemeral"] != false
        || response["model"] != options.model
        || response["modelProvider"] != "openai"
        || Path::new(nonempty(&response["cwd"], "cwd")?) != options.cwd
        || response["sandbox"]["type"] != "readOnly"
        || response["approvalPolicy"] != "never"
        || response["approvalsReviewer"] != "user"
    {
        return Err(Fault::Protocol("effective thread settings"));
    }
    let instruction_sources: Vec<PathBuf> =
        serde_json::from_value(response["instructionSources"].take())
            .map_err(|_| Fault::Protocol("instructionSources"))?;
    if instruction_sources
        .iter()
        .any(|path| path.as_os_str().is_empty())
    {
        return Err(Fault::Protocol("instructionSources"));
    }
    Ok(Thread {
        id,
        instruction_sources,
    })
}
