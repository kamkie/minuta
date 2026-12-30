//! The delta session against a scripted App Server. No process, account or
//! network is involved.
// A glob import would bring in the GPUI test macro.
use crate::{
    desktop::{
        A, Backend, Mode, Preferences,
        agent_tools::{self, tests::Live},
        assistant, backend,
        tests::Fixture,
    },
    pricing::Charge,
    quality::Listener,
    store::{self, TranscriptTurn},
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, duplex, split},
    sync::mpsc::UnboundedReceiver,
    time::timeout,
};

const WAIT: Duration = Duration::from_secs(10);
const TALK: &str = "[00:01] Ada · We ordered 40 trays of salmn\n\
[00:05] Ben · Who brings the rice?\n\
[00:09] Ada · Ben brings the rice on Friday";
const NOTE: &str = "## TL;DR\n\nThe salmon is ordered.\n\n<!-- minuta:note -->\n\n## Order\n\n- 40 trays of salmon";

pub(super) struct Peer {
    stream: BufReader<DuplexStream>,
    calls: u64,
}

impl Peer {
    /// None once the client has closed its side.
    pub(super) async fn receive(&mut self) -> Option<Value> {
        let mut line = String::new();
        let n = timeout(WAIT, self.stream.read_line(&mut line))
            .await
            .expect("RPC stalled")
            .unwrap();
        (n > 0).then(|| serde_json::from_str(&line).unwrap())
    }

    pub(super) async fn send(&mut self, message: Value) {
        self.stream
            .get_mut()
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn respond(&mut self, method: &str, result: Value) -> Value {
        let mut request = self.receive().await.expect("client closed");
        assert_eq!(request["method"], method, "{request}");
        self.send(json!({"id":request["id"],"result":result})).await;
        request["params"].take()
    }

    /// Answer the account and isolated thread checks.
    pub(super) async fn open(&mut self) {
        self.respond(
            "account/read",
            json!({"account":{"type":"chatgpt","email":"a@example.com"}}),
        )
        .await;
        let mut request = self.receive().await.unwrap();
        assert_eq!(request["method"], "thread/start");
        let p = request["params"].take();
        assert_eq!(p["ephemeral"], true);
        assert_eq!(p["isolatedDynamicTools"], true);
        assert_eq!(p["model"], "gpt-6.3-astra");
        assert_eq!(p["dynamicTools"], json!(agent_tools::functions()));
        // The real server refuses namespaces in an isolated thread.
        for tool in p["dynamicTools"].as_array().unwrap() {
            assert_eq!(tool["type"], "function");
        }
        assert!(p["config"].get("mcp_servers").is_none());
        self.send(json!({"id":request["id"],"result":{
            "thread":{"id":"a","ephemeral":true},"isolatedDynamicTools":true,
            "model":"gpt-6.3-astra","modelProvider":"openai","cwd":p["cwd"],
            "sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"never",
            "approvalsReviewer":"user","instructionSources":[]
        }}))
        .await;
    }

    /// Accept a turn and return the batch it carries.
    async fn turn(&mut self, id: &str) -> Value {
        let p = self.respond("turn/start", json!({"turn":{"id":id}})).await;
        assert_eq!(p["threadId"], "a");
        assert_eq!(p["effort"], "low");
        self.send(json!({"method":"turn/started","params":{"threadId":"a","turn":{"id":id}}}))
            .await;
        p["input"][0]["text"].clone()
    }

    async fn request(&mut self, turn: &str, tool: &str, arguments: Value) -> String {
        self.calls += 1;
        let id = format!("call-{}", self.calls);
        self.send(json!({"method":"item/tool/call","id":id,"params":{
            "threadId":"a","turnId":turn,"callId":id,"namespace":null,"tool":tool,"arguments":arguments
        }}))
        .await;
        id
    }

    pub(super) async fn call(&mut self, turn: &str, tool: &str, arguments: Value) -> Value {
        let id = self.request(turn, tool, arguments).await;
        let reply = self.receive().await.unwrap();
        assert_eq!(reply["id"], id.as_str(), "{reply}");
        assert_eq!(reply["result"]["success"], true, "{reply}");
        serde_json::from_str(
            reply["result"]["contentItems"][0]["text"]
                .as_str()
                .unwrap_or_else(|| panic!("{reply}")),
        )
        .unwrap()
    }

    pub(super) async fn usage(&mut self, turn: &str, total: [u64; 3], last: [u64; 3]) {
        let count = |[input, cached, output]: [u64; 3]| {
            json!({"totalTokens":input + output,"inputTokens":input,
                "cachedInputTokens":cached,"outputTokens":output,"reasoningOutputTokens":0})
        };
        self.send(json!({"method":"thread/tokenUsage/updated","params":{
            "threadId":"a","turnId":turn,"tokenUsage":{"total":count(total),"last":count(last)}
        }}))
        .await;
    }

    pub(super) async fn finish(&mut self, turn: &str, status: &str) {
        self.send(json!({"method":"turn/completed","params":{
            "threadId":"a","turn":{"id":turn,"status":status,"error":null}
        }}))
        .await;
    }
}

pub(super) fn attach(listener: &Listener) -> (impl Future<Output = ()> + Send + use<>, Peer) {
    let (client, server) = duplex(1 << 20);
    let (reader, writer) = split(client);
    let listener = listener.clone();
    let peer = Peer {
        stream: BufReader::new(server),
        calls: 0,
    };
    let connect = async move {
        listener
            .attach(reader, writer)
            .await
            .unwrap_or_else(|e| panic!("{}", e.message()));
    };
    (connect, peer)
}

fn plan_task<'a>(costs: &'a Value, mode: &str) -> Option<&'a Value> {
    costs["tasks"]
        .as_array()?
        .iter()
        .find(|task| task["mode"] == mode)
}

