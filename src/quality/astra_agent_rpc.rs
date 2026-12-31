//! Bidirectional App Server transport for persisted and isolated Astra sessions.
//! The caller owns the event stream independently of outstanding RPCs.
use super::astra_codex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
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
    "--forced-login-method",
    "chatgpt",
];
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const MCP_TIMEOUT: Duration = Duration::from_secs(3);
const DELETE_TIMEOUT: Duration = Duration::from_secs(90);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq)]
pub enum Fault {
    Launch(String),
    Disconnected,
    Timeout,
    Protocol(&'static str),
    Server(Value),
    ChatGptRequired,
    Verification {
        thread_id: String,
        cause: Box<Fault>,
    },
    ActiveWriter,
    /// The server has no history of this thread.
    Missing,
    NoActiveTurn,
    StaleTurn {
        expected: String,
        actual: String,
    },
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

/// Handlers must be non-blocking and yield to the runtime so the deadline
/// can cancel their future while the reader continues to serve requests.
pub trait ToolHandler: Send + Sync + 'static {
    /// See a notification in wire order, before any later tool call is
    /// admitted. The response to turn/start arrives here as "turn/start".
    fn observe(&self, _method: &str, _params: &Value) {}
    /// Accept or refuse a call in wire order. The call itself runs later.
    fn admit(&self, _call: &ToolCall) -> std::result::Result<(), String> {
        Ok(())
    }
    fn call(
        &self,
        call: ToolCall,
    ) -> impl Future<Output = std::result::Result<Vec<Content>, String>> + Send;
}

#[derive(Debug)]
pub struct Event {
    pub method: String,
    pub params: Value,
    /// Increment since the preceding report. Resume replays are baseline-only.
    pub usage_delta: Option<Value>,
}

pub type Events = mpsc::UnboundedReceiver<Event>;

enum Request {
    Call {
        method: &'static str,
        params: Value,
        reply: Option<oneshot::Sender<Result<Value>>>,
    },
    EndResume {
        thread: String,
        outcome: ResumeOutcome,
    },
}

#[derive(Clone, Copy)]
enum ResumeOutcome {
    Abandoned,
    TimedOut,
    Accepted,
}

// Keep the claim through verification, including the gap between a successful
// oneshot send and the caller polling the response.
struct ResumeGuard<'a> {
    rpc: &'a Rpc,
    thread: &'a str,
    outcome: ResumeOutcome,
}

impl Drop for ResumeGuard<'_> {
    fn drop(&mut self) {
        let _ = self.rpc.requests.send(Request::EndResume {
            thread: self.thread.to_owned(),
            outcome: self.outcome,
        });
    }
}

pub struct Rpc {
    requests: mpsc::UnboundedSender<Request>,
    pump: JoinHandle<()>,
    child: Option<Child>,
    call_timeout: Duration,
}

pub struct LaunchOptions {
    pub tool_timeout: Duration,
}

