use super::*;
use std::sync::Arc;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, duplex, split},
    sync::Notify,
};

const WAIT: Duration = Duration::from_secs(3);

struct Peer(BufReader<DuplexStream>);

impl Peer {
    async fn receive(&mut self) -> Value {
        let mut line = String::new();
        timeout(WAIT, self.0.read_line(&mut line))
            .await
            .expect("RPC stalled")
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }

    async fn request(&mut self, method: &str) -> Value {
        let msg = self.receive().await;
        assert_eq!(msg["method"], method);
        assert!(msg["id"].is_u64());
        msg
    }

    async fn send(&mut self, message: Value) {
        timeout(
            WAIT,
            self.0
                .get_mut()
                .write_all(format!("{message}\n").as_bytes()),
        )
        .await
        .unwrap()
        .unwrap();
    }

    async fn respond(&mut self, method: &str, result: Value) -> Value {
        let mut request = self.request(method).await;
        self.send(json!({"id":request["id"],"result":result})).await;
        request["params"].take()
    }

    async fn config(&mut self, cwd: &Path) {
        let params = self.respond("config/read", json!({"config":{}})).await;
        assert_eq!(params, json!({"cwd":cwd,"excludeOrigins":true}));
    }

    async fn mcp(&mut self) {
        let params = self
            .respond("mcpServerStatus/list", json!({"data":[],"nextCursor":null}))
            .await;
        assert_eq!(params, json!({"threadId":"a","detail":"toolsAndAuthOnly"}));
    }

    async fn unsubscribe(&mut self) {
        let params = self
            .respond("thread/unsubscribe", json!({"status":"unsubscribed"}))
            .await;
        assert_eq!(params, json!({"threadId":"a"}));
    }
}

struct Handler(Arc<Notify>);

impl ToolHandler for Handler {
    async fn call(&self, call: ToolCall) -> std::result::Result<Vec<Content>, String> {
        match call.tool.as_str() {
            "fail" => Err("missing item".into()),
            "hang" => std::future::pending().await,
            "panic" => panic!("test handler"),
            _ => {
                self.0.notified().await;
                Ok(vec![Content::Text {
                    text: json!([
                        call.thread_id,
                        call.turn_id,
                        call.call_id,
                        call.namespace,
                        call.tool,
                        call.arguments,
                        call.supported_result_format
                    ])
                    .to_string(),
                }])
            }
        }
    }
}

fn connect(limit: Duration) -> (Rpc, Events, Peer, Arc<Notify>) {
    let (client, server) = duplex(4096);
    let (read, write) = split(client);
    let gate = Arc::new(Notify::new());
    let (rpc, events) = Rpc::connect(read, write, Handler(gate.clone()), limit);
    (rpc, events, Peer(BufReader::new(server)), gate)
}

fn options(cwd: &Path) -> ThreadOptions<'_> {
    ThreadOptions {
        model: "astra",
        cwd,
        runtime_workspace_roots: None,
        instructions: "Use the supplied context.",
        mode: ThreadMode::Agent {
            compact_at: None,
            kind: AgentKind::Persisted,
            allowed_mcp: &[],
            fast: false,
            web_search: WebSearch::Disabled,
        },
    }
}

fn started(cwd: &Path) -> Value {
    json!({
        "thread":{"id":"a","ephemeral":false},"model":"astra","modelProvider":"openai",
        "cwd":cwd,"sandbox":{"type":"readOnly","networkAccess":false},
        "approvalPolicy":"never","approvalsReviewer":"user","instructionSources":[cwd.join("AGENTS.md")]
    })
}

fn function() -> Function {
    Function {
        name: "lookup".into(),
        description: "Lookup".into(),
        input_schema: json!({"type":"object"}),
        defer_loading: None,
    }
}

#[tokio::test]
async fn initialize_and_start_persisted_thread_with_paginated_mcp_policy() {
    assert_eq!(
        LAUNCH,
        [
            "app-server",
            "--disable",
            "hooks",
            "--disable",
            "apps",
            "--disable",
            "plugins",
            "--stdio",
            "--forced-login-method",
            "chatgpt"
        ]
    );
    let (rpc, _, mut peer, _) = connect(WAIT);
    let cwd = std::env::current_dir().unwrap();
    let roots = [cwd.join("docs")];
    let mut options = options(&cwd);
    options.runtime_workspace_roots = Some(&roots);
    options.mode = ThreadMode::Agent {
        compact_at: None,
        kind: AgentKind::Persisted,
        allowed_mcp: &["allowed"],
        fast: false,
        web_search: WebSearch::Cached,
    };
    let tools = [
        ToolSpec::Function(function()),
        ToolSpec::Namespace {
            name: "notes".into(),
            description: "Notes".into(),
            tools: vec![NamespaceTool::Function(function())],
        },
    ];
    let client = async {
        rpc.initialize().await.unwrap();
        let thread = rpc.start_thread(&options, Some(&tools)).await.unwrap();
        assert_eq!(thread.id, "a");
        assert_eq!(thread.instruction_sources, [cwd.join("AGENTS.md")]);
    };
    let server = async {
        let init = peer.respond("initialize", json!({})).await;
        assert_eq!(
            init["capabilities"],
            json!({
                "experimentalApi":true,"requestAttestation":false,
                "optOutNotificationMethods":["item/reasoning/summaryTextDelta","item/reasoning/summaryPartAdded","item/reasoning/textDelta"]
            })
        );
        assert_eq!(
            peer.receive().await,
            json!({"method":"initialized","params":{}})
        );
        let p = peer
            .respond(
                "config/read",
                json!({"config":{"mcp_servers":{
                    "allowed":{},"global":{},"project":{},"dotted.name":{}
                }}}),
            )
            .await;
        assert_eq!(p, json!({"cwd":cwd,"excludeOrigins":true}));
        let p = peer.respond("thread/start", started(&cwd)).await;
        let f = json!({"type":"function","name":"lookup","description":"Lookup","inputSchema":{"type":"object"}});
        assert_eq!(
            p,
            json!({
                "model":"astra","modelProvider":"openai","allowProviderModelFallback":false,
                "ephemeral":false,"historyMode":"paginated","cwd":cwd,"runtimeWorkspaceRoots":roots,
                "sandbox":"read-only","approvalPolicy":"never","approvalsReviewer":"user","useSearchMcp":false,
                "serviceTier":null,"serviceName":"minuta_astra_agent","developerInstructions":"Use the supplied context.",
                "config":{"notify":[],"features.fast_mode":true,"web_search":"cached","mcp_servers":{
                    "global":{"enabled":false},"project":{"enabled":false},"dotted.name":{"enabled":false}
                }},
                "dynamicTools":[f,{"type":"namespace","name":"notes","description":"Notes","tools":[f]}]
            })
        );
        let mut names = HashSet::from(["global", "project", "dotted.name"]);
        for _ in 0..3 {
            let req = peer.request("mcpServerStatus/list").await;
            let name = req["params"]["serverName"].as_str().unwrap();
            assert!(names.remove(name));
            let mut params = json!({"threadId":"a","serverName":name,"detail":"toolsAndAuthOnly"});
            assert_eq!(req["params"], params);
            peer.send(json!({"id":req["id"],"result":{"data":[{"name":name,"runtimeStatus":null}],"nextCursor":"page2"}})).await;
            params["cursor"] = json!("page2");
            let p = peer
                .respond(
                    "mcpServerStatus/list",
                    json!({"data":[{"name":name,"runtimeStatus":"disabled"}],"nextCursor":null}),
                )
                .await;
            assert_eq!(p, params);
        }
    };
    tokio::join!(client, server);
}