#[gpui_kit::test]
fn delta_session_patches_the_meeting_and_stops_with_a_local_save(
    cx: &mut gpui_kit::TestAppContext,
) {
    let f = Fixture::new(cx, false);
    let mut dir = PathBuf::new();
    f.run(cx, |entity, _, cx| {
        let v = entity.read(cx);
        dir = store::folder(&v.backend.root, crate::desktop::tests::ID).unwrap();
    });
    store::recover_transcript(&dir, TALK).unwrap();
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.click(A::Open(crate::desktop::tests::ID.into()), w, cx)
        })
    });
    f.until(cx, |v| v.pending == 0);
    let mut listener = None;
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            assert_eq!(v.transcript, TALK);
            assert!(!v.prefs.astra_live_delta);
            v.prefs.account = "personal".into();
            v.prefs.analysis = true;
            v.prefs.final_notes = true;
            v.prefs.astra_live_delta = true;
            assert!(v.delta_live());
            v.session.mode = Some(Mode::Device);
            v.set("final_model", "gpt-6.3-astra", w, cx);
            v.click(A::AstraNotes("session".into()), w, cx);
            let rows = (*v.turns).clone();
            v.update_captions(String::new(), vec![], cx);
            v.recording = true;
            v.begin_session();
            v.start_delta(w, cx);
            v.meter["ms"] = json!(20_000);
            v.update_captions(TALK.into(), rows, cx);
            listener = v.session.drafts.listener.clone();
        })
    });
    let (connect, mut peer) = attach(&listener.take().unwrap());
    f.rt.spawn(connect);
    let server = f.rt.spawn(async move {
        peer.open().await;
        let text = peer.turn("t1").await;
        let batch: Value = serde_json::from_str(text.as_str().unwrap()).unwrap();
        // The batch carries captions, revisions and settings, never the board.
        assert_eq!(batch["turns"].as_array().unwrap().len(), 3);
        assert_eq!(batch["state"]["topics"], json!([]));
        for absent in [&batch["topics"], &batch["note"], &batch["recovered_transcript"]] {
            assert!(absent.is_null(), "{batch}");
        }
        let revs = &batch["state"];
        let fixed = peer
            .call("t1", "transcript_patch", json!({"base_rev":revs["transcript_rev"],"ops":[
                {"op":"correct","turn_id":1,"heard":"salmn","likely":"salmon","reason":"clip","confidence":0.99}
            ]}))
            .await;
        assert_eq!(fixed["status"], "ok", "{fixed}");
        let topic = peer
            .call("t1", "board_apply", json!({"base_rev":revs["board_rev"],"ops":[
                {"op":"create_topic","title":"Party food"}
            ]}))
            .await;
        let id = &topic["results"][0]["topic_id"];
        let board = peer
            .call("t1", "board_apply", json!({"base_rev":topic["new_rev"],"ops":[
                {"op":"add_fact","topic_id":id,"kind":"decision","text":"40 trays of salmon ordered","turn_id":1,"quote":"40 trays of salmn"},
                {"op":"open_question","topic_id":id,"text":"Who brings the rice?","intent":"rice-owner","turn_ids":[2]}
            ]}))
            .await;
        assert_eq!(board["status"], "ok", "{board}");
        let answered = peer
            .call("t1", "board_apply", json!({"base_rev":board["new_rev"],"ops":[
                {"op":"update_question","question_id":board["results"][1]["question_id"],"state":"answered",
                    "answer":"Ben, on Friday","answer_turn_id":3,"answer_quote":"Ben brings the rice"}
            ]}))
            .await;
        assert_eq!(answered["status"], "ok", "{answered}");
        let hint = peer
            .call("t1", "hint", json!({"base_rev":revs["hint_rev"],"ops":[
                {"op":"show","kind":"suggest","text":"Confirm the delivery time","why":"It is open","topic_id":id,"intent":"delivery"}
            ]}))
            .await;
        let note = peer
            .call("t1", "note_patch", json!({"base_rev":revs["note_rev"],"ops":[
                {"op":"set_title","title":"Party plan"},
                {"op":"set_tldr","markdown":"The salmon is ordered."},
                {"op":"upsert_section","section_id":"order","heading":"Order","markdown":"- 40 trays of salmon"}
            ]}))
            .await;
        assert_eq!(note["status"], "ok", "{note}");
        // Two model responses in one turn. Each is billed once.
        peer.usage("t1", [5_000, 2_000, 300], [5_000, 2_000, 300]).await;
        peer.usage("t1", [11_000, 7_000, 500], [6_000, 5_000, 200]).await;
        peer.finish("t1", "completed").await;
        // Stop has nothing new to send. The connection just closes.
        let end = peer.receive().await;
        assert!(end.is_none(), "unexpected request after Stop: {end:?}");
        hint
    });
    // Let the scripted connection open before the first batch.
    for _ in 0..50 {
        f.rt.block_on(tokio::task::yield_now());
    }
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.session.hint_requested = true;
            v.request("memory", w, cx).unwrap()
        })
    });
    f.until(cx, |v| v.pending == 0 && v.streams.is_empty());
    f.run(cx, |entity, _, cx| {
        let v = entity.read(cx);
        assert!(v.message.is_empty(), "{}", v.message);
        assert_eq!(v.topics.topics.len(), 1);
        let topic = &v.topics.topics[0];
        let facts = topic
            .related
            .iter()
            .filter(|h| h.kind != store::Kind::Question)
            .map(|h| &*h.text)
            .collect::<Vec<_>>();
        assert_eq!(facts, ["40 trays of salmon ordered"]);
        let shown = v.hints.iter().filter(|h| !h.hidden).collect::<Vec<_>>();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].text, "Confirm the delivery time");
        assert_eq!(topic.questions[0].question_id, "q-1");
        assert_eq!(topic.questions[0].state, store::AnswerState::Answered);
        assert!(v.transcript.contains("40 trays of salmon\n"));
        assert_eq!(v.turns[0].raw_text, "We ordered 40 trays of salmn");
        // The agent's own correction leaves the note and cursor current.
        assert_eq!(v.last_analysis, v.transcript);
        assert_eq!(v.session.drafts.ready.as_ref().unwrap().text, NOTE);
        assert_eq!(
            v.session.drafts.working().unwrap(),
            format!("# Party plan\n\n{NOTE}")
        );
        let engine = &v.session.drafts.delta.as_ref().unwrap().engine;
        assert_eq!(engine.calls.values().sum::<usize>(), 6);
        // Every accepted patch is already on disk.
        let saved = store::topics(&dir).unwrap();
        assert_eq!(saved.topics[0].questions[0].question_id, "q-1");
        let doc = store::document(&dir).unwrap();
        assert!(doc.transcript.contains("40 trays of salmon\n"));
        assert!(doc.summary.is_empty());
    });

    let stop = Instant::now();
    f.run(cx, |entity, _, cx| {
        entity.update(cx, |v, _| {
            v.recording = false;
            v.end_after = true;
            v.session.finishing = true;
        })
    });
    f.finish(cx);
    println!(
        "caught-up Stop {:.1} ms",
        stop.elapsed().as_secs_f64() * 1e3
    );
    let hint = f.rt.block_on(server).unwrap();
    assert_eq!(hint["results"][0]["hint_id"], "h-1", "{hint}");
    f.run(cx, |entity, _, cx| {
        let v = entity.read(cx);
        assert!(v.message.is_empty(), "{}", v.message);
        assert!(v.session.drafts.listener.is_none());
        assert!(v.session.drafts.delta.is_none());
        assert_eq!(
            std::fs::read_to_string(dir.join("summary.md")).unwrap(),
            NOTE
        );
        let costs = json!(crate::costs::Report::load(&dir).unwrap());
        let task = plan_task(&costs, "memory").unwrap();
        assert_eq!(task["plan_calls"], 1);
        assert_eq!(task["input"], 11_000);
        assert_eq!(task["cached"], 7_000);
        assert_eq!(task["output"], 500);
        let usd = (4_000. * 8. + 7_000. * 0.4 + 500. * 40.) / 1e6;
        assert!((task["plan_equivalent"]["usd"].as_f64().unwrap() - usd).abs() < 1e-9);
        assert_eq!(task["usd"], 0.);
        // Saving the finished note is local.
        assert!(plan_task(&costs, "final").is_none());
    });
}

