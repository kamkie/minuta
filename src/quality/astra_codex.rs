//! One hidden Codex App Server per pass. Standalone transcription uses
//! isolated windows. Astra Live retains a single ephemeral meeting thread.
use super::astra_api::MODEL;
use crate::{i18n::tr, pricing, store};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};

#[derive(Debug, PartialEq)]
pub(super) enum Fault {
    Permanent(String),
    Transient(String),
}

impl From<String> for Fault {
    fn from(message: String) -> Self {
        Self::Permanent(message)
    }
}

impl From<Fault> for String {
    fn from(fault: Fault) -> String {
        match fault {
            Fault::Transient(message) | Fault::Permanent(message) => message,
        }
    }
}

type Result<T> = std::result::Result<T, Fault>;

pub(super) fn unavailable() -> Fault {
    tr(
        "Codex did not complete Astra transcription.",
        "Codex nie ukończył transkrypcji Astrą.",
    )
    .to_owned()
    .into()
}
pub(super) fn sign_in() -> Fault {
    tr(
        "Sign in to ChatGPT in Codex.",
        "Zaloguj się do ChatGPT w programie Codex.",
    )
    .to_owned()
    .into()
}
pub(super) fn failure(error: &Value) -> Fault {
    classify_failure(error, unavailable, None)
}

pub(super) fn renewal_failure(error: &Value) -> Fault {
    let status = [
        &error["httpStatusCode"],
        &error["data"]["httpStatusCode"],
        &error["code"],
    ]
    .into_iter()
    .filter_map(Value::as_u64)
    .find(|status| (400..=499).contains(status));
    classify_failure(error, disconnected, status)
}

fn classify_failure(error: &Value, unknown: fn() -> Fault, status: Option<u64>) -> Fault {
    let info = error
        .get("codexErrorInfo")
        .unwrap_or(&error["data"]["codexErrorInfo"]);
    // Transport failures carry their HTTP status under the variant name.
    let variant = info.as_object().and_then(|o| o.iter().next());
    let code = info
        .as_str()
        .or_else(|| variant.map(|(key, _)| key.as_str()));
    let status = variant
        .and_then(|(_, v)| v["httpStatusCode"].as_u64())
        .or(status);
    if matches!(status, Some(400..=499)) {
        return match status {
            Some(401) => sign_in(),
            Some(408) => disconnected(),
            Some(429) => limit_reached(),
            _ => unavailable(),
        };
    }
    match code {
        Some("unauthorized") => sign_in(),
        Some("usageLimitExceeded" | "sessionBudgetExceeded" | "rateLimitExceeded") => {
            limit_reached()
        }
        Some(
            "httpConnectionFailed"
            | "responseStreamConnectionFailed"
            | "responseStreamDisconnected"
            | "responseTooManyFailedAttempts"
            | "internalServerError",
        ) => disconnected(),
        Some("modelNotFound") => tr(
            "Astra is unavailable in Codex.",
            "Astra jest niedostępna w Codex.",
        )
        .to_owned()
        .into(),
        Some("serverOverloaded") => Fault::Transient(
            tr(
                "Codex is busy. Try again later.",
                "Codex jest przeciążony. Spróbuj ponownie później.",
            )
            .into(),
        ),
        _ => unknown(),
    }
}
fn limit_reached() -> Fault {
    Fault::Permanent(
        tr(
            "Codex usage limit reached. Try again later.",
            "Osiągnięto limit użycia Codex. Spróbuj ponownie później.",
        )
        .into(),
    )
}
pub(super) fn deadline() -> Fault {
    Fault::Transient(
        tr(
            "Codex timed out.",
            "Przekroczono czas oczekiwania na Codex.",
        )
        .into(),
    )
}
pub(super) fn disconnected() -> Fault {
    Fault::Transient(unavailable().into())
}

// Launch the native executable directly, including npm's bundled Windows
// runtime. This avoids shell wrappers and leaves a single child to stop.
pub(super) fn executable() -> Result<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path).filter(|dir| dir.is_absolute()) {
        for name in [
            "codex.exe",
            "node_modules/@openai/codex/node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin/codex.exe",
        ] {
            let file = dir.join(name);
            if file.is_file() {
                return Ok(file);
            }
        }
    }
    Err(tr(
        "Codex is not installed or is missing from PATH.",
        "Nie znaleziono Codex w zmiennej PATH.",
    )
    .to_owned()
    .into())
}