#[tokio::test]
async fn rejects_mismatched_effective_settings_and_malformed_sources() {
    let (rpc, _, mut peer, _) = connect(WAIT);
    let cwd = std::env::current_dir().unwrap();
    let options = options(&cwd);
    for (field, bad) in [
        ("/thread/id", json!("")),
        ("/thread/ephemeral", json!(true)),
        ("/cwd", json!(cwd.join("other"))),
        ("/model", json!("other")),
        ("/modelProvider", json!("other")),
        ("/sandbox/type", json!("workspaceWrite")),
        ("/sandbox/networkAccess", json!(true)),
        ("/approvalPolicy", json!("on-request")),
        ("/approvalsReviewer", json!("guardian_subagent")),
        ("/instructionSources", Value::Null),
        ("/instructionSources", json!([{}])),
        ("/instructionSources", json!([""])),
    ] {
        let mut response = started(&cwd);
        *response.pointer_mut(field).unwrap() = bad;
        let (result, params) = tokio::join!(rpc.start_thread(&options, None), async {
            peer.config(&cwd).await;
            let p = peer.respond("thread/start", response).await;
            if field != "/thread/id" {
                peer.unsubscribe().await;
            }
            p
        });
        if field == "/thread/id" {
            assert_eq!(result, Err(Fault::Protocol("thread.id")));
        } else {
            assert!(
                matches!(result,Err(Fault::Verification{thread_id,..}) if thread_id=="a"),
                "{field}"
            );
        }
        assert!(params.get("dynamicTools").is_none());
        assert!(params.get("runtimeWorkspaceRoots").is_none());
        assert_eq!(
            params["config"],
            json!({"notify":[],"features.fast_mode":true,"web_search":"disabled"})
        );
    }
}

#[tokio::test]
async fn resume_rename_update_inject_and_delete() {
    let (rpc, _, mut peer, _) = connect(WAIT);
    let cwd = std::env::current_dir().unwrap();
    let mut options = options(&cwd);
    options.mode = ThreadMode::Agent {
        compact_at: None,
        kind: AgentKind::Persisted,
        allowed_mcp: &[],
        fast: true,
        web_search: WebSearch::Live,
    };
    let items = vec![
        json!({"type":"message","role":"user","content":[{"type":"input_text","text":"note"}]}),
    ];
    let client = async {
        assert_eq!(rpc.resume("a", &options).await.unwrap().id, "a");
        assert!(matches!(
            rpc.resume("b", &options).await,
            Err(Fault::Verification{thread_id,..}) if thread_id=="a"
        ));
        rpc.set_fast("a", false).await.unwrap();
        rpc.set_fast("a", true).await.unwrap();
        rpc.set_name("a", "Meeting").await.unwrap();
        rpc.update_settings("a", Approval::OnRequest).await.unwrap();
        rpc.inject_items("a", items.clone()).await.unwrap();
        assert_eq!(
            rpc.delete("a", Duration::ZERO).await,
            Err(Fault::ActiveWriter)
        );
        assert!(matches!(
            rpc.delete("a", DELETE_TIMEOUT).await,
            Err(Fault::Server(_))
        ));
        rpc.delete("a", Duration::from_secs(180)).await.unwrap();
    };
    let server = async {
        for id in ["a", "b"] {
            peer.config(&cwd).await;
            let p = peer.respond("thread/resume", started(&cwd)).await;
            if id == "a" {
                peer.mcp().await;
            }
            // The mismatched reply for b names the active owner a. Its next
            // request must be the settings update, never an unsubscribe.
            assert_eq!(
                p,
                json!({"threadId":id,"excludeTurns":true,"serviceTier":"fast","model":"astra","modelProvider":"openai",
                "cwd":cwd,"useSearchMcp":false,"approvalPolicy":"never","approvalsReviewer":"user","sandbox":"read-only",
                "config":{"notify":[],"features.fast_mode":true,"web_search":"live"},"developerInstructions":"Use the supplied context."})
            );
        }
        for (method, params) in [
            (
                "thread/settings/update",
                json!({"threadId":"a","serviceTier":null}),
            ),
            (
                "thread/settings/update",
                json!({"threadId":"a","serviceTier":"fast"}),
            ),
            ("thread/name/set", json!({"threadId":"a","name":"Meeting"})),
            (
                "thread/settings/update",
                json!({"threadId":"a","approvalPolicy":"on-request"}),
            ),
            ("thread/inject_items", json!({"threadId":"a","items":items})),
        ] {
            assert_eq!(peer.respond(method, json!({})).await, params);
        }
        for reason in ["Thread has an active writer", "invalid thread"] {
            let req = peer.request("thread/delete").await;
            assert_eq!(req["params"], json!({"threadId":"a"}));
            peer.send(json!({"id":req["id"],"error":{"code":-32600,"message":reason}}))
                .await;
        }
        assert_eq!(
            peer.respond("thread/delete", json!({})).await,
            json!({"threadId":"a"})
        );
    };
    tokio::join!(client, server);
}