impl Default for LaunchOptions {
    fn default() -> Self {
        Self {
            tool_timeout: Duration::from_secs(2),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WebSearch {
    Cached,
    Live,
    // Settings from a newer build may name a mode this one does not know.
    #[default]
    #[serde(other)]
    Disabled,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Function {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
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

#[derive(Clone, Copy, PartialEq)]
pub enum AgentKind {
    Persisted,
    Ephemeral,
    Followup,
}

pub enum ThreadMode<'a> {
    Agent {
        kind: AgentKind,
        compact_at: Option<u64>,
        allowed_mcp: &'a [&'a str],
        web_search: WebSearch,
        fast: bool,
    },
    IsolatedEphemeral {
        base_instructions: String,
    },
}

pub struct ThreadOptions<'a> {
    pub model: &'a str,
    /// Persistent working directory chosen by the caller for start and resume.
    pub cwd: &'a Path,
    pub runtime_workspace_roots: Option<&'a [PathBuf]>,
    pub instructions: &'a str,
    pub mode: ThreadMode<'a>,
}

#[derive(Debug, PartialEq)]
pub struct Thread {
    pub id: String,
    pub service_tier: Option<String>,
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
    High,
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

impl ThreadMode<'_> {
    fn approval(&self) -> Approval {
        match self {
            Self::Agent {
                kind: AgentKind::Followup,
                ..
            } => Approval::OnRequest,
            _ => Approval::Never,
        }
    }

    fn ephemeral(&self) -> bool {
        matches!(
            self,
            Self::IsolatedEphemeral { .. }
                | Self::Agent {
                    kind: AgentKind::Ephemeral,
                    ..
                }
        )
    }
}

impl Rpc {
    pub async fn launch(
        cwd: &Path,
        handler: impl ToolHandler,
        options: LaunchOptions,
    ) -> Result<(Self, Events)> {
        let exe = astra_codex::executable().map_err(|e| Fault::Launch(e.into()))?;
        let mut cmd = Command::new(exe);
        cmd.args(LAUNCH)
            .current_dir(normalize_cwd(cwd)?)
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
            options.tool_timeout,
        );
        rpc.child = Some(child);
        rpc.initialize().await?;
        rpc.verify_chatgpt_account().await?;
        Ok((rpc, events))
    }

    pub async fn verify_chatgpt_account(&self) -> Result<Option<String>> {
        let response = self
            .call("account/read", json!({"refreshToken":false}))
            .await?;
        let account = &response["account"];
        if account["type"] != "chatgpt" {
            return Err(Fault::ChatGptRequired);
        }
        Ok(account["email"].as_str().map(str::to_owned))
    }

    pub(super) fn connect(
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
                call_timeout: CALL_TIMEOUT,
            },
            receiver,
        )
    }

    async fn call(&self, method: &'static str, params: Value) -> Result<Value> {
        self.call_with_timeout(method, params, self.call_timeout)
            .await
    }

    #[cfg(test)]
    pub(super) fn limit_calls(&mut self, limit: Duration) {
        self.call_timeout = limit;
    }

    async fn call_with_timeout(
        &self,
        method: &'static str,
        params: Value,
        limit: Duration,
    ) -> Result<Value> {
        let (reply, response) = oneshot::channel();
        self.requests
            .send(Request::Call {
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
                        "item/reasoning/summaryTextDelta",
                        "item/reasoning/summaryPartAdded","item/reasoning/textDelta"
                    ]
                }
            }),
        )
        .await?;
        self.requests
            .send(Request::Call {
                method: "initialized",
                params: json!({}),
                reply: None,
            })
            .map_err(|_| Fault::Disconnected)
    }

    // Reading effective configuration includes project layers without starting
    // any servers. Keep each server name as one literal key, including dots.
    async fn disabled_servers(&self, cwd: &Path, allowed: &[&str]) -> Result<Map<String, Value>> {
        let response = self
            .call_with_timeout(
                "config/read",
                json!({"cwd":cwd,"excludeOrigins":true}),
                MCP_TIMEOUT,
            )
            .await?;
        let config = response["config"]
            .as_object()
            .ok_or(Fault::Protocol("config"))?;
        let mut disabled = Map::new();
        if let Some(servers) = config.get("mcp_servers") {
            for name in servers
                .as_object()
                .ok_or(Fault::Protocol("mcp_servers"))?
                .keys()
            {
                if !allowed.contains(&name.as_str()) {
                    disabled.insert(name.clone(), json!({"enabled":false}));
                }
            }
        }
        Ok(disabled)
    }

    async fn verify_servers(
        &self,
        id: &str,
        allowed: &[&str],
        disabled: &Map<String, Value>,
    ) -> Result<()> {
        // An unfiltered list waits for every enabled MCP server to finish
        // starting. Named lookups reuse the thread's individual connections.
        for name in disabled.keys() {
            self.verify_status(id, Some(name), disabled).await?;
        }
        if allowed.is_empty() {
            self.verify_status(id, None, disabled).await?;
        }
        Ok(())
    }

    async fn verify_status(
        &self,
        id: &str,
        target: Option<&str>,
        disabled: &Map<String, Value>,
    ) -> Result<()> {
        let mut params = json!({"threadId":id,"detail":"toolsAndAuthOnly"});
        if let Some(name) = target {
            params["serverName"] = json!(name);
        }
        let mut seen = HashSet::new();
        loop {
            let page = self.call("mcpServerStatus/list", params.clone()).await?;
            for server in page["data"].as_array().ok_or(Fault::Protocol("data"))? {
                let name = nonempty(&server["name"], "name")?;
                // Disabled entries can remain in the catalog. An unavailable
                // runtime status alone is not evidence that a server is off.
                let inactive = match server["runtimeStatus"].as_str() {
                    Some("disabled") => true,
                    Some("notStarted") | None => disabled.contains_key(name),
                    _ => false,
                };
                if !inactive
                    || server["enabled"] == true
                    || server["tools"]
                        .as_object()
                        .is_some_and(|tools| !tools.is_empty())
                {
                    return Err(Fault::Protocol("unexpected enabled MCP server"));
                }
            }
            if page["nextCursor"].is_null() {
                return Ok(());
            }
            let cursor = nonempty(&page["nextCursor"], "nextCursor")?;
            if !seen.insert(cursor.to_owned()) {
                return Err(Fault::Protocol("repeated nextCursor"));
            }
            params["cursor"] = json!(cursor);
        }
    }

    pub async fn start_thread(
        &self,
        options: &ThreadOptions<'_>,
        tools: Option<&[ToolSpec]>,
    ) -> Result<Thread> {
        self.open_thread(options, tools, None, CALL_TIMEOUT).await
    }

    pub async fn resume(&self, id: &str, options: &ThreadOptions<'_>) -> Result<Thread> {
        self.open_thread(options, None, Some(id), CALL_TIMEOUT)
            .await
    }

    async fn open_thread(
        &self,
        options: &ThreadOptions<'_>,
        tools: Option<&[ToolSpec]>,
        resume: Option<&str>,
        limit: Duration,
    ) -> Result<Thread> {
        let cwd = normalize_cwd(options.cwd)?;
        let mut params = json!({
            "model":options.model, "modelProvider":"openai", "cwd":cwd,
            "sandbox":"read-only", "approvalPolicy":options.mode.approval(), "approvalsReviewer":"user",
            "useSearchMcp":false, "config":{"notify":[]}, "developerInstructions":options.instructions
        });
        if let Some(roots) = options.runtime_workspace_roots {
            params["runtimeWorkspaceRoots"] = serde_json::to_value(roots)
                .map_err(|_| Fault::Protocol("runtimeWorkspaceRoots"))?;
        }
        let method = if let Some(id) = resume {
            params["threadId"] = json!(id);
            params["excludeTurns"] = json!(true);
            "thread/resume"
        } else {
            params["allowProviderModelFallback"] = json!(false);
            if let Some(tools) = tools {
                params["dynamicTools"] = json!(tools);
            }
            "thread/start"
        };
        let policy = match &options.mode {
            ThreadMode::Agent {
                kind,
                compact_at,
                allowed_mcp,
                web_search,
                fast,
            } => {
                if options.mode.ephemeral() && resume.is_some()
                    || *kind == AgentKind::Followup && resume.is_none()
                {
                    return Err(Fault::Protocol("invalid agent session"));
                }
                let disabled = self.disabled_servers(&cwd, allowed_mcp).await?;
                // Enable the tier selector even when starting at the default
                // tier. settings/update cannot change feature flags later.
                // A nested features table replaces the launch-time overrides
                // on Codex 0.180, re-enabling apps and plugins.
                params["config"]["features.fast_mode"] = json!(true);
                if let Some(limit) = compact_at {
                    params["config"]["model_auto_compact_token_limit"] = json!(limit);
                }
                params["serviceTier"] = json!(fast.then_some("fast"));
                params["config"]["web_search"] = json!(web_search);
                if !disabled.is_empty() {
                    params["config"]["mcp_servers"] = Value::Object(disabled.clone());
                }
                if resume.is_none() {
                    params["ephemeral"] = json!(options.mode.ephemeral());
                    if !options.mode.ephemeral() {
                        params["historyMode"] = json!("paginated");
                    }
                    params["serviceName"] = json!("minuta_astra_agent");
                }
                Some((*allowed_mcp, disabled))
            }
            ThreadMode::IsolatedEphemeral { base_instructions } => {
                if resume.is_some() {
                    return Err(Fault::Protocol("cannot resume ephemeral thread"));
                }
                params["ephemeral"] = json!(true);
                params["isolatedDynamicTools"] = json!(true);
                params["environments"] = json!([]);
                params["selectedCapabilityRoots"] = json!([]);
                params["baseInstructions"] = json!(base_instructions);
                params["config"]["web_search"] = json!("disabled");
                if tools.is_none() {
                    params["dynamicTools"] = json!([]);
                }
                None
            }
        };

        let mut claim = resume.map(|thread| ResumeGuard {
            rpc: self,
            thread,
            outcome: ResumeOutcome::Abandoned,
        });
        let response = match self.call_with_timeout(method, params, limit).await {
            Err(Fault::Timeout) => {
                if let Some(claim) = &mut claim {
                    claim.outcome = ResumeOutcome::TimedOut;
                }
                return Err(Fault::Timeout);
            }
            result => result.map_err(writer_error)?,
        };
        let id = nonempty(&response["thread"]["id"], "thread.id")
            .ok()
            .or(resume)
            .ok_or(Fault::Protocol("thread.id"))?
            .to_owned();
        let verified = async {
            let thread = verify_thread(response, options, resume, &cwd)?;
            if let Some((allowed, disabled)) = policy {
                timeout(
                    MCP_TIMEOUT,
                    self.verify_servers(&thread.id, allowed, &disabled),
                )
                .await
                .map_err(|_| Fault::Timeout)??;
            }
            Ok(thread)
        }
        .await;
        match verified {
            Ok(thread) => {
                if let Some(claim) = &mut claim {
                    claim.outcome = ResumeOutcome::Accepted;
                }
                Ok(thread)
            }
            Err(cause) => {
                // Preserve the persisted thread and its ID for recovery, even
                // when the server also fails to release our subscription.
                if resume.is_none() {
                    let _ = self.unsubscribe(&id).await;
                }
                Err(Fault::Verification {
                    thread_id: id,
                    cause: Box::new(cause),
                })
            }
        }
    }

    pub async fn unsubscribe(&self, id: &str) -> Result<()> {
        self.call_with_timeout(
            "thread/unsubscribe",
            json!({"threadId":id}),
            Duration::from_secs(3),
        )
        .await?;
        Ok(())
    }

    pub async fn set_name(&self, id: &str, name: &str) -> Result<()> {
        self.call("thread/name/set", json!({"threadId":id,"name":name}))
            .await?;
        Ok(())
    }

    pub async fn set_fast(&self, id: &str, fast: bool) -> Result<()> {
        self.call(
            "thread/settings/update",
            json!({
                "threadId": id, "serviceTier": fast.then_some("fast")
            }),
        )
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
        self.call_with_timeout(
            "thread/delete",
            json!({"threadId":id}),
            limit.max(DELETE_TIMEOUT),
        )
        .await
        .map_err(writer_error)?;
        Ok(())
    }

    pub async fn start_turn(&self, turn: Turn) -> Result<String> {
        let response = self.call("turn/start", json!(turn)).await?;
        Ok(nonempty(&response["turn"]["id"], "turn.id")?.to_owned())
    }

    pub async fn steer(
        &self,
        thread: &str,
        expected: &str,
        input: Vec<Value>,
        additional_context: Option<&BTreeMap<String, Context>>,
    ) -> Result<()> {
        if expected.trim().is_empty() {
            return Err(Fault::Protocol("expectedTurnId"));
        }
        let mut params = json!({"threadId":thread,"expectedTurnId":expected});
        params["input"] = Value::Array(input);
        if let Some(context) = additional_context {
            params["additionalContext"] = json!(context);
        }
        let reply = self.call("turn/steer", params).await.map_err(steer_error)?;
        let actual = nonempty(&reply["turnId"], "turnId")?;
        if actual != expected {
            return Err(Fault::StaleTurn {
                expected: expected.into(),
                actual: actual.into(),
            });
        }
        Ok(())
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
            ..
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

fn writer_error(fault: Fault) -> Fault {
    if let Fault::Server(error) = &fault
        && error["code"] == -32600
        && let Some(message) = error["message"].as_str()
    {
        let message = message.to_ascii_lowercase();
        if message.contains("active writer") {
            return Fault::ActiveWriter;
        }
        // codex-cli 0.180.0 answers thread/resume of an unknown ID like this.
        if message.contains("no rollout found") {
            return Fault::Missing;
        }
    }
    fault
}

fn steer_error(fault: Fault) -> Fault {
    let Fault::Server(error) = &fault else {
        return fault;
    };
    let info = &error["data"]["codexErrorInfo"];
    if info.get("activeTurnNotSteerable").is_some() || info == "activeTurnNotSteerable" {
        return Fault::NotSteerable;
    }
    let message = error["message"].as_str().unwrap_or_default();
    if message == "no active turn to steer" {
        return Fault::NoActiveTurn;
    }
    if let Some((expected, actual)) = message
        .strip_prefix("expected active turn id `")
        .and_then(|s| s.strip_suffix('`'))
        .and_then(|s| s.split_once("` but found `"))
    {
        return Fault::StaleTurn {
            expected: expected.to_owned(),
            actual: actual.to_owned(),
        };
    }
    fault
}

fn normalize_cwd(path: &Path) -> Result<PathBuf> {
    let raw = path.to_str().ok_or(Fault::Protocol("cwd"))?;
    #[cfg(windows)]
    let raw = {
        let path = raw.replace('/', r"\");
        if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{unc}")
        } else {
            path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
        }
    };
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err(Fault::Protocol("cwd"));
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other),
        }
    }
    Ok(normalized)
}