pub(super) struct Server {
    rpc: Rpc<ChildStdout, ChildStdin>,
    reusable: bool,
    process: Child,
    _cwd: tempfile::TempDir,
}

impl Drop for Server {
    fn drop(&mut self) {
        // Windows holds a handle to the working directory until the child
        // exits. Terminate before dropping TempDir, even on startup failure.
        let _ = self.process.start_kill();
        let until = std::time::Instant::now() + Duration::from_millis(250);
        while matches!(self.process.try_wait(), Ok(None)) && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

impl Server {
    pub async fn start() -> Result<Self> {
        let cwd = tempfile::tempdir().map_err(|_| unavailable())?;
        let mut cmd = Command::new(executable()?);
        cmd.args(["app-server", "--stdio", "--forced-login-method", "chatgpt"])
            .env_remove("OPENAI_API_KEY")
            .env_remove("CODEX_API_KEY")
            .env_remove("OPENAI_BASE_URL")
            .current_dir(cwd.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000);
        let mut child = cmd.spawn().map_err(|_| unavailable())?;
        let rpc = Rpc::new(
            child.stdout.take().ok_or_else(unavailable)?,
            child.stdin.take().ok_or_else(unavailable)?,
        );
        let mut server = Self {
            rpc,
            reusable: true,
            process: child,
            _cwd: cwd,
        };
        timeout(Duration::from_secs(15), server.rpc.initialize())
            .await
            .map_err(|_| deadline())??;
        Ok(server)
    }

    pub(super) fn expect_login(&mut self, login: Option<String>) {
        self.rpc.expected_login = login;
    }

    pub(super) async fn meeting(&mut self, instructions: &str) -> Result<String> {
        timeout(
            Duration::from_secs(20),
            self.rpc
                .start_thread("You are Minuta's live meeting assistant.", instructions),
        )
        .await
        .map_err(|_| deadline())?
    }

    pub(super) async fn update(
        &mut self,
        thread: &str,
        text: String,
        wav: Vec<u8>,
        schema: Value,
        bill: &mut impl FnMut(pricing::Charge) -> store::Result<()>,
    ) -> Result<String> {
        let mut input = vec![json!({"type":"text","text":text})];
        if !wav.is_empty() {
            let mut url = String::from("data:audio/wav;base64,");
            STANDARD.encode_string(wav, &mut url);
            input.push(json!({"type":"audio","url":url}));
        }
        let params = json!({"threadId":thread,"effort":"low","input":input,"outputSchema":schema});
        self.rpc
            .run(thread, params, Duration::from_secs(90), bill)
            .await
    }

    /// One short command on a fresh isolated thread. The live update path
    /// already uses low effort and supports the same inline WAV input.
    pub async fn command_clip(
        &mut self,
        wav: Vec<u8>,
        prompt: String,
        schema: Value,
        bill: &mut impl FnMut(pricing::Charge) -> store::Result<()>,
    ) -> Result<String> {
        let thread = self.rpc.thread().await?;
        self.update(&thread, prompt, wav, schema, bill).await
    }

    pub async fn transcribe(
        &mut self,
        wav: Vec<u8>,
        prompt: String,
        schema: Value,
        bill: &mut impl FnMut(pricing::Charge) -> store::Result<()>,
    ) -> Result<String> {
        if !self.reusable {
            let identity = self.rpc.expected_login.clone();
            *self = Self::start().await?;
            self.rpc.expected_login = identity;
        }
        let thread = timeout(Duration::from_secs(20), self.rpc.thread())
            .await
            .map_err(|_| deadline())??;
        let result = self
            .rpc
            .turn(thread.clone(), wav, prompt, schema, bill)
            .await;
        // Release the completed audio thread before the next live window.
        if result.is_ok() {
            // A cancelled read can leave part of a JSON line on stdout.
            // Never use that stream for the next window.
            self.reusable = matches!(
                timeout(
                    Duration::from_secs(2),
                    self.rpc
                        .call("thread/unsubscribe", json!({"threadId":thread})),
                )
                .await,
                Ok(Ok(_))
            );
        }
        result
    }
}

pub async fn review_login() -> store::Result<String> {
    let mut server = Server::start().await?;
    let auth = timeout(
        Duration::from_secs(10),
        server
            .rpc
            .call("account/read", json!({"refreshToken":false})),
    )
    .await
    .map_err(|_| deadline())??;
    if auth["account"]["type"] != "chatgpt" {
        return Err(sign_in().into());
    }
    auth["account"]["email"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| sign_in().into())
}

struct Rpc<R, W> {
    reader: BufReader<R>,
    writer: W,
    id: u64,
    expected_login: Option<String>,
    previous_usage: Option<(String, Value)>,
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Rpc<R, W> {
    fn new(reader: R, writer: W) -> Self {
        Self {
            reader: BufReader::new(reader),
            writer,
            id: 0,
            expected_login: None,
            previous_usage: None,
        }
    }

    async fn send(&mut self, message: Value) -> Result<()> {
        let mut line = serde_json::to_vec(&message).map_err(|_| unavailable())?;
        drop(message);
        line.push(b'\n');
        self.writer
            .write_all(&line)
            .await
            .map_err(|_| disconnected())?;
        self.writer.flush().await.map_err(|_| disconnected())
    }

    async fn next(&mut self) -> Result<Value> {
        // App Server can echo inline WAV input in a userMessage event.
        let mut line = Vec::new();
        (&mut self.reader)
            .take(64 * 1024 * 1024)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| disconnected())?;
        if line.last() != Some(&b'\n') {
            return Err(disconnected());
        }
        let msg: Value = serde_json::from_slice(&line).map_err(|_| unavailable())?;
        if let Some(error) = msg.get("error")
            && (msg.get("id").is_none() || msg["id"] == self.id)
        {
            return Err(failure(error));
        }
        if msg["method"] == "error" && msg["params"]["willRetry"] != true {
            return Err(failure(&msg["params"]["error"]));
        }
        if (msg.get("id").is_some() && msg.get("method").is_some())
            || msg["method"] == "model/rerouted"
        {
            return Err(unavailable());
        }
        Ok(msg)
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.id += 1;
        let mut msg = json!({"id":self.id,"method":method});
        msg["params"] = params;
        self.send(msg).await?;
        loop {
            let mut msg = self.next().await?;
            if msg["id"] == self.id {
                return msg
                    .get_mut("result")
                    .map(Value::take)
                    .ok_or_else(unavailable);
            }
        }
    }

    async fn initialize(&mut self) -> Result<()> {
        self.call("initialize",json!({"clientInfo":{"name":"minuta","title":"Minuta","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}})).await?;
        self.send(json!({"method":"initialized","params":{}})).await
    }

    async fn thread(&mut self) -> Result<String> {
        self.start_thread(
            "You transcribe recorded speech.",
            "Return the timestamped transcript in the requested JSON schema.",
        )
        .await
    }

    async fn start_thread(&mut self, role: &str, instructions: &str) -> Result<String> {
        let auth = self
            .call("account/read", json!({"refreshToken":false}))
            .await?;
        if auth["account"]["type"] != "chatgpt" {
            return Err(sign_in());
        }
        if self
            .expected_login
            .as_deref()
            .is_some_and(|login| Some(login) != auth["account"]["email"].as_str())
        {
            return Err(tr(
                "The Codex account changed. Start the review again.",
                "Zmieniono konto Codex. Uruchom weryfikację ponownie.",
            )
            .to_owned()
            .into());
        }
        let started = self
            .call(
                "thread/start",
                json!({
                    "model":MODEL, "modelProvider":"openai", "allowProviderModelFallback":false,
                    "sandbox":"read-only","approvalPolicy":"never",
                    "ephemeral":true,"isolatedDynamicTools":true,"environments":[],
                    "selectedCapabilityRoots":[],"dynamicTools":[],
                    "baseInstructions":role, "developerInstructions":instructions
                }),
            )
            .await?;
        if started["model"] != MODEL
            || started["modelProvider"] != "openai"
            || started["thread"]["ephemeral"] != true
            || started["isolatedDynamicTools"] != true
            || started["sandbox"]["type"] != "readOnly"
            || started["sandbox"]["networkAccess"] != false
        {
            return Err(unavailable());
        }
        started["thread"]["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(unavailable)
    }

    async fn turn(
        &mut self,
        thread: String,
        wav: Vec<u8>,
        prompt: String,
        schema: Value,
        bill: &mut impl FnMut(pricing::Charge) -> store::Result<()>,
    ) -> Result<String> {
        let limit = Duration::from_secs(90 + wav.len() as u64 / 48000);
        let mut url = String::from("data:audio/wav;base64,");
        STANDARD.encode_string(wav, &mut url);
        let mut params = json!({"threadId":thread,"effort":"medium","input":[{"type":"text","text":prompt},{"type":"audio"}],"outputSchema":schema});
        params["input"][1]["url"] = Value::String(url);
        self.run(&thread, params, limit, bill).await
    }

    async fn run(
        &mut self,
        thread: &str,
        params: Value,
        limit: Duration,
        bill: &mut impl FnMut(pricing::Charge) -> store::Result<()>,
    ) -> Result<String> {
        // Usage notifications are cumulative. Preserve the most recent report
        // even when a disconnect or timeout prevents transcript replacement.
        struct Pending<'a, F: FnMut(pricing::Charge) -> store::Result<()>> {
            usage: Value,
            bill: &'a mut F,
        }
        impl<F: FnMut(pricing::Charge) -> store::Result<()>> Drop for Pending<'_, F> {
            fn drop(&mut self) {
                // Stop can cancel a slow live request before its RPC timeout.
                if !self.usage.is_null() {
                    let _ = (self.bill)(charge(&self.usage));
                }
            }
        }
        let mut pending = Pending {
            usage: Value::Null,
            bill,
        };
        let answer = timeout(limit, self.receive(thread, params, &mut pending.usage))
            .await
            .unwrap_or_else(|_| Err(deadline()));
        let usage = pending.usage.take();
        if answer.is_ok() || !usage.is_null() {
            (pending.bill)(charge(&usage))?;
        }
        answer
    }

    async fn receive(&mut self, thread: &str, params: Value, usage: &mut Value) -> Result<String> {
        let started = self.call("turn/start", params).await?;
        let id = started["turn"]["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(unavailable)?;
        let mut answer = None;
        let previous = self
            .previous_usage
            .as_ref()
            .filter(|(id, _)| id == thread)
            .map(|(_, v)| v.clone());
        loop {
            let event = self.next().await?;
            let p = &event["params"];
            if p["threadId"] != thread {
                continue;
            }
            match event["method"].as_str() {
                Some("item/started" | "item/completed")
                    if matches!(
                        p["item"]["type"].as_str(),
                        Some(
                            "commandExecution"
                                | "fileChange"
                                | "mcpToolCall"
                                | "dynamicToolCall"
                                | "webSearch"
                                | "collabAgentToolCall"
                                | "imageGeneration"
                        )
                    ) =>
                {
                    return Err(unavailable());
                }
                Some("thread/tokenUsage/updated")
                    if p["turnId"] == id && p["tokenUsage"]["total"].is_object() =>
                {
                    let total = &p["tokenUsage"]["total"];
                    *usage = usage_delta(total, previous.as_ref());
                    self.previous_usage = Some((thread.to_owned(), total.clone()));
                }
                Some("item/completed")
                    if p["turnId"] == id
                        && p["item"]["type"] == "agentMessage"
                        && p["item"]["phase"] != "commentary" =>
                {
                    answer = p["item"]["text"].as_str().map(str::to_owned);
                }
                Some("turn/completed") if p["turn"]["id"] == id => {
                    if p["turn"]["status"] != "completed" {
                        return Err(failure(&p["turn"]["error"]));
                    }
                    return answer.ok_or_else(unavailable);
                }
                _ => {}
            }
        }
    }
}

pub(super) fn usage_delta(total: &Value, previous: Option<&Value>) -> Value {
    let mut usage = total.clone();
    if let Some(prior) = previous {
        for key in [
            "inputTokens",
            "cachedInputTokens",
            "outputTokens",
            "reasoningOutputTokens",
            "cacheWriteInputTokens",
        ] {
            if let (Some(n), Some(old)) = (total[key].as_u64(), prior[key].as_u64()) {
                usage[key] = json!(n.checked_sub(old).unwrap_or(n));
            }
        }
    }
    usage
}

pub(super) fn charge(usage: &Value) -> pricing::Charge {
    pricing::price(
        MODEL,
        &json!({"usage":{
            "input_tokens":usage["inputTokens"],"output_tokens":usage["outputTokens"],
            "input_tokens_details":{"cached_tokens":usage["cachedInputTokens"],"cache_write_tokens":usage["cacheWriteInputTokens"]},
            "output_tokens_details":{"reasoning_tokens":usage["reasoningOutputTokens"]}
        }}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retained_thread_bills_the_increment_only() {
        let first = json!({"inputTokens":1200,"cachedInputTokens":600,"outputTokens":220});
        let total = json!({"inputTokens":3100,"cachedInputTokens":1800,"outputTokens":395});
        let delta = usage_delta(&total, Some(&first));
        assert_eq!(
            delta,
            json!({"inputTokens":1900,"cachedInputTokens":1200,"outputTokens":175})
        );
        assert_eq!(usage_delta(&first, None), first);
    }
    fn stream(events: &[Value]) -> Vec<u8> {
        events
            .iter()
            .flat_map(|x| format!("{x}\n").into_bytes())
            .collect()
    }
    #[test]
    fn astra_codex_recognizes_transport_errors_and_http_limits() {
        for (code, transient) in [
            (Value::Null, true),
            (json!(503), true),
            (json!(408), true),
            (json!(429), false),
            (json!(401), false),
            (json!(403), false),
        ] {
            for kind in [
                "httpConnectionFailed",
                "responseStreamConnectionFailed",
                "responseStreamDisconnected",
                "responseTooManyFailedAttempts",
            ] {
                let info = json!({(kind):{"httpStatusCode":code}});
                for error in [
                    json!({"codexErrorInfo":info}),
                    json!({"data":{"codexErrorInfo":info}}),
                ] {
                    assert_eq!(matches!(failure(&error), Fault::Transient(_)), transient);
                }
            }
        }
        assert!(matches!(
            failure(&json!({"codexErrorInfo":"internalServerError"})),
            Fault::Transient(_)
        ));
    }

    #[tokio::test]
    async fn astra_codex_distinguishes_login_limits_and_model_errors() {
        let input = stream(&[
            json!({"method":"error","params":{"willRetry":false,"error":{"codexErrorInfo":"usageLimitExceeded","message":"private"}}}),
            json!({"id":0,"error":{"data":{"codexErrorInfo":"unauthorized"}}}),
            json!({"method":"error","params":{"error":{"codexErrorInfo":"modelNotFound"}}}),
        ]);
        let mut rpc = Rpc::new(input.as_slice(), Vec::new());
        let quota = rpc.next().await.unwrap_err();
        assert_ne!(quota, sign_in());
        assert_ne!(quota, unavailable());
        assert!(matches!(&quota, Fault::Permanent(s) if !s.contains("private")));
        assert!(matches!(
            failure(&json!({"codexErrorInfo":"rateLimitExceeded"})),
            Fault::Permanent(_)
        ));
        assert!(matches!(
            failure(&json!({"codexErrorInfo":"serverOverloaded"})),
            Fault::Transient(_)
        ));
        assert_eq!(rpc.next().await.unwrap_err(), sign_in());
        let model = rpc.next().await.unwrap_err();
        assert_ne!(model, quota);
        assert_ne!(model, unavailable());
    }

    #[tokio::test]
    async fn astra_codex_ignores_stale_rpc_errors() {
        let input = stream(&[
            json!({"id":1,"error":{"code":-32601}}),
            json!({"id":2,"result":{"ok":true}}),
        ]);
        let mut rpc = Rpc::new(input.as_slice(), Vec::new());
        rpc.id = 1;
        assert_eq!(
            rpc.call("account/read", json!({})).await.unwrap()["ok"],
            true
        );
    }

    #[tokio::test]
    #[ignore = "Checks the local Codex login, sends no meeting data"]
    async fn review_login_probe() {
        assert!(!review_login().await.unwrap().is_empty());
    }
    #[tokio::test]
    async fn astra_codex_verifies_account_and_model_before_sending_audio() {
        let input = stream(&[
            json!({"id":1,"result":{"account":{"type":"chatgpt","email":"new@example.org"}}}),
        ]);
        let mut rpc = Rpc::new(input.as_slice(), Vec::new());
        rpc.expected_login = Some("old@example.org".into());
        assert!(rpc.thread().await.is_err());
        assert_eq!(rpc.id, 1);
        for account in [Value::Null, json!({"type":"apiKey"})] {
            let input = stream(&[json!({"id":1,"result":{"account":account}})]);
            let mut rpc = Rpc::new(input.as_slice(), Vec::new());
            assert_eq!(rpc.thread().await.unwrap_err(), sign_in());
            assert_eq!(rpc.id, 1);
        }
        let input = stream(&[
            json!({"id":1,"result":{"account":{"type":"chatgpt"}}}),
            json!({"id":2,"result":{"thread":{"id":"a","ephemeral":true},"model":"other","modelProvider":"openai","isolatedDynamicTools":true,"sandbox":{"type":"readOnly","networkAccess":false}}}),
        ]);
        let mut rpc = Rpc::new(input.as_slice(), Vec::new());
        assert_eq!(rpc.thread().await.unwrap_err(), unavailable());
        assert_eq!(rpc.id, 2);
        let input = stream(&[
            json!({"id":1,"result":{"account":{"type":"chatgpt"}}}),
            json!({"id":2,"result":{"thread":{"id":"a","ephemeral":true},"model":MODEL,"modelProvider":"openai","sandbox":{"type":"readOnly","networkAccess":false}}}),
        ]);
        let mut rpc = Rpc::new(input.as_slice(), Vec::new());
        assert!(rpc.thread().await.is_err());
        assert_eq!(rpc.id, 2);
    }
    #[tokio::test]
    async fn astra_codex_uses_isolated_native_audio_and_final_answer_only() {
        let input = stream(&[
            json!({"id":1,"result":{}}),
            json!({"id":2,"result":{"account":{"type":"chatgpt"}}}),
            json!({"id":3,"result":{"thread":{"id":"a","ephemeral":true},"model":MODEL,"modelProvider":"openai","isolatedDynamicTools":true,"sandbox":{"type":"readOnly","networkAccess":false}}}),
            json!({"id":4,"result":{"turn":{"id":"t"}}}),
            json!({"method":"error","params":{"threadId":"a","turnId":"t","willRetry":true}}),
            json!({"method":"item/completed","params":{"threadId":"a","turnId":"t","item":{"type":"agentMessage","phase":"final_answer","text":"transcript"}}}),
            json!({"method":"item/completed","params":{"threadId":"a","turnId":"t","item":{"type":"agentMessage","phase":"commentary","text":"comment"}}}),
            json!({"method":"item/completed","params":{"threadId":"b","turnId":"t","item":{"type":"agentMessage","text":"other"}}}),
            json!({"method":"thread/tokenUsage/updated","params":{"threadId":"a","turnId":"t","tokenUsage":{"total":{"inputTokens":100,"cachedInputTokens":30,"outputTokens":20,"reasoningOutputTokens":5}}}}),
            json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"t","status":"completed"}}}),
        ]);
        let mut rpc = Rpc::new(input.as_slice(), Vec::new());
        rpc.initialize().await.unwrap();
        let thread = rpc.thread().await.unwrap();
        let mut bills = vec![];
        let (prompt, schema) = super::super::astra_api::instructions(&[[1, 0, 500]], &[], &[], &[]);
        let answer = rpc
            .turn(thread, b"RIFF".to_vec(), prompt, schema.clone(), &mut |c| {
                bills.push(c);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(answer, "transcript");
        assert_eq!(bills.len(), 1);
        let c = &bills[0];
        assert_eq!((c.input, c.cached, c.output, c.reasoning), (100, 30, 20, 5));
        assert!(c.usd.is_some());
        let messages: Vec<Value> = serde_json::Deserializer::from_slice(&rpc.writer)
            .into_iter()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        assert_eq!(messages[3]["params"]["isolatedDynamicTools"], true);
        assert_eq!(messages[3]["params"]["ephemeral"], true);
        assert_eq!(messages[3]["params"]["sandbox"], "read-only");
        assert_eq!(messages[4]["params"]["outputSchema"], schema);
        assert_eq!(messages.len(), 5);
        assert_eq!(
            messages[4]["params"]["input"][1],
            json!({"type":"audio","url":"data:audio/wav;base64,UklGRg=="})
        );
    }

    #[tokio::test]
    async fn astra_codex_preserves_only_latest_usage_on_failure_or_timeout() {
        for fail in [false, true] {
            let (mut input, reader) = tokio::io::duplex(2048);
            input.write_all(&stream(&[
                json!({"id":1,"result":{"turn":{"id":"t"}}}),
                json!({"method":"thread/tokenUsage/updated","params":{"threadId":"a","turnId":"t","tokenUsage":{"total":{"inputTokens":30,"outputTokens":0}}}}),
                json!({"method":"thread/tokenUsage/updated","params":{"threadId":"a","turnId":"t","tokenUsage":{"total":{"inputTokens":100,"outputTokens":7}}}})
            ])).await.unwrap();
            if fail {
                input.write_all(&stream(&[json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"t","status":"failed"}}})])).await.unwrap();
            }
            let mut bills = vec![];
            let mut rpc = Rpc::new(reader, Vec::new());
            let r = rpc
                .run("a", json!({}), Duration::from_millis(100), &mut |c| {
                    bills.push(c);
                    Ok(())
                })
                .await;
            assert_eq!(
                r.unwrap_err(),
                if fail { unavailable() } else { deadline() }
            );
            assert_eq!(bills.len(), 1);
            assert_eq!((bills[0].input, bills[0].output), (100, 7));
            input.write_all(&stream(&[
                json!({"id":2,"result":{"turn":{"id":"next"}}}),
                json!({"method":"thread/tokenUsage/updated","params":{"threadId":"a","turnId":"next","tokenUsage":{"total":{"inputTokens":145,"outputTokens":16}}}}),
                json!({"method":"item/completed","params":{"threadId":"a","turnId":"next","item":{"type":"agentMessage","text":"ok"}}}),
                json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"next","status":"completed"}}})
            ])).await.unwrap();
            rpc.run("a", json!({}), Duration::from_secs(2), &mut |c| {
                bills.push(c);
                Ok(())
            })
            .await
            .unwrap();
            assert_eq!((bills[1].input, bills[1].output), (45, 9));
        }
    }

    #[tokio::test]
    async fn astra_codex_drops_interrupted_failed_or_malformed_runs() {
        for end in [
            "",
            "{bad JSON}\n",
            "{\"method\":\"error\",\"params\":{\"error\":{\"message\":\"private audio\"}}}\n",
            "{\"method\":\"turn/completed\",\"params\":{\"threadId\":\"a\",\"turn\":{\"id\":\"t\",\"status\":\"failed\"}}}\n",
        ] {
            let mut input = stream(&[
                json!({"id":1,"result":{"turn":{"id":"t"}}}),
                json!({"method":"item/completed","params":{"threadId":"a","turnId":"t","item":{"type":"agentMessage","text":"partial"}}}),
            ]);
            input.extend_from_slice(end.as_bytes());
            let mut rpc = Rpc::new(input.as_slice(), Vec::new());
            let result = rpc
                .turn("a".into(), vec![], String::new(), Value::Null, &mut |_| {
                    panic!("unexpected bill")
                })
                .await;
            assert_eq!(
                result.unwrap_err(),
                if end.is_empty() {
                    disconnected()
                } else {
                    unavailable()
                }
            );
        }
    }
}