async fn event(events: &mut Events, method: &str) -> Event {
    let next = timeout(WAIT, events.recv())
        .await
        .expect("event stalled")
        .unwrap();
    assert_eq!(next.method, method);
    next
}

fn tool(id: Value, name: &str) -> Value {
    json!({"method":"item/tool/call","id":id,"params":{"threadId":"a","turnId":"t","callId":"c",
        "namespace":"notes","tool":name,"arguments":{"key":5},"supportedResultFormat":"structuredContent"}})
}

#[tokio::test]
async fn blocked_tool_does_not_block_events_approvals_or_out_of_order_responses() {
    let (rpc, mut events, mut peer, gate) = connect(Duration::from_secs(10));
    let client = async {
        let (a, b) = tokio::join!(rpc.call("first", json!({})), rpc.call("second", json!({})));
        assert_eq!(a.unwrap(), 1);
        assert_eq!(b.unwrap(), 2);
        gate.notify_one();
    };
    let server = async {
        let a = peer.request("first").await;
        let b = peer.request("second").await;
        // The server's request id deliberately collides with a pending client id.
        peer.send(tool(a["id"].clone(), "lookup")).await;
        for method in [
            "turn/started",
            "item/started",
            "item/completed",
            "warning",
            "error",
        ] {
            peer.send(json!({"method":method,"params":{"threadId":"a"}}))
                .await;
            assert_eq!(event(&mut events, method).await.params["threadId"], "a");
        }
        peer.send(json!({"method":"item/fileChange/requestApproval","id":"deny","params":{}}))
            .await;
        assert_eq!(
            peer.receive().await,
            json!({"id":"deny","result":{"decision":"decline"}})
        );
        peer.send(json!({"id":b["id"],"result":2})).await;
        peer.send(json!({"id":a["id"],"result":1})).await;
        let text = json!(["a","t","c","notes","lookup",{"key":5},"structuredContent"]).to_string();
        assert_eq!(
            peer.receive().await,
            json!({"id":a["id"],"result":{"success":true,"contentItems":[{"type":"inputText","text":text}]}})
        );
    };
    tokio::join!(client, server);
    rpc.shutdown().await.unwrap();
    assert_eq!(peer.0.read_line(&mut String::new()).await.unwrap(), 0);
}

#[tokio::test]
async fn tool_failures_reply_once_and_leave_the_reader_live() {
    let (rpc, _, mut peer, _) = connect(Duration::from_millis(30));
    for (name, kind) in [
        ("fail", "handler"),
        ("hang", "timeout"),
        ("panic", "panic"),
        ("bad", "invalidParams"),
    ] {
        let mut request = tool(json!(name), name);
        request["params"]["namespace"] = Value::Null;
        request["params"]
            .as_object_mut()
            .unwrap()
            .remove("supportedResultFormat");
        if name == "bad" {
            request["params"].as_object_mut().unwrap().remove("callId");
        }
        peer.send(request).await;
        let response = peer.receive().await;
        assert_eq!(response["id"], name);
        assert_eq!(response["result"]["success"], false);
        let item = &response["result"]["contentItems"][0];
        assert_eq!(item["type"], "inputText");
        let body: Value = serde_json::from_str(item["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["error"]["kind"], kind);
        if name == "fail" {
            assert_eq!(body["error"]["message"], "missing item");
        }
    }
    let (result, _) = tokio::join!(
        rpc.set_name("a", "ok"),
        peer.respond("thread/name/set", json!({}))
    );
    result.unwrap();
}

#[tokio::test]
async fn declines_every_approval_and_replies_to_unknown_requests() {
    let (rpc, _, mut peer, _) = connect(WAIT);
    for (method, result) in [
        (
            "item/commandExecution/requestApproval",
            json!({"decision":"decline"}),
        ),
        (
            "item/fileChange/requestApproval",
            json!({"decision":"decline"}),
        ),
        (
            "item/permissions/requestApproval",
            json!({"permissions":{},"scope":"turn"}),
        ),
        (
            "mcpServer/elicitation/request",
            json!({"action":"decline","content":null,"_meta":null}),
        ),
        ("item/tool/requestUserInput", json!({"answers":{}})),
        (
            "applyPatchApproval",
            json!({"decision":{"denied":{"rejection":"Declined by Minuta"}}}),
        ),
        (
            "execCommandApproval",
            json!({"decision":{"denied":{"rejection":"Declined by Minuta"}}}),
        ),
    ] {
        peer.send(json!({"method":method,"params":{},"id":method}))
            .await;
        assert_eq!(peer.receive().await, json!({"id":method,"result":result}));
    }
    peer.send(json!({"id":0,"method":"future/request"})).await;
    let reply = peer.receive().await;
    assert_eq!(reply["id"], 0);
    assert_eq!(reply["error"]["code"], -32601);
    assert!(reply["error"]["message"].is_string());
    rpc.shutdown().await.unwrap();
    assert_eq!(peer.0.read_line(&mut String::new()).await.unwrap(), 0);
}

#[tokio::test]
async fn explicit_effort_context_steering_and_interruption() {
    let (rpc, mut events, mut peer, _) = connect(WAIT);
    let input = vec![json!({"type":"text","text":"update"})];
    let client = async {
        let turn = Turn {
            thread_id: "a".into(),
            input: input.clone(),
            effort: Effort::Low,
            additional_context: Some(BTreeMap::from([
                ("app".into(), Context::Application("metadata".into())),
                ("notes".into(), Context::Untrusted("excerpt".into())),
            ])),
            output_schema: None,
        };
        let id = rpc.start_turn(turn).await.unwrap();
        assert_eq!(id, "t");
        let context = BTreeMap::from([("app".into(), Context::Application("updated".into()))]);
        rpc.steer("a", &id, input.clone(), Some(&context))
            .await
            .unwrap();
        for error in [
            Fault::StaleTurn {
                expected: "old".into(),
                actual: "t".into(),
            },
            Fault::NoActiveTurn,
            Fault::NotSteerable,
        ] {
            assert_eq!(rpc.steer("a", "old", input.clone(), None).await, Err(error));
        }
        rpc.interrupt("a", &id).await.unwrap();
        let done = event(&mut events, "turn/completed").await;
        assert_eq!(
            done.params["turn"],
            json!({"id":"t","status":"interrupted"})
        );
        let turn = Turn {
            thread_id: "a".into(),
            input: input.clone(),
            effort: Effort::Medium,
            additional_context: None,
            output_schema: Some(json!({"type":"object"})),
        };
        assert_eq!(rpc.start_turn(turn).await.unwrap(), "next");
    };
    let server = async {
        let p = peer.respond("turn/start", json!({"turn":{"id":"t"}})).await;
        assert_eq!(
            p,
            json!({"threadId":"a","input":input,"effort":"low","additionalContext":{
                "app":{"kind":"application","value":"metadata"},"notes":{"kind":"untrusted","value":"excerpt"}
            }})
        );
        let p = peer.respond("turn/steer", json!({"turnId":"t"})).await;
        assert_eq!(
            p,
            json!({"threadId":"a","input":input,"expectedTurnId":"t","additionalContext":{"app":{"kind":"application","value":"updated"}}})
        );
        for error in [
            json!({"code":-32600,"message":"expected active turn id `old` but found `t`"}),
            json!({"code":-32600,"message":"no active turn to steer"}),
            json!({"code":-32600,"message":"no active turn to steer","data":{"codexErrorInfo":{"activeTurnNotSteerable":{"turnKind":"review"}}}}),
        ] {
            let req = peer.request("turn/steer").await;
            assert!(req["params"].get("additionalContext").is_none());
            assert_eq!(req["params"]["expectedTurnId"], "old");
            peer.send(json!({"id":req["id"],"error":error})).await;
        }
        let p = peer.respond("turn/interrupt", json!({})).await;
        assert_eq!(p, json!({"threadId":"a","turnId":"t"}));
        peer.send(json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"t","status":"interrupted"}}})).await;
        let p = peer
            .respond("turn/start", json!({"turn":{"id":"next"}}))
            .await;
        assert_eq!(
            p,
            json!({"threadId":"a","input":input,"effort":"medium","outputSchema":{"type":"object"}})
        );
    };
    tokio::join!(client, server);
}

