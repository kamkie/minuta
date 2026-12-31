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
const NOTE: &str = "## TL;DR\n\nThe salmon is ordered.\n\n<!-- minuta:note -->\n\n### Order\n\n- 40 trays of salmon";

pub(in crate::desktop) struct Peer {
    pub(in crate::desktop) stream: BufReader<DuplexStream>,
    pub(in crate::desktop) calls: u64,
}

impl Peer {
    /// None once the client has closed its side.
    pub(in crate::desktop) async fn receive(&mut self) -> Option<Value> {
        let mut line = String::new();
        let n = timeout(WAIT, self.stream.read_line(&mut line))
            .await
            .expect("RPC stalled")
            .unwrap();
        (n > 0).then(|| serde_json::from_str(&line).unwrap())
    }

    pub(in crate::desktop) async fn send(&mut self, message: Value) {
        self.stream
            .get_mut()
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }

    pub(in crate::desktop) async fn respond(&mut self, method: &str, result: Value) -> Value {
        let mut request = self.receive().await.expect("client closed");
        assert_eq!(request["method"], method, "{request}");
        self.send(json!({"id":request["id"],"result":result})).await;
        request["params"].take()
    }

    /// Answer the account and isolated thread checks.
    pub(in crate::desktop) async fn open(&mut self) {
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
    pub(in crate::desktop) async fn turn(&mut self, id: &str) -> Value {
        let p = self.respond("turn/start", json!({"turn":{"id":id}})).await;
        assert_eq!(p["threadId"], "a");
        assert_eq!(p["effort"], "low");
        self.send(json!({"method":"turn/started","params":{"threadId":"a","turn":{"id":id}}}))
            .await;
        p["input"][0]["text"].clone()
    }

    pub(in crate::desktop) async fn request(
        &mut self,
        turn: &str,
        tool: &str,
        arguments: Value,
    ) -> String {
        self.calls += 1;
        let id = format!("call-{}", self.calls);
        self.send(json!({"method":"item/tool/call","id":id,"params":{
            "threadId":"a","turnId":turn,"callId":id,"namespace":null,"tool":tool,"arguments":arguments
        }}))
        .await;
        id
    }

    pub(in crate::desktop) async fn call(
        &mut self,
        turn: &str,
        tool: &str,
        arguments: Value,
    ) -> Value {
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

    pub(in crate::desktop) async fn usage(&mut self, turn: &str, total: [u64; 3], last: [u64; 3]) {
        let count = |[input, cached, output]: [u64; 3]| {
            json!({"totalTokens":input + output,"inputTokens":input,
                "cachedInputTokens":cached,"outputTokens":output,"reasoningOutputTokens":0})
        };
        self.send(json!({"method":"thread/tokenUsage/updated","params":{
            "threadId":"a","turnId":turn,"tokenUsage":{"total":count(total),"last":count(last)}
        }}))
        .await;
    }

    pub(in crate::desktop) async fn finish(&mut self, turn: &str, status: &str) {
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
    let expected = format!(
        "{NOTE}\n\n<!-- minuta:details -->\n\n### Delivery\n\n00:09–00:13 · on Friday · Ada confirmed Friday."
    );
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
            let mut rows = (*v.turns).clone();
            rows[2].span = Some(store::TurnSpan {
                start: 9000,
                end: 12100,
                source: 1,
            });
            store::save_turns(&dir, &rows).unwrap();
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
        assert_eq!(batch["turns"][2]["meeting_spans"], json!([[3,9000,12100]]));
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
                {"op":"upsert_section","section_id":"order","heading":"Order","markdown":"- 40 trays of salmon"},
                {"op":"upsert_section","layer":"details","section_id":"day","heading":"Delivery","markdown":"[[t3:on Friday]] · Ada confirmed Friday."}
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
        assert_eq!(v.session.drafts.ready.as_ref().unwrap().text, expected);
        assert_eq!(
            v.session.drafts.working().unwrap(),
            format!("# Party plan\n\n{expected}")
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
        let saved = store::document(&dir).unwrap();
        assert_eq!(saved.summary, expected);
        let (overview, details) = store::note_parts(&saved.summary);
        assert_eq!(
            store::note_layers(overview),
            (
                "## TL;DR\n\nThe salmon is ordered.",
                "### Order\n\n- 40 trays of salmon"
            )
        );
        assert_eq!(
            details,
            "### Delivery\n\n00:09–00:13 · on Friday · Ada confirmed Friday."
        );
        assert!(
            std::fs::read_to_string(dir.join("Minuta.md"))
                .unwrap()
                .contains(details)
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

#[derive(Default)]
struct Ledger {
    bills: Mutex<Vec<(&'static str, Charge)>>,
    // Attempts to refuse before saving works again.
    failures: Mutex<usize>,
}

struct Session {
    _temp: tempfile::TempDir,
    app: Arc<Backend>,
    dir: PathBuf,
    listener: Listener,
    calls: UnboundedReceiver<crate::quality::ToolRequest>,
    bills: Arc<Ledger>,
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
                ..Default::default()
            },
        )
        .unwrap();
        store::recover_transcript(&dir, TALK).unwrap();
        let bills = Arc::new(Ledger::default());
        let sink = bills.clone();
        let (listener, calls) = Listener::delta(
            agent_tools::functions(),
            Vec::new(),
            Box::new(move |mode, charge| {
                let mut failures = sink.failures.lock().unwrap();
                if *failures > 0 {
                    *failures -= 1;
                    return Err("disk full".into());
                }
                sink.bills.lock().unwrap().push((mode, charge));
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
                if let Some((mode, charge)) = self.bills.bills.lock().unwrap().first() {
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
    assert_eq!(s.bills.bills.lock().unwrap().len(), 1);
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
    // The cancelled turn left a write in the queue. It must not run now.
    let request = timeout(WAIT, s.calls.recv()).await.unwrap().unwrap();
    assert!(request.abandoned());
    request.apply(|call| panic!("late {} changed the meeting", call.tool));
    s.listener = Default::default();
    assert_eq!(s.billed().await, ("memory", 900, 400, 30));
    timeout(WAIT, server).await.unwrap().unwrap();
    assert_eq!(s.bills.bills.lock().unwrap().len(), 1);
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
            request.apply(|call| {
                let reply = live.serve(call);
                publisher.publish_note(live.engine.note.title(), live.engine.note.summary());
                reply
            });
        }
    });
    let server = async {
        let text = peer.turn("t1").await;
        let text = text.as_str().unwrap();
        // A connected thread receives the tail, not the whole transcript again.
        assert!(text.contains("Ben brings the rice"));
        assert!(!text.contains("Who brings the rice?"));
        let material: Value = serde_json::from_str(text.split_once('\n').unwrap().1).unwrap();
        assert_eq!(
            material["speech_sources"],
            json!([{"turn_id":3,"meeting_spans":null}])
        );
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
        crate::assist(
            &app,
            crate::desktop::tests::ID.into(),
            &mut request,
            &stream
        ),
        server
    );
    let reply = reply.unwrap_or_else(|e| panic!("{}", e.message()));
    assert_eq!(reply.text, NOTE);
    assert_eq!(reply.suggested_title.as_deref(), Some("Party plan"));
    assert_eq!(
        std::fs::read_to_string(dir.join("summary.md")).unwrap(),
        NOTE
    );
    let billed = bills.bills.lock().unwrap();
    assert_eq!(billed.len(), 1);
    assert_eq!((billed[0].0, billed[0].1.input), ("final", 700));
    drop(billed);
    drop(listener);
    meeting.abort();
}

fn reroute() -> Value {
    json!({"method":"model/rerouted","params":{
        "threadId":"a","turnId":"t1","fromModel":"gpt-6.3-astra","toModel":"other"
    }})
}

const TITLE: &str = "set_title";

fn retitle() -> Value {
    json!({"base_rev":0,"ops":[{"op":TITLE,"title":"Late"}]})
}

#[tokio::test]
async fn delta_calls_are_bound_to_the_running_turn() {
    let mut s = Session::new();
    let (connect, mut peer) = attach(&s.listener);
    tokio::join!(connect, peer.open());
    let server = async {
        peer.turn("t1").await;
        // Another turn, then another thread.
        peer.request("t0", "note_patch", retitle()).await;
        refused(&peer.receive().await.unwrap());
        peer.send(json!({"method":"item/tool/call","id":"foreign","params":{
            "threadId":"b","turnId":"t1","callId":"foreign","namespace":null,
            "tool":"note_patch","arguments":retitle()}}))
            .await;
        refused(&peer.receive().await.unwrap());
        peer.usage("t1", [100, 0, 10], [100, 0, 10]).await;
        peer.finish("t1", "completed").await;
        // The same thread, after its turn has ended and during the next one.
        peer.request("t1", "note_patch", retitle()).await;
        refused(&peer.receive().await.unwrap());
        peer
    };
    let (result, mut peer) = tokio::join!(s.update(), server);
    assert!(result.is_ok());
    let server = async {
        peer.turn("t2").await;
        peer.request("t1", "note_patch", retitle()).await;
        refused(&peer.receive().await.unwrap());
        // A write sent behind the reroute notice is refused on arrival.
        let mut notice = reroute();
        notice["params"]["turnId"] = json!("t2");
        peer.send(notice).await;
        peer.request("t2", "note_patch", retitle()).await;
        loop {
            let message = peer.receive().await.unwrap();
            if message["id"].is_string() {
                refused(&message);
                break;
            }
            peer.send(json!({"id":message["id"],"result":{}})).await;
        }
        peer.usage("t2", [200, 0, 20], [100, 0, 10]).await;
        peer.finish("t2", "interrupted").await;
    };
    let (result, ()) = tokio::join!(s.update(), server);
    assert!(result.is_err());
    assert!(s.calls.try_recv().is_err(), "a refused call was queued");
}

fn refused(reply: &Value) {
    assert_eq!(reply["result"]["success"], false, "{reply}");
}

#[tokio::test]
async fn delta_calls_wait_for_the_server_to_announce_the_turn() {
    let mut s = Session::new();
    let (connect, mut peer) = attach(&s.listener);
    tokio::join!(connect, peer.open());
    let server = async {
        let start = peer.receive().await.unwrap();
        assert_eq!(start["method"], "turn/start");
        // Nothing has named the turn yet. A call must not do so itself.
        peer.request("t0", "note_patch", retitle()).await;
        refused(&peer.receive().await.unwrap());
        // The order on the wire counts, even when both arrive together.
        peer.request("t1", "note_patch", retitle()).await;
        peer.send(json!({"id":start["id"],"result":{"turn":{"id":"t1"}}}))
            .await;
        refused(&peer.receive().await.unwrap());
        // The response to turn/start is enough.
        peer.request("t0", "note_patch", retitle()).await;
        refused(&peer.receive().await.unwrap());
        peer.call("t1", "note_patch", retitle()).await;
        peer.send(json!({"method":"turn/started","params":{"threadId":"a","turn":{"id":"t1"}}}))
            .await;
        peer.usage("t1", [100, 0, 10], [100, 0, 10]).await;
        peer.finish("t1", "completed").await;
    };
    let meeting = async {
        let request = timeout(WAIT, s.calls.recv()).await.unwrap().unwrap();
        request.apply(|call| json!({"call":call.call_id}));
    };
    let update = s.listener.clone();
    let request = Session::request(&update);
    let update = update.update(&s.app, &s.dir, crate::desktop::tests::ID, &request);
    let (result, (), ()) = tokio::join!(update, server, meeting);
    assert!(result.is_ok());
    assert!(s.calls.try_recv().is_err(), "a refused call was queued");
}

#[tokio::test]
async fn delta_terminal_error_revokes_queued_calls_before_it_is_handled() {
    let mut s = Session::new();
    let (connect, mut peer) = attach(&s.listener);
    tokio::join!(connect, peer.open());
    let error = |retry: bool| {
        json!({"method":"error","params":{"threadId":"a","turnId":"t1","willRetry":retry,
            "error":{"message":"overloaded","codexErrorInfo":null}}})
    };
    let listener = s.listener.clone();
    let request = Session::request(&listener);
    let mut update = Box::pin(listener.update(&s.app, &s.dir, crate::desktop::tests::ID, &request));
    let server = async {
        peer.turn("t1").await;
        // The server retries by itself, so the turn goes on.
        peer.send(error(true)).await;
        peer.request("t1", "note_patch", retitle()).await;
        timeout(WAIT, s.calls.recv()).await.unwrap().unwrap()
    };
    let queued = tokio::select! {
        _ = &mut update => panic!("the turn has not finished"),
        queued = server => queued,
    };
    assert!(!queued.abandoned());
    // Nothing polls the update from here on. Only the reader sees the error.
    peer.send(error(false)).await;
    peer.request("t1", "note_patch", retitle()).await;
    refused(&peer.receive().await.unwrap());
    assert!(queued.abandoned());
    queued.apply(|call| panic!("late {} changed the meeting", call.tool));
    assert!(s.calls.try_recv().is_err(), "a refused call was queued");
}

#[tokio::test]
async fn delta_usage_spanning_the_end_of_a_turn_is_billed() {
    let late = || tokio::time::sleep(Duration::from_millis(150));
    // A refused interrupt, with reports before and after the turn ended.
    let s = Session::new();
    let (connect, mut peer) = attach(&s.listener);
    tokio::join!(connect, peer.open());
    let server = async {
        peer.turn("t1").await;
        peer.send(reroute()).await;
        let request = peer.receive().await.unwrap();
        assert_eq!(request["method"], "turn/interrupt");
        peer.send(json!({"id":request["id"],"error":{"code":-32600,"message":"no active turn"}}))
            .await;
        peer.usage("t1", [500, 200, 10], [500, 200, 10]).await;
        peer.finish("t1", "completed").await;
        late().await;
        peer.usage("t1", [700, 300, 20], [200, 100, 10]).await;
        late().await;
        peer.usage("t1", [900, 400, 30], [200, 100, 10]).await;
        while peer.receive().await.is_some() {}
    };
    let (result, ()) = tokio::join!(s.update(), server);
    assert!(result.is_err());
    assert_eq!(s.billed().await, ("memory", 900, 400, 30));
    assert_eq!(s.bills.bills.lock().unwrap().len(), 1);

    // A successful turn followed by the end of the session.
    let mut s = Session::new();
    let (connect, mut peer) = attach(&s.listener);
    tokio::join!(connect, peer.open());
    let server = async {
        peer.turn("t1").await;
        peer.usage("t1", [500, 200, 10], [500, 200, 10]).await;
        peer.finish("t1", "completed").await;
    };
    let (result, ()) = tokio::join!(s.update(), server);
    assert_eq!(result.ok().unwrap().charge.input, 500);
    s.listener = Default::default();
    late().await;
    peer.usage("t1", [900, 400, 30], [400, 200, 20]).await;
    assert_eq!(s.billed().await, ("memory", 400, 200, 20));
    assert!(peer.receive().await.is_none());
}

#[tokio::test]
async fn delta_usage_stays_owed_until_it_is_saved() {
    let s = Session::new();
    *s.bills.failures.lock().unwrap() = 2;
    let (connect, mut peer) = attach(&s.listener);
    tokio::join!(connect, peer.open());
    let server = async {
        peer.turn("t1").await;
        peer.send(reroute()).await;
        settle(&mut peer).await;
    };
    let (result, ()) = tokio::join!(s.update(), server);
    assert!(result.is_err());
    // The user learns about the failure once. The usage is not lost.
    assert_eq!(s.listener.notice().as_deref(), Some("disk full"));
    assert_eq!(s.billed().await, ("memory", 900, 400, 30));
    assert_eq!(s.bills.bills.lock().unwrap().len(), 1);
    assert_eq!(*s.bills.failures.lock().unwrap(), 0);
}

#[tokio::test]
async fn delta_usage_after_a_refused_interrupt_is_billed() {
    let s = Session::new();
    let (connect, mut peer) = attach(&s.listener);
    tokio::join!(connect, peer.open());
    let server = async {
        peer.turn("t1").await;
        peer.send(reroute()).await;
        let request = peer.receive().await.unwrap();
        assert_eq!(request["method"], "turn/interrupt");
        peer.send(json!({"id":request["id"],"error":{"code":-32600,"message":"no active turn"}}))
            .await;
        // Usage follows late, once before and once after the turn has ended.
        tokio::time::sleep(Duration::from_millis(150)).await;
        peer.finish("t1", "completed").await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        peer.usage("t1", [900, 400, 30], [900, 400, 30]).await;
        while peer.receive().await.is_some() {}
    };
    let (result, ()) = tokio::join!(s.update(), server);
    assert!(result.is_err());
    assert_eq!(s.billed().await, ("memory", 900, 400, 30));
    assert_eq!(s.bills.bills.lock().unwrap().len(), 1);
}

#[test]
fn delta_failed_billing_leaves_the_report_unchanged() {
    let s = Session::new();
    let id = crate::desktop::tests::ID;
    *s.app.billing.lock().unwrap() = Some((id.into(), crate::costs::Report::new("whisper")));
    let charge = || {
        crate::pricing::price(
            "gpt-6.3-astra",
            &json!({"usage":{"input_tokens":100,"output_tokens":10}}),
        )
    };
    let bill = || {
        crate::bill_once(&s.app, &s.dir, id, |report| {
            report.record("memory", "gpt-6.3-astra", charge(), true);
            Ok(())
        })
    };
    // A directory in the file's place makes saving fail.
    let file = s.dir.join("costs.json");
    std::fs::create_dir(&file).unwrap();
    assert!(bill().is_err());
    std::fs::remove_dir(&file).unwrap();
    bill().unwrap();
    let costs = json!(crate::costs::Report::load(&s.dir).unwrap());
    let task = plan_task(&costs, "memory").unwrap();
    assert_eq!(
        (&task["plan_calls"], &task["input"]),
        (&json!(1), &json!(100))
    );
}

/// Open the fixture's meeting with TALK, recording in delta mode.
fn record(cx: &mut gpui_kit::TestAppContext) -> (Fixture, PathBuf, Listener) {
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
            v.prefs.account = "personal".into();
            v.prefs.astra_live_delta = true;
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
    (f, dir, listener.unwrap())
}

fn tool_call(id: &str, tool: &str, arguments: Value) -> crate::quality::ToolCall {
    crate::quality::ToolCall {
        thread_id: "a".into(),
        turn_id: "t1".into(),
        call_id: id.into(),
        namespace: None,
        tool: tool.into(),
        arguments,
        supported_result_format: None,
    }
}

#[gpui_kit::test]
fn delta_queued_write_does_not_reach_the_meeting_after_a_reroute(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (f, dir, listener) = record(cx);
    let (connect, mut peer) = attach(&listener);
    f.rt.spawn(connect);
    let gate = Arc::new(tokio::sync::Notify::new());
    let queued = Arc::new(tokio::sync::Notify::new());
    let (go, sent) = (gate.clone(), queued.clone());
    let server = f.rt.spawn(async move {
        peer.open().await;
        peer.turn("t1").await;
        go.notified().await;
        peer.request(
            "t1",
            "board_apply",
            json!({"base_rev":0,"ops":[{"op":"create_topic","title":"Late"}]}),
        )
        .await;
        peer.request("t1", "note_patch", retitle()).await;
        sent.notify_one();
        tokio::time::sleep(Duration::from_millis(50)).await;
        peer.send(reroute()).await;
        while let Some(message) = peer.receive().await {
            if message["method"] == "turn/interrupt" {
                peer.send(json!({"id":message["id"],"result":{}})).await;
                peer.usage("t1", [900, 400, 30], [900, 400, 30]).await;
                peer.finish("t1", "interrupted").await;
            }
        }
    });
    for _ in 0..50 {
        f.rt.block_on(tokio::task::yield_now());
    }
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.request("memory", w, cx).unwrap();
            // The app is reading a file, so calls wait in the queue.
            v.busy = Some("Reading");
        })
    });
    gate.notify_one();
    f.rt.block_on(queued.notified());
    f.until(cx, |v| v.streams.is_empty());
    f.run(cx, |entity, _, cx| entity.update(cx, |v, _| v.busy = None));
    for _ in 0..10 {
        cx.executor().advance_clock(Duration::from_millis(25));
        f.poll(cx);
    }
    f.run(cx, |entity, _, cx| {
        let v = entity.read(cx);
        assert!(v.topics.topics.is_empty());
        let engine = &v.session.drafts.delta.as_ref().unwrap().engine;
        assert!(engine.calls.is_empty(), "{:?}", engine.calls);
        assert_eq!(engine.note.title(), "");
    });
    assert!(store::topics(&dir).unwrap().topics.is_empty());
    f.run(cx, |entity, _, cx| {
        entity.update(cx, |v, _| {
            v.session.drafts.listener = None;
        })
    });
    drop(listener);
    f.rt.block_on(async { timeout(WAIT, server).await.unwrap().unwrap() });
}

#[gpui_kit::test]
fn delta_keeps_staged_dialogue_in_the_window_and_archive(cx: &mut gpui_kit::TestAppContext) {
    let (f, dir, _listener) = record(cx);
    let feed = crate::live::Feed::default();
    {
        let mut c = feed.lock().unwrap();
        c.audio_file = "audio.wav".into();
        c.spans.insert((0, 1), (2000, 2000));
    }
    crate::live::complete(&feed, &dir, 1, 0, "One too. Three fore.").unwrap();
    f.run(cx, |entity, _, cx| {
        entity.update(cx, |v, cx| {
            let mut settings = v.config(cx);
            settings.model = "whisper".into();
            let c = feed.lock().unwrap();
            crate::quality::capture(&dir, &c, "audio.wav", &settings).unwrap();
            v.update_captions(c.transcript(), c.turns(), cx);
            assert_eq!(store::document(&dir).unwrap().turns, *v.turns);
            let split = |a: &str, b: &str| {
                json!({"op":"attribute","turn_id":1,"reason":"Voices",
                "parts":[{"speaker":"Ann","text":a},{"speaker":"Bob","text":b}]})
            };
            let fix = |heard: &str, likely: &str| {
                json!({"op":"correct","turn_id":1,
                "heard":heard,"likely":likely,"confidence":0.99,"reason":"Audio"})
            };
            for (id, ops, expected) in [
                (
                    "split",
                    json!([split("One too.", "Three fore.")]),
                    ["One too. ", "Three fore."],
                ),
                (
                    "both",
                    json!([fix("too", "two"), fix("fore", "four")]),
                    ["One two. ", "Three four."],
                ),
                (
                    "move",
                    json!([fix("One", "Won"), split("Won", "two. Three four.")]),
                    ["Won ", "two. Three four."],
                ),
            ] {
                let base = v.transcript_revision().unwrap();
                let args = json!({"base_rev":base,"ops":ops});
                let reply = v.delta_call(&tool_call(id, "transcript_patch", args), cx);
                assert_eq!(reply["status"], "ok", "{id}: {reply}");
                let parts = v.turns[0].parts(&v.lines[0]);
                assert_eq!(parts.len(), 2, "{id}");
                assert_eq!([parts[0].text.as_str(), parts[1].text.as_str()], expected);
                let sources = crate::desktop::citations::Citations::new(&v.turns);
                let tokens = format!("[[t1:{}]] / [[t1:{}]]", expected[0].trim(), expected[1]);
                assert!(parts[1].start > 0);
                assert_eq!(
                    sources.details(&tokens, &v.transcript),
                    format!(
                        "{} (00:00–00:02) / {} (00:00–00:02)",
                        expected[0].trim(),
                        expected[1].trim()
                    )
                );
                assert_eq!(store::document(&dir).unwrap().turns, *v.turns);
            }
        });
    });
}

#[gpui_kit::test]
fn delta_resegment_rolls_back_and_retries_the_same_call(cx: &mut gpui_kit::TestAppContext) {
    let (f, dir, _listener) = record(cx);
    let feed = crate::live::Captions::resume(String::new(), 0);
    {
        let mut c = feed.lock().unwrap();
        c.audio_file = "audio.wav".into();
        c.set_pair("Ada").unwrap();
        c.spans.insert((0, 1), (900, 700));
        c.spans.insert((1000, 1), (1800, 700));
    }
    crate::live::complete(&feed, &dir, 1, 0, "dalsza").unwrap();
    crate::live::complete(&feed, &dir, 1, 1000, "krawędź").unwrap();
    f.run(cx, |entity, _, cx| {
        entity.update(cx, |v, cx| {
            let mut settings = v.config(cx);
            settings.model = "whisper".into();
            let c = feed.lock().unwrap();
            crate::quality::capture(&dir, &c, "audio.wav", &settings).unwrap();
            let raw = c.transcript();
            let rows = c.turns();
            v.update_captions(raw.clone(), rows.clone(), cx);
            let batch = v.delta_batch().unwrap();
            let op = json!({"op":"resegment","turn_ids":[1,2],
                "rows":[{"turn_id":2,"text":"dalsza krawędź"}]});
            let args = json!({"base_rev":batch["state"]["transcript_rev"],"ops":[op]});
            let call = tool_call("join", "transcript_patch", args);
            // An external edit landed since the UI read these captions.
            let path = store::transcript_path(&dir).unwrap();
            let edited = raw.replace("krawędź", "changed");
            std::fs::write(&path, &edited).unwrap();
            assert_eq!(v.delta_call(&call, cx)["code"], "save_failed");
            assert_eq!(store::document(&dir).unwrap().transcript, edited);
            assert_eq!(*v.turns, rows);
            std::fs::write(&path, &raw).unwrap();
            let blocker = dir.join("turns.tmp");
            std::fs::create_dir(&blocker).unwrap();
            let failed = v.delta_call(&call, cx);
            assert_eq!(failed["code"], "save_failed", "{failed}");
            assert_eq!(*v.turns, rows);
            assert_eq!(store::document(&dir).unwrap().turns, rows);
            std::fs::remove_dir(&blocker).unwrap();
            let reply = v.delta_call(&call, cx);
            assert_eq!(reply["status"], "ok", "{reply}");
            assert_eq!(v.delta_call(&call, cx), reply);
            assert_eq!(v.turns.len(), 2);
            assert!(v.turns[0].hidden());
            assert_eq!(v.turns[1].visible(), "dalsza krawędź");
            let doc = store::document(&dir).unwrap();
            assert_eq!(*v.turns, doc.turns);
            assert_eq!(doc.transcript, v.transcript);
            assert_eq!(
                std::fs::read(dir.join("transcript-original.txt")).unwrap(),
                raw.as_bytes()
            );
            v.finish_delta(&raw, &rows);
            assert_eq!(v.delta_batch().unwrap()["edited_turns"], json!([]));
        })
    });
}

#[gpui_kit::test]
fn delta_failed_hint_save_can_be_retried(cx: &mut gpui_kit::TestAppContext) {
    let (f, dir, _listener) = record(cx);
    let call = || {
        tool_call(
            "hint",
            "hint",
            json!({"base_rev":0,"ops":[{"op":"show","kind":"suggest",
                "text":"Confirm the delivery time","why":"It is open","subject":"Party","intent":"delivery","source_turn_ids":[1]}]}),
        )
    };
    f.run(cx, |entity, _, cx| {
        entity.update(cx, |v, cx| {
            v.session.hint_run = Some(crate::desktop::hints::HintRun {
                invited: true,
                ..Default::default()
            });
            v.topic_error = Some("disk full".into());
            let reply = v.delta_call(&call(), cx);
            assert_eq!(reply["code"], "save_failed", "{reply}");
            assert!(v.hints.is_empty());
            let run = v.session.hint_run.as_ref().unwrap();
            assert!(run.prior.is_empty() && run.timing.decisions.is_empty());
            assert_eq!((run.timing.shown, run.timing.proposed), (0, 0));

            v.topic_error = None;
            let reply = v.delta_call(&call(), cx);
            assert_eq!(reply["results"][0]["hint_id"], "h-1", "{reply}");
            assert_eq!(v.hints.iter().filter(|h| !h.hidden).count(), 1);
            assert_eq!(v.hints[0].source_turn_ids, [1]);
            let run = v.session.hint_run.as_ref().unwrap();
            assert_eq!((run.prior.len(), run.timing.shown), (1, 1));
        })
    });
    let saved = store::topics(&dir).unwrap();
    assert_eq!(saved.memory["history"].as_array().unwrap().len(), 1);
}

#[gpui_kit::test]
fn correction_retires_a_queued_card_before_it_can_be_revealed(cx: &mut gpui_kit::TestAppContext) {
    let (f, _, _listener) = record(cx);
    f.run(cx, |entity, _, cx| {
        entity.update(cx, |v, cx| {
            v.session.hint_run = Some(crate::desktop::hints::HintRun { invited: true, ..Default::default() });
            let show = |intent: &str, id: u64| tool_call(intent, "hint", json!({"base_rev":0,"ops":[
                {"op":"show","kind":"suggest","text":format!("Confirm {intent}"),"why":"Open","intent":intent,"source_turn_ids":[id]}
            ]}));
            assert_eq!(v.delta_call(&show("day", 2), cx)["status"], "ok");
            v.hover = true;
            assert_eq!(v.delta_call(&show("count", 1), cx)["results"][0]["queued"], true);
            let edit = tool_call("change", "transcript_patch", json!({"base_rev":v.transcript_revision().unwrap(),"ops":[
                {"op":"correct","turn_id":1,"heard":"40","likely":"14","reason":"clip","confidence":0.99}
            ]}));
            assert_eq!(v.editor_call(&edit, cx)["status"], "ok");
            v.hover = false;
            v.reveal_queued_hints(cx);
            assert!(!v.hints[0].hidden && v.hints[1].hidden);
            assert_eq!(v.topics.memory["history"][1]["state"], "source_changed");
        })
    });
}

#[gpui_kit::test]
fn delta_removing_the_last_section_clears_the_ready_note(cx: &mut gpui_kit::TestAppContext) {
    let (f, _, listener) = record(cx);
    f.run(cx, |entity, _, cx| {
        entity.update(cx, |v, cx| {
            let mut patch = |v: &mut crate::desktop::Desktop, id: &str, base: u64, op: Value| {
                let reply = v.delta_call(
                    &tool_call(id, "note_patch", json!({"base_rev":base,"ops":[op]})),
                    cx,
                );
                assert_eq!(reply["status"], "ok", "{reply}");
            };
            let accept = |v: &mut crate::desktop::Desktop| {
                v.delta_batch();
                let (text, rows) = (v.transcript.clone(), (*v.turns).clone());
                v.finish_delta(&text, &rows);
            };
            // A title is not a note.
            patch(v, "1", 0, json!({"op":TITLE,"title":"Party"}));
            accept(v);
            assert!(v.session.drafts.ready.is_none());
            assert!(v.session.drafts.working().is_none());
            patch(
                v,
                "2",
                1,
                json!({"op":"upsert_section","section_id":"a","heading":"A","markdown":"B"}),
            );
            accept(v);
            assert!(v.session.drafts.ready.is_some());
            patch(v, "3", 2, json!({"op":"remove_section","section_id":"a"}));
            assert!(v.session.drafts.ready.is_none());
            accept(v);
            assert!(v.session.drafts.ready.is_none());
        })
    });
    // Without content the final note is an error, not an empty file.
    let (connect, mut peer) = attach(&listener);
    let result = f.rt.block_on(async {
        tokio::join!(connect, peer.open());
        let server = async {
            peer.turn("t1").await;
            peer.usage("t1", [100, 0, 10], [100, 0, 10]).await;
            peer.finish("t1", "completed").await;
        };
        tokio::join!(listener.reconcile_tools("{}"), server).0
    });
    assert!(result.is_err());
}

/// Finish with a draft that already covers the whole transcript.
async fn save_final(s: &Session, summary: &str) -> crate::AssistReply {
    let mut request = Session::request(&s.listener);
    request.mode = "final".into();
    request.extra.draft = Some(crate::notes::Draft {
        speech: crate::notes::speech(TALK, &TranscriptTurn::legacy(TALK)),
        text: format!("TITLE: Party\n{summary}"),
    });
    let stream = crate::ReplyStream::new(std::sync::mpsc::channel().0);
    crate::assist(
        &s.app,
        crate::desktop::tests::ID.into(),
        &mut request,
        &stream,
    )
    .await
    .unwrap_or_else(|e| panic!("{}", e.message()))
}

#[tokio::test]
async fn delta_stop_keeps_a_note_edited_during_the_recording() {
    let mut s = Session::new();
    let file = s.dir.join("summary.md");
    std::fs::write(&file, "Earlier note").unwrap();
    let start = |s: &Session| {
        Listener::delta(
            agent_tools::functions(),
            store::saved_summary(&s.dir).unwrap(),
            Box::new(|_, _| Ok(())),
        )
        .0
    };
    // An untouched note is replaced as before.
    s.listener = start(&s);
    assert_eq!(save_final(&s, NOTE).await.text, NOTE);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), NOTE);
    assert!(s.listener.notice().is_none());