fn same_cwd(actual: &Path, expected: &Path) -> bool {
    #[cfg(windows)]
    return actual.to_string_lossy().to_lowercase() == expected.to_string_lossy().to_lowercase();
    #[cfg(not(windows))]
    return actual == expected;
}

fn verify_thread(
    mut response: Value,
    options: &ThreadOptions<'_>,
    expected: Option<&str>,
    cwd: &Path,
) -> Result<Thread> {
    let id = nonempty(&response["thread"]["id"], "thread.id")?.to_owned();
    let isolated = matches!(options.mode, ThreadMode::IsolatedEphemeral { .. });
    let effective = normalize_cwd(Path::new(nonempty(&response["cwd"], "cwd")?))?;
    if expected.is_some_and(|expected| id != expected)
        || response["thread"]["ephemeral"] != options.mode.ephemeral()
        || (response["isolatedDynamicTools"] == true) != isolated
        || response["model"] != options.model
        || response["modelProvider"] != "openai"
        || !same_cwd(&effective, cwd)
        || response["sandbox"]["type"] != "readOnly"
        || response["sandbox"]["networkAccess"] != false
        || response["approvalPolicy"] != json!(options.mode.approval())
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
        service_tier: response["serviceTier"].as_str().map(str::to_owned),
    })
}