#[tokio::test]
async fn reports_only_new_tokens_per_thread_across_updates_turns_and_resets() {
    let (_rpc, mut events, mut peer, _) = connect(WAIT);
    let counts = |n: u64| {
        json!({"inputTokens":n*10,"cachedInputTokens":n*4,"cacheWriteInputTokens":n,
        "outputTokens":n*5,"reasoningOutputTokens":n*2,"totalTokens":n*15})
    };
    for (thread, turn, total, expected) in [
        ("a", "first", 2, 2),
        ("a", "first", 4, 2),
        ("b", "other", 7, 7),
        ("a", "second", 9, 5),
        ("a", "second", 9, 0),
        ("a", "third", 1, 1),
    ] {
        peer.send(json!({"method":"thread/tokenUsage/updated","params":{
            "threadId":thread,"turnId":turn,"tokenUsage":{"total":counts(total)}
        }}))
        .await;
        let e = event(&mut events, "thread/tokenUsage/updated").await;
        assert_eq!(e.params["turnId"], turn);
        assert_eq!(e.params["tokenUsage"]["total"], counts(total));
        assert_eq!(e.usage_delta, Some(counts(expected)));
    }
}

#[tokio::test]
async fn timeout_late_reply_partial_frames_and_disconnect_are_isolated() {
    let (rpc, mut events, mut peer, _) = connect(WAIT);
    let (timed_out, old) = tokio::join!(
        rpc.call_with_timeout("slow", json!({}), Duration::from_millis(40)),
        peer.request("slow")
    );
    assert_eq!(timed_out, Err(Fault::Timeout));
    peer.0.get_mut().write_all(b"{\"method\":").await.unwrap();
    let (result, _) = tokio::join!(rpc.call("new", json!({})), async {
        let req = peer.request("new").await;
        peer.0
            .get_mut()
            .write_all(b"\"warning\",\"params\":{}}\n")
            .await
            .unwrap();
        peer.send(json!({"id":old["id"],"error":{"code":-32600}}))
            .await;
        peer.send(json!({"id":req["id"],"result":42})).await;
    });
    assert_eq!(result.unwrap(), 42);
    event(&mut events, "warning").await;
    let (a, b, _) = tokio::join!(
        rpc.call("a", json!({})),
        rpc.call("b", json!({})),
        async move {
            peer.request("a").await;
            peer.request("b").await;
            drop(peer);
        }
    );
    assert_eq!(a, Err(Fault::Disconnected));
    assert_eq!(b, Err(Fault::Disconnected));
    assert_eq!(rpc.call("after", json!({})).await, Err(Fault::Disconnected));
}

#[tokio::test]
async fn reads_notifications_while_stdin_is_backpressured() {
    let (rpc, mut events, mut peer, _) = connect(WAIT);
    let (result, _) = tokio::join!(rpc.call("large", json!("x".repeat(1024 * 64))), async {
        let mut prefix = [0; 1];
        use tokio::io::AsyncReadExt;
        peer.0.read_exact(&mut prefix).await.unwrap();
        peer.send(json!({"method":"warning","params":{}})).await;
        event(&mut events, "warning").await;
        let mut rest = String::from("{");
        peer.0.read_line(&mut rest).await.unwrap();
        let request: Value = serde_json::from_str(&rest).unwrap();
        peer.send(json!({"id":request["id"],"result":true})).await;
    });
    assert_eq!(result.unwrap(), true);
}