    s.listener = start(&s);
    std::fs::write(&file, "My own words").unwrap();
    for n in 1..=2 {
        let reply = save_final(&s, NOTE).await;
        assert_eq!(reply.text, "My own words");
        assert_eq!(reply.suggested_title.as_deref(), Some("Party"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "My own words");
        let name = format!("summary.generated-{n}.md");
        assert_eq!(std::fs::read_to_string(s.dir.join(&name)).unwrap(), NOTE);
        assert!(s.listener.notice().unwrap().contains(&name));
    }
    let export = std::fs::read_to_string(s.dir.join("Minuta.md")).unwrap();
    assert!(export.contains("My own words"));

    // Clearing the note is an edit as well.
    s.listener = start(&s);
    std::fs::write(&file, "").unwrap();
    assert_eq!(save_final(&s, NOTE).await.text, "");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
    let name = "summary.generated-3.md";
    assert_eq!(std::fs::read_to_string(s.dir.join(name)).unwrap(), NOTE);
    assert!(s.listener.notice().unwrap().contains(name));

    // Without a note at the start there is nothing to protect.
    s.listener = start(&s);
    std::fs::write(&file, "\n").unwrap();
    assert_eq!(save_final(&s, NOTE).await.text, NOTE);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), NOTE);
    assert!(s.listener.notice().is_none());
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
    assert!(s.bills.bills.lock().unwrap().is_empty());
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