type Bills = Arc<Mutex<Vec<(&'static str, Charge)>>>;

struct Session {
    _temp: tempfile::TempDir,
    app: Arc<Backend>,
    dir: PathBuf,
    listener: Listener,
    calls: UnboundedReceiver<crate::quality::ToolRequest>,
    bills: Bills,
}

impl Session {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let app = backend(temp.path().join("Spotkania")).unwrap();
        let dir = store::folder(&app.root, crate::desktop::tests::ID).unwrap();
        std::fs::create_dir(&dir).unwrap();
        store::save(
            &dir,
            &store::Meeting {
                private_meeting: false,
                id: crate::desktop::tests::ID.into(),
                title: String::new(),
                language: "en".into(),
                duration: 12_000,
                context: String::new(),
                manual: String::new(),
            },
        )
        .unwrap();
        store::recover_transcript(&dir, TALK).unwrap();
        let bills = Bills::default();
        let sink = bills.clone();
        let (listener, calls) = Listener::delta(
            agent_tools::functions(),
            Box::new(move |mode, charge| {
                sink.lock().unwrap().push((mode, charge));
                Ok(())
            }),
        );
        Self {
            _temp: temp,
            app,
            dir,
            listener,
            calls,
            bills,
        }
    }

    fn request(listener: &Listener) -> crate::Request {
        let rows = TranscriptTurn::legacy(TALK);
        crate::Request {
            snapshot: TALK.into(),
            request_id: None,
            glossary: vec![],
            account: String::new(),
            model: "gpt-6.3-astra".into(),
            mode: "memory".into(),
            prompt: String::new(),
            previous: String::new(),
            question: String::new(),
            extra: crate::notes::Extra {
                turns: assistant::turns(TALK, &rows, 0),
                delta: Some(json!({"state":{},"edited_turns":[]})),
                listener: Some(listener.clone()),
                ..Default::default()
            },
            reply_to: None,
            topic_id: None,
            after: false,
        }
    }

    async fn update(&self) -> std::result::Result<crate::notes::Reply, crate::notes::Failure> {
        self.listener
            .update(
                &self.app,
                &self.dir,
                crate::desktop::tests::ID,
                &Self::request(&self.listener),
            )
            .await
    }

    async fn billed(&self) -> (&'static str, u64, u64, u64) {
        timeout(WAIT, async {
            loop {
                if let Some((mode, charge)) = self.bills.lock().unwrap().first() {
                    return (*mode, charge.input, charge.cached, charge.output);
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("usage was not billed")
    }
}

/// A rejected or cancelled turn is interrupted, billed and closed.
async fn settle(peer: &mut Peer) {
    let p = peer.respond("turn/interrupt", json!({})).await;
    assert_eq!(p, json!({"threadId":"a","turnId":"t1"}));
    peer.usage("t1", [900, 400, 30], [900, 400, 30]).await;
    peer.finish("t1", "interrupted").await;
    let end = peer.receive().await;
    assert!(end.is_none(), "connection stayed open: {end:?}");
}

#[tokio::test]
async fn delta_rerouted_model_is_rejected_and_its_usage_billed() {
    let mut s = Session::new();
    let (connect, mut peer) = attach(&s.listener);
    tokio::join!(connect, peer.open());
    let server = async {
        peer.turn("t1").await;
        peer.send(json!({"method":"model/rerouted","params":{
            "threadId":"a","turnId":"t1","fromModel":"gpt-6.3-astra","toModel":"other"
        }}))
        .await;
        settle(&mut peer).await;
    };
    let (result, ()) = tokio::join!(s.update(), server);
    assert!(result.is_err());
    assert_eq!(s.billed().await, ("memory", 900, 400, 30));
    assert_eq!(s.bills.lock().unwrap().len(), 1);
    // Nothing the other model produced can reach the meeting.
    assert!(s.calls.try_recv().is_err());
}

#[tokio::test]
async fn delta_cancelled_update_is_interrupted_and_billed_once() {
    let mut s = Session::new();
    let (connect, mut peer) = attach(&s.listener);
    tokio::join!(connect, peer.open());
    let started = Arc::new(tokio::sync::Notify::new());
    let ready = started.clone();
    let server = tokio::spawn(async move {
        peer.turn("t1").await;
        // The meeting never answers this call. It is still queued at cancel.
        peer.request("t1", "note_patch", json!({"base_rev":0,"ops":[]}))
            .await;
        ready.notify_one();
        loop {
            let message = peer.receive().await.unwrap();
            if message["method"] == "turn/interrupt" {
                peer.send(json!({"id":message["id"],"result":{}})).await;
                break;
            }
        }
        peer.usage("t1", [900, 400, 30], [900, 400, 30]).await;
        peer.finish("t1", "interrupted").await;
        while peer.receive().await.is_some() {}
    });
    tokio::select! {
        _ = s.update() => panic!("the turn has not finished"),
        _ = started.notified() => {}
    }
    let request = timeout(WAIT, s.calls.recv()).await.unwrap().unwrap();
    assert_eq!(request.call.tool, "note_patch");
    drop(request);
    s.listener = Default::default();
    assert_eq!(s.billed().await, ("memory", 900, 400, 30));
    timeout(WAIT, server).await.unwrap().unwrap();
    assert_eq!(s.bills.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn delta_stop_reconciles_the_unseen_tail_through_the_note_tool() {
    let Session {
        _temp,
        app,
        dir,
        listener,
        mut calls,
        bills,
    } = Session::new();
    let (connect, mut peer) = attach(&listener);
    tokio::join!(connect, peer.open());
    let publisher = listener.clone();
    let meeting = tokio::spawn(async move {
        let mut live = Live::new(TALK);
        while let Some(request) = calls.recv().await {
            let reply = live.serve(&request.call);
            publisher.publish_note(live.engine.note.title(), live.engine.note.summary());
            request.respond(reply);
        }
    });
    let server = async {
        let text = peer.turn("t1").await;
        let text = text.as_str().unwrap();
        // A connected thread receives the tail, not the whole transcript again.
        assert!(text.contains("Ben brings the rice"));
        assert!(!text.contains("Who brings the rice?"));
        let reply = peer
            .call("t1", "note_patch", json!({"base_rev":0,"ops":[
                {"op":"set_title","title":"Party plan"},
                {"op":"set_tldr","markdown":"The salmon is ordered."},
                {"op":"upsert_section","section_id":"order","heading":"Order","markdown":"- 40 trays of salmon"}
            ]}))
            .await;
        assert_eq!(reply["status"], "ok", "{reply}");
        peer.usage("t1", [700, 0, 20], [700, 0, 20]).await;
        peer.finish("t1", "completed").await;
    };
    let speech = crate::notes::speech(TALK, &TranscriptTurn::legacy(TALK));
    let seen = speech[..speech.find("\n[00:09]").unwrap()].to_owned();
    let mut request = Session::request(&listener);
    request.mode = "final".into();
    request.extra.draft = Some(crate::notes::Draft {
        speech: seen,
        text: "Earlier".into(),
    });
    let stream = crate::ReplyStream::new(std::sync::mpsc::channel().0);
    let (reply, ()) = tokio::join!(
        crate::assist(&app, crate::desktop::tests::ID.into(), request, stream),
        server
    );
    let reply = reply.unwrap_or_else(|e| panic!("{}", e.message()));
    assert_eq!(reply.text, NOTE);
    assert_eq!(reply.suggested_title.as_deref(), Some("Party plan"));
    assert_eq!(
        std::fs::read_to_string(dir.join("summary.md")).unwrap(),
        NOTE
    );
    let billed = bills.lock().unwrap();
    assert_eq!(billed.len(), 1);
    assert_eq!((billed[0].0, billed[0].1.input), ("final", 700));
    drop(billed);
    drop(listener);
    meeting.abort();
}

/// Needs the Codex ChatGPT login. No turn starts, so no quota is used.
#[tokio::test]
#[ignore]
async fn delta_tools_are_accepted_by_the_installed_codex() {
    let s = Session::new();
    s.listener
        .open()
        .await
        .unwrap_or_else(|e| panic!("{}", e.message()));
    assert!(s.bills.lock().unwrap().is_empty());
}

#[test]
fn delta_mode_is_opt_in_and_older_preferences_still_load() {
    assert!(!Preferences::default().astra_live_delta);
    let old: Preferences = serde_json::from_value(json!({"account":"personal"})).unwrap();
    assert!(!old.astra_live_delta);
    let mut saved = json!(old);
    saved["astra_live_delta"] = json!(true);
    let new: Preferences = serde_json::from_value(saved).unwrap();
    assert!(new.astra_live_delta);
    assert!(!Listener::default().is_delta());
}