#[tokio::test]
async fn malformed_or_looping_mcp_pages_release_the_subscription() {
    let (rpc, _, mut peer, _) = connect(WAIT);
    let cwd = std::env::current_dir().unwrap();
    let options = options(&cwd);
    for (page, count, reason) in [
        (json!({"data":[{}]}), 1, "name"),
        (
            json!({"data":[],"nextCursor":"same"}),
            2,
            "repeated nextCursor",
        ),
    ] {
        let (result, _) = tokio::join!(rpc.start_thread(&options, None), async {
            peer.config(&cwd).await;
            peer.respond("thread/start", started(&cwd)).await;
            for _ in 0..count {
                peer.respond("mcpServerStatus/list", page.clone()).await;
            }
            peer.unsubscribe().await;
        });
        assert_eq!(
            result,
            Err(Fault::Verification {
                thread_id: "a".into(),
                cause: Box::new(Fault::Protocol(reason))
            })
        );
    }
}

#[tokio::test]
async fn unexpected_mcp_servers_are_rejected_after_start_and_resume() {
    let (rpc, _, mut peer, _) = connect(WAIT);
    let cwd = std::env::current_dir().unwrap();
    let options = options(&cwd);
    for (method, server) in [
        (
            "thread/start",
            json!({"name":"project","runtimeStatus":"connected"}),
        ),
        (
            "thread/resume",
            json!({"name":"project","runtimeStatus":"starting"}),
        ),
        (
            "thread/resume",
            json!({"name":"unknown","runtimeStatus":null}),
        ),
        (
            "thread/start",
            json!({"name":"project","runtimeStatus":null,"tools":{"exec":{}}}),
        ),
    ] {
        let client = async {
            if method == "thread/start" {
                rpc.start_thread(&options, None).await
            } else {
                rpc.resume("a", &options).await
            }
        };
        let (result, _) = tokio::join!(client, async {
            peer.respond(
                "config/read",
                json!({"config":{"mcp_servers":{"project":{}}}}),
            )
            .await;
            let p = peer.respond(method, started(&cwd)).await;
            assert_eq!(
                p["config"]["mcp_servers"],
                json!({"project":{"enabled":false}})
            );
            let p = peer
                .respond(
                    "mcpServerStatus/list",
                    json!({"data":[server],"nextCursor":null}),
                )
                .await;
            assert_eq!(p["threadId"], "a");
            assert_eq!(p["serverName"], "project");
            peer.unsubscribe().await;
        });
        assert_eq!(
            result,
            Err(Fault::Verification {
                thread_id: "a".into(),
                cause: Box::new(Fault::Protocol("unexpected enabled MCP server"))
            })
        );
    }
}

#[tokio::test]
async fn slow_allowed_server_does_not_delay_disabled_server_checks_on_start_or_resume() {
    let (rpc, _, mut peer, _) = connect(WAIT);
    let cwd = std::env::current_dir().unwrap();
    let mut options = options(&cwd);
    options.mode = ThreadMode::Agent {
        compact_at: None,
        kind: AgentKind::Persisted,
        allowed_mcp: &["slow"],
        fast: false,
        web_search: WebSearch::Disabled,
    };
    let client = async {
        assert_eq!(rpc.start_thread(&options, None).await.unwrap().id, "a");
        rpc.unsubscribe("a").await.unwrap();
        assert_eq!(rpc.resume("a", &options).await.unwrap().id, "a");
    };
    let server = async {
        for method in ["thread/start", "thread/resume"] {
            peer.respond(
                "config/read",
                json!({"config":{"mcp_servers":{"slow":{},"blocked":{}}}}),
            )
            .await;
            let p = peer.respond(method, started(&cwd)).await;
            assert_eq!(
                p["config"]["mcp_servers"],
                json!({"blocked":{"enabled":false}})
            );
            let req = peer.request("mcpServerStatus/list").await;
            // A full listing would wait for the slow server's cold start.
            if req["params"]["serverName"] != "blocked" {
                tokio::time::sleep(Duration::from_secs(8)).await;
            }
            assert_eq!(
                req["params"],
                json!({"threadId":"a","serverName":"blocked","detail":"toolsAndAuthOnly"})
            );
            peer.send(json!({"id":req["id"],"result":{"data":[{"name":"blocked","runtimeStatus":"disabled"}],"nextCursor":null}})).await;
            if method == "thread/start" {
                peer.unsubscribe().await;
            }
        }
    };
    timeout(MCP_TIMEOUT, async {
        tokio::join!(client, server);
    })
    .await
    .expect("waited for the allowed server");
}

#[tokio::test]
async fn slow_status_verification_times_out_and_unsubscribes() {
    let (rpc, _, mut peer, _) = connect(WAIT);
    let cwd = std::env::current_dir().unwrap();
    let options = options(&cwd);
    let (result, _) = tokio::join!(rpc.start_thread(&options, None), async {
        peer.config(&cwd).await;
        peer.respond("thread/start", started(&cwd)).await;
        peer.request("mcpServerStatus/list").await;
        tokio::time::sleep(MCP_TIMEOUT / 2).await;
        peer.unsubscribe().await;
    });
    assert_eq!(
        result,
        Err(Fault::Verification {
            thread_id: "a".into(),
            cause: Box::new(Fault::Timeout)
        })
    );
}

#[tokio::test]
async fn resume_rejects_active_writer_and_releases_unverified_threads() {
    let (rpc, _, mut peer, _) = connect(WAIT);
    let cwd = std::env::current_dir().unwrap();
    let options = options(&cwd);
    let client = async {
        assert_eq!(rpc.resume("a", &options).await, Err(Fault::ActiveWriter));
        assert_eq!(rpc.resume("a", &options).await, Err(Fault::Missing));
        assert_eq!(
            rpc.resume("a", &options).await,
            Err(Fault::Verification {
                thread_id: "a".into(),
                cause: Box::new(Fault::Protocol("effective thread settings"))
            })
        );
    };
    let server = async {
        peer.config(&cwd).await;
        let req = peer.request("thread/resume").await;
        peer.send(json!({"id":req["id"],"error":{"code":-32600,"message":"thread already has an active writer"}})).await;
        peer.config(&cwd).await;
        let req = peer.request("thread/resume").await;
        peer.send(json!({"id":req["id"],"error":{"code":-32600,"message":"no rollout found for thread id a"}})).await;
        peer.config(&cwd).await;
        let mut bad = started(&cwd);
        bad["sandbox"]["networkAccess"] = json!(true);
        peer.respond("thread/resume", bad).await;
        peer.unsubscribe().await;
    };
    tokio::join!(client, server);
}

#[cfg(windows)]
#[tokio::test]
async fn normalizes_verbatim_working_directory_for_config_and_thread() {
    let (rpc, _, mut peer, _) = connect(WAIT);
    let options = options(Path::new(r"\\?\C:\foo\sub\.."));
    let (result, _) = tokio::join!(rpc.start_thread(&options, None), async {
        peer.config(Path::new(r"C:\foo")).await;
        let p = peer
            .respond("thread/start", started(Path::new("c:/Foo")))
            .await;
        assert_eq!(p["cwd"], r"C:\foo");
        peer.mcp().await;
    });
    result.unwrap();
    assert_eq!(
        normalize_cwd(Path::new(r"\\?\UNC\host\share\dir")).unwrap(),
        Path::new(r"\\host\share\dir")
    );
}

#[tokio::test]
async fn account_requires_chatgpt_login() {
    let (rpc, _, mut peer, _) = connect(WAIT);
    for (account, expected) in [
        (json!({"type":"apiKey"}), Err(Fault::ChatGptRequired)),
        (Value::Null, Err(Fault::ChatGptRequired)),
        (
            json!({"type":"chatgpt","email":"a@example.org"}),
            Ok(Some("a@example.org".into())),
        ),
    ] {
        let (result, params) = tokio::join!(
            rpc.verify_chatgpt_account(),
            peer.respond("account/read", json!({"account":account}))
        );
        assert_eq!(params, json!({"refreshToken":false}));
        assert_eq!(result, expected);
    }
}

fn high_turn() -> Turn {
    Turn {
        thread_id: "a".into(),
        input: vec![json!({"type":"text","text":"update"})],
        effort: Effort::High,
        additional_context: None,
        output_schema: None,
    }
}

#[tokio::test]
async fn isolated_ephemeral_thread_executes_dynamic_tool_without_mcp_discovery() {
    assert_eq!(
        LaunchOptions::default().tool_timeout,
        Duration::from_secs(2)
    );
    let (rpc, _, mut peer, gate) = connect(LaunchOptions::default().tool_timeout);
    let cwd = std::env::current_dir().unwrap();
    let mut options = options(&cwd);
    options.mode = ThreadMode::IsolatedEphemeral {
        base_instructions: "Base".into(),
    };
    let client = async {
        let thread = rpc
            .start_thread(&options, Some(&[ToolSpec::Function(function())]))
            .await
            .unwrap();
        assert_eq!(rpc.start_turn(high_turn()).await.unwrap(), "t");
        gate.notify_one();
        thread
    };
    let server = async {
        let mut response = started(&cwd);
        response["thread"]["ephemeral"] = json!(true);
        response["isolatedDynamicTools"] = json!(true);
        let p = peer.respond("thread/start", response).await;
        assert_eq!(p["ephemeral"], true);
        assert_eq!(p["isolatedDynamicTools"], true);
        assert_eq!(p["environments"], json!([]));
        assert_eq!(p["selectedCapabilityRoots"], json!([]));
        assert_eq!(p["baseInstructions"], "Base");
        assert_eq!(p["developerInstructions"], options.instructions);
        assert_eq!(
            p["dynamicTools"],
            json!([{"type":"function","name":"lookup","description":"Lookup","inputSchema":{"type":"object"}}])
        );
        assert!(p["config"].get("mcp_servers").is_none());
        let p = peer.respond("turn/start", json!({"turn":{"id":"t"}})).await;
        assert_eq!(p["effort"], "high");
        let mut call = tool(json!("call"), "lookup");
        call["params"]["namespace"] = Value::Null;
        peer.send(call).await;
        let result = peer.receive().await;
        assert_eq!(result["id"], "call");
        assert_eq!(result["result"]["success"], true);
    };
    let (thread, _) = tokio::join!(client, server);
    let (result, _) = tokio::join!(rpc.unsubscribe(&thread.id), peer.unsubscribe());
    result.unwrap();
    for field in [
        "/thread/ephemeral",
        "/isolatedDynamicTools",
        "/sandbox/networkAccess",
    ] {
        let mut bad = started(&cwd);
        bad["thread"]["ephemeral"] = json!(true);
        bad["isolatedDynamicTools"] = json!(true);
        *bad.pointer_mut(field).unwrap() = json!(field == "/sandbox/networkAccess");
        let (result, _) = tokio::join!(rpc.start_thread(&options, None), async {
            peer.respond("thread/start", bad).await;
            peer.unsubscribe().await;
        });
        assert!(matches!(result, Err(Fault::Verification { .. })));
    }
}

fn usage_event(turn: &str, total: u64, last: u64) -> Value {
    json!({"method":"thread/tokenUsage/updated","params":{"threadId":"a","turnId":turn,
        "tokenUsage":{"total":{"totalTokens":total},"last":{"totalTokens":last}}}})
}

async fn check_resumed_usage(replay: bool) {
    let (rpc, mut events, mut peer, _) = connect(WAIT);
    let cwd = std::env::current_dir().unwrap();
    let options = options(&cwd);
    let client = async {
        rpc.resume("a", &options).await.unwrap();
        if replay {
            assert_eq!(
                event(&mut events, "thread/tokenUsage/updated")
                    .await
                    .usage_delta,
                None
            );
        }
        assert_eq!(rpc.start_turn(high_turn()).await.unwrap(), "new");
        for expected in [Some(120), None, Some(20)] {
            let e = event(&mut events, "thread/tokenUsage/updated").await;
            assert_eq!(e.usage_delta, expected.map(|n| json!({"totalTokens":n})));
        }
    };
    let server = async {
        peer.config(&cwd).await;
        let req = peer.request("thread/resume").await;
        if replay {
            peer.send(usage_event("old", 360, 70)).await;
        }
        peer.send(json!({"id":req["id"],"result":started(&cwd)}))
            .await;
        peer.mcp().await;
        peer.respond("turn/start", json!({"turn":{"id":"new"}}))
            .await;
        peer.send(usage_event("new", 480, 120)).await;
        peer.send(usage_event("old", 360, 70)).await;
        peer.send(usage_event("new", 500, 20)).await;
    };
    tokio::join!(client, server);
}

#[tokio::test]
async fn timed_out_resume_releases_its_known_subscription() {
    let (rpc, _, mut peer, _) = connect(WAIT);
    let cwd = std::env::current_dir().unwrap();
    let options = options(&cwd);
    let (result, request) = tokio::join!(
        rpc.open_thread(&options, None, Some("a"), Duration::from_millis(50)),
        async {
            peer.config(&cwd).await;
            let request = peer.request("thread/resume").await;
            assert_eq!(request["params"]["threadId"], "a");
            peer.unsubscribe().await;
            request
        }
    );
    assert_eq!(result, Err(Fault::Timeout));
    // The first unsubscribe could have reached the server before it resumed.
    peer.send(json!({"id":request["id"],"result":started(&cwd)}))
        .await;
    peer.unsubscribe().await;
}

async fn cancel_resume(rpc: &Rpc, peer: &mut Peer, cwd: &Path) -> Value {
    let options = options(cwd);
    tokio::select! {
        request = async {
            peer.config(cwd).await;
            peer.request("thread/resume").await
        } => request["id"].clone(),
        result = rpc.resume("a", &options) => panic!("unexpected early result {result:?}"),
    }
}

#[tokio::test]
async fn cancelled_resume_releases_only_a_late_success_after_pruning() {
    for success in [true, false] {
        let (rpc, mut events, mut peer, _) = connect(WAIT);
        let cwd = std::env::current_dir().unwrap();
        let id = cancel_resume(&rpc, &mut peer, &cwd).await;
        let (result, _) = tokio::join!(rpc.set_name("b", "Other"), async {
            let other = peer.request("thread/name/set").await;
            if success {
                peer.send(json!({"id":id,"result":started(&cwd)})).await;
                peer.unsubscribe().await;
            } else {
                peer.send(json!({"id":id,"error":{"code":-32600,"message":"active writer"}}))
                    .await;
            }
            peer.send(json!({"id":other["id"],"result":{}})).await;
        });
        result.unwrap();
        peer.send(json!({"method":"warning","params":{}})).await;
        event(&mut events, "warning").await;
        let (result, _) = tokio::join!(
            rpc.set_name("b", "Again"),
            peer.respond("thread/name/set", json!({}))
        );
        result.unwrap();
    }
}

#[tokio::test]
async fn cancelled_resume_defers_to_a_same_thread_retry() {
    for (old_first, retry_ok) in [(true, true), (false, true), (true, false), (false, false)] {
        let (rpc, mut events, mut peer, _) = connect(WAIT);
        let cwd = std::env::current_dir().unwrap();
        let options = options(&cwd);
        let old = cancel_resume(&rpc, &mut peer, &cwd).await;
        let late = json!({"id":old,"result":started(&cwd)});
        let (result, _) = tokio::join!(rpc.resume("a", &options), async {
            peer.config(&cwd).await;
            let retry = peer.request("thread/resume").await;
            if old_first {
                peer.send(late.clone()).await;
            }
            if retry_ok {
                peer.send(json!({"id":retry["id"],"result":started(&cwd)}))
                    .await;
                peer.mcp().await;
            } else {
                peer.send(
                    json!({"id":retry["id"],"error":{"code":-32600,"message":"active writer"}}),
                )
                .await;
            }
        });
        if !old_first {
            peer.send(late).await;
        }
        if retry_ok {
            assert_eq!(result.unwrap().id, "a");
            peer.send(json!({"method":"warning","params":{}})).await;
            event(&mut events, "warning").await;
            let (result, _) = tokio::join!(
                rpc.set_name("a", "Owned"),
                peer.respond("thread/name/set", json!({}))
            );
            result.unwrap();
        } else {
            assert_eq!(result, Err(Fault::ActiveWriter));
            peer.unsubscribe().await;
        }
    }
}

#[tokio::test]
async fn cancelled_resume_leaves_a_started_writer_and_its_usage_intact() {
    let (rpc, mut events, mut peer, _) = connect(WAIT);
    let cwd = std::env::current_dir().unwrap();
    let options = options(&cwd);
    let (thread, _) = tokio::join!(rpc.start_thread(&options, None), async {
        peer.config(&cwd).await;
        peer.respond("thread/start", started(&cwd)).await;
        peer.mcp().await;
    });
    assert_eq!(thread.unwrap().id, "a");
    let old = cancel_resume(&rpc, &mut peer, &cwd).await;
    peer.send(json!({"id":old,"result":started(&cwd)})).await;
    peer.send(usage_event("local", 480, 120)).await;
    let usage = event(&mut events, "thread/tokenUsage/updated").await;
    assert_eq!(usage.usage_delta.unwrap()["totalTokens"], 480);
    let (result, _) = tokio::join!(
        rpc.set_name("a", "Owned"),
        peer.respond("thread/name/set", json!({}))
    );
    result.unwrap();
    let (result, _) = tokio::join!(rpc.unsubscribe("a"), peer.unsubscribe());
    result.unwrap();
    let next = cancel_resume(&rpc, &mut peer, &cwd).await;
    peer.send(json!({"id":next,"result":started(&cwd)})).await;
    peer.unsubscribe().await;
}

#[tokio::test]
async fn cancelling_resume_during_verification_releases_the_writer() {
    let (rpc, _, mut peer, _) = connect(WAIT);
    let cwd = std::env::current_dir().unwrap();
    let options = options(&cwd);
    tokio::select! {
        _ = async {
            peer.config(&cwd).await;
            peer.respond("thread/resume", started(&cwd)).await;
            peer.request("mcpServerStatus/list").await;
        } => {},
        result = rpc.resume("a", &options) => panic!("unexpected early result {result:?}"),
    }
    peer.unsubscribe().await;
}

#[tokio::test]
async fn late_thread_start_releases_orphan_without_blocking_another_call() {
    let (rpc, _, mut peer, _) = connect(WAIT);
    let cwd = std::env::current_dir().unwrap();
    let options = options(&cwd);
    let (result, start) = tokio::join!(
        rpc.open_thread(&options, None, None, Duration::from_millis(50)),
        async {
            peer.config(&cwd).await;
            peer.request("thread/start").await
        }
    );
    assert_eq!(result, Err(Fault::Timeout));
    // Force pruning of abandoned waiters before the delayed response.
    let (result, _) = tokio::join!(rpc.call("other", json!({})), async {
        let other = peer.request("other").await;
        peer.send(json!({"id":start["id"],"result":started(&cwd)}))
            .await;
        let cleanup = peer.request("thread/unsubscribe").await;
        assert_eq!(cleanup["params"], json!({"threadId":"a"}));
        assert_ne!(cleanup["id"], start["id"]);
        assert_ne!(cleanup["id"], other["id"]);
        peer.send(json!({"id":other["id"],"result":42})).await;
        peer.send(json!({"id":cleanup["id"],"result":{"status":"unsubscribed"}}))
            .await;
    });
    assert_eq!(result.unwrap(), 42);
}

#[tokio::test]
async fn cancelled_turn_start_still_bills_late_usage_on_resumed_threads() {
    for notification_first in [false, true] {
        let (rpc, mut events, mut peer, _) = connect(WAIT);
        let cwd = std::env::current_dir().unwrap();
        let options = options(&cwd);
        let (result, _) = tokio::join!(rpc.resume("a", &options), async {
            peer.config(&cwd).await;
            peer.respond("thread/resume", started(&cwd)).await;
            peer.mcp().await;
        });
        result.unwrap();
        // Drop the caller once we know the server has received turn/start.
        let start = tokio::select! {
            req = peer.request("turn/start") => req,
            result = rpc.start_turn(high_turn()) => panic!("unexpected early result {result:?}"),
        };
        let (result, _) = tokio::join!(
            rpc.set_name("a", "New"),
            peer.respond("thread/name/set", json!({}))
        );
        result.unwrap();
        let reply = json!({"id":start["id"],"result":{"turn":{"id":"local"}}});
        if notification_first {
            peer.send(
                json!({"method":"turn/started","params":{"threadId":"a","turn":{"id":"local"}}}),
            )
            .await;
            event(&mut events, "turn/started").await;
        } else {
            peer.send(reply.clone()).await;
        }
        peer.send(usage_event("local", 480, 120)).await;
        let usage = event(&mut events, "thread/tokenUsage/updated").await;
        assert_eq!(usage.usage_delta, Some(json!({"totalTokens":120})));
        if notification_first {
            peer.send(reply).await;
        }
        peer.send(usage_event("old", 360, 70)).await;
        assert_eq!(
            event(&mut events, "thread/tokenUsage/updated")
                .await
                .usage_delta,
            None
        );
    }
}

#[tokio::test]
async fn resumed_history_seeds_usage_without_rebilling() {
    check_resumed_usage(true).await;
}

#[tokio::test]
async fn resumed_usage_without_replay_bills_last_and_ignores_late_history() {
    check_resumed_usage(false).await;
}

#[tokio::test]
async fn shutdown_drains_tool_replies_before_closing_stdin() {
    let (rpc, mut events, mut peer, gate) = connect(WAIT);
    peer.send(tool(json!("last"), "lookup")).await;
    peer.send(json!({"method":"item/started","params":{}}))
        .await;
    event(&mut events, "item/started").await;
    let (result, _) = tokio::join!(rpc.shutdown(), async {
        gate.notify_one();
        let reply = peer.receive().await;
        assert_eq!(reply["id"], "last");
        assert_eq!(reply["result"]["success"], true);
        assert_eq!(peer.0.read_line(&mut String::new()).await.unwrap(), 0);
    });
    result.unwrap();
}

#[tokio::test]
async fn shutdown_is_bounded_even_if_the_peer_stops_reading() {
    let (rpc, mut events, mut peer, _) = connect(WAIT);
    peer.send(json!({"method":"future/request","id":"x".repeat(8192)}))
        .await;
    peer.send(json!({"method":"warning","params":{}})).await;
    event(&mut events, "warning").await;
    assert_eq!(
        rpc.shutdown_with_timeout(Duration::from_millis(40)).await,
        Err(Fault::Timeout)
    );
}

#[tokio::test]
#[ignore = "installed Codex CLI and ChatGPT login, zero model turns"]
async fn ephemeral_agent_handshake() {
    let cwd = std::env::current_dir().unwrap();
    let (rpc, mut events) =
        Rpc::launch(&cwd, Handler(Default::default()), LaunchOptions::default())
            .await
            .unwrap();
    let thread = rpc
        .start_thread(
            &ThreadOptions {
                model: crate::quality::astra_api::MODEL,
                mode: ThreadMode::Agent {
                    compact_at: None,
                    kind: AgentKind::Ephemeral,
                    allowed_mcp: &[],
                    fast: true,
                    web_search: WebSearch::Cached,
                },
                ..options(&cwd)
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(thread.service_tier.as_deref(), Some("priority"));
    for (enable, expected) in [(false, "default"), (true, "priority")] {
        rpc.set_fast(&thread.id, enable).await.unwrap();
        let change = timeout(WAIT, async {
            loop {
                let event = events.recv().await.unwrap();
                if event.method == "thread/settings/updated"
                    && event.params["threadId"] == thread.id
                {
                    break event;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(change.params["threadId"], thread.id);
        assert_eq!(change.params["threadSettings"]["serviceTier"], expected);
    }
    rpc.unsubscribe(&thread.id).await.unwrap();
    rpc.shutdown().await.unwrap();
}
