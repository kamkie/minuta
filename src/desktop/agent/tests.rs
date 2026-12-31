//! Astra Agent against scripted App Servers. No process, account or network is
//! involved.
use super::{AgentAudio, instructions};
use crate::{
    desktop::{
        A, Desktop, Mode, Page, Preferences, agent_tools,
        delta::tests::Peer,
        t,
        tests::{Fixture, ID},
    },
    quality::{Agent, WebSearch},
    store::{self, TranscriptTurn},
};
use gpui_kit::test::TestWindowExt;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::io::{BufReader, duplex, split};

mod answer_corrections;
mod hint_corrections;

pub(super) const TALK: &str = "[00:01] Ada · We ordered 40 trays of salmn\n\
[00:05] Ben · Who brings the rice?\n\
[00:09] Ada · Ben brings the rice on Friday";
const LATER: &str = "[00:14] Ben · The van arrives at noon";

fn peer(stream: tokio::io::DuplexStream) -> Peer {
    Peer {
        stream: BufReader::new(stream),
        calls: 0,
    }
}

/// Connect the persisted thread to a script instead of an installed Codex.
pub(super) fn attach(f: &Fixture, agent: &Agent, cwd: &Path) -> Peer {
    let (client, server) = duplex(1 << 20);
    let (reader, writer) = split(client);
    let (agent, cwd) = (agent.clone(), cwd.to_owned());
    f.rt.spawn(async move {
        if let Err(error) = agent.attach(reader, writer, &cwd).await {
            panic!("{}", error.message());
        }
    });
    peer(server)
}

fn started(cwd: &Value) -> Value {
    json!({
        "thread":{"id":"a","ephemeral":false},"model":"gpt-6.3-astra","modelProvider":"openai",
        "cwd":cwd,"sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"never",
        "approvalsReviewer":"user",
        "instructionSources":[Path::new(cwd.as_str().unwrap()).join("AGENTS.md")]
    })
}

impl Peer {
    /// Answer the checks of a persisted thread and return its parameters.
    pub(super) async fn persist(&mut self) -> Value {
        self.respond("config/read", json!({"config":{}})).await;
        let mut request = self.receive().await.unwrap();
        assert_eq!(request["method"], "thread/start");
        let p = request["params"].take();
        assert_eq!(p["ephemeral"], false);
        assert_eq!(p["historyMode"], "paginated");
        assert_eq!(p["sandbox"], "read-only");
        assert_eq!(p["approvalPolicy"], "never");
        assert_eq!(p["approvalsReviewer"], "user");
        assert_eq!(p["useSearchMcp"], false);
        assert_eq!(p["config"]["notify"], json!([]));
        // The thread must keep working in Codex Desktop without Minuta.
        assert!(p.get("dynamicTools").is_none(), "{p}");
        self.send(json!({"id":request["id"],"result":started(&p["cwd"])}))
            .await;
        self.respond("mcpServerStatus/list", json!({"data":[],"nextCursor":null}))
            .await;
        let name = self.respond("thread/name/set", json!({})).await;
        assert_eq!(name["threadId"], "a");
        assert!(name["name"].as_str().unwrap().starts_with("Minuta · "));
        p
    }

    /// Accept the closing message, which must not start a turn.
    async fn handover(&mut self) -> String {
        let p = self.respond("thread/inject_items", json!({})).await;
        assert_eq!(p["threadId"], "a");
        assert_eq!(p["items"].as_array().unwrap().len(), 1, "{p}");
        let item = &p["items"][0];
        assert_eq!(
            (&item["type"], &item["role"]),
            (&json!("message"), &json!("developer"))
        );
        assert_eq!(item["content"][0]["type"], "input_text");
        let text = item["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("### Meeting finished\n"), "{text}");
        assert!(text.contains("readable Markdown, not JSON"), "{text}");
        text.to_owned()
    }

    pub(super) async fn begin(&mut self, id: &str) -> Value {
        let p = self.respond("turn/start", json!({"turn":{"id":id}})).await;
        assert_eq!(p["threadId"], "a");
        for item in p["input"].as_array().unwrap() {
            assert_eq!(item["type"], "text", "the saved thread received media");
        }
        self.send(json!({"method":"turn/started","params":{"threadId":"a","turn":{"id":id}}}))
            .await;
        p
    }

    async fn item(&mut self, stage: &str, turn: &str, item: Value) {
        self.send(json!({"method":format!("item/{stage}"),"params":{"threadId":"a","turnId":turn,"item":item}}))
            .await;
    }

    pub(super) async fn answer(&mut self, turn: &str, text: &str, usage: u64) {
        self.item(
            "completed",
            turn,
            json!({"type":"agentMessage","phase":"commentary","text":"I'll read the rubric."}),
        )
        .await;
        self.item(
            "completed",
            turn,
            json!({"type":"agentMessage","phase":"final_answer","text":text}),
        )
        .await;
        self.usage(turn, [usage, 0, 10], [100, 0, 10]).await;
        self.finish(turn, "completed").await;
    }
}

pub(super) fn update(fields: Value) -> String {
    let mut all = json!({"summary_line":"Noted.","command_ops":[],"answer":null,"command_text":null,"answer_topic_id":null,"transcript_ops":[],"board_ops":[],"note_ops":[],"hint_ops":[]});
    for (key, value) in fields.as_object().unwrap() {
        all[key] = value.clone();
    }
    all.to_string()
}

fn state(p: &Value) -> Value {
    let entry = &p["additionalContext"]["minuta_state"];
    assert_eq!(entry["kind"], "application");
    serde_json::from_str(entry["value"].as_str().unwrap()).unwrap()
}

fn message(p: &Value) -> &str {
    p["input"][0]["text"].as_str().unwrap()
}

fn capabilities(p: &Value) -> Value {
    let settings = &p["additionalContext"]["minuta_settings"]["value"];
    serde_json::from_str::<Value>(settings.as_str().unwrap()).unwrap()["capabilities"].take()
}

/// Captions whose clips came with a turn, in order.
fn clips(p: &Value) -> Vec<u64> {
    let map = state(p)["audio_map"].take();
    let map = map.as_array().cloned().unwrap_or_default();
    let audio = p["input"].as_array().unwrap().iter();
    let audio = audio.filter(|item| item["type"] == "audio").count();
    assert_eq!(audio, usize::from(!map.is_empty()));
    map.iter().filter_map(|c| c["turn_id"].as_u64()).collect()
}

struct Recording {
    f: Fixture,
    dir: PathBuf,
    context: tempfile::TempDir,
}

/// A recording in agent mode with TALK on screen and no connection yet.
fn record(cx: &mut gpui_kit::TestAppContext, audio: AgentAudio) -> (Recording, Agent) {
    record_with_persistence(cx, audio, true)
}

fn record_with_persistence(
    cx: &mut gpui_kit::TestAppContext,
    audio: AgentAudio,
    persist: bool,
) -> (Recording, Agent) {
    record_with_options(cx, audio, persist, false)
}

fn record_with_options(
    cx: &mut gpui_kit::TestAppContext,
    audio: AgentAudio,
    persist: bool,
    adaptive: bool,
) -> (Recording, Agent) {
    let f = Fixture::new(cx, false);
    let mut dir = PathBuf::new();
    f.run(cx, |entity, _, cx| {
        dir = store::folder(&entity.read(cx).backend.root, ID).unwrap();
    });
    store::recover_transcript(&dir, TALK).unwrap();
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| v.click(A::Open(ID.into()), w, cx))
    });
    f.until(cx, |v| v.pending == 0);
    let context = tempfile::tempdir().unwrap();
    std::fs::write(context.path().join("AGENTS.md"), "Use the rubric.").unwrap();
    let mut agent = None;
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.prefs.account = "personal".into();
            v.prefs.agent_context_dir = Some(context.path().to_owned());
            v.prefs.agent_audio = audio;
            v.prefs.agent_persist = persist;
            v.session.mode = Some(Mode::Device);
            v.set("final_model", "gpt-6.3-astra", w, cx);
            v.click(A::AstraNotes("agent".into()), w, cx);
            assert!(v.agent_mode(cx));
            v.check_agent().unwrap();
            let rows = (*v.turns).clone();
            v.update_captions(String::new(), vec![], cx);
            v.recording = true;
            v.begin_session();
            v.start_agent_with(adaptive, w, cx);
            v.meter["ms"] = json!(40_000);
            v.update_captions(TALK.into(), rows, cx);
            agent = v.agent().cloned();
        })
    });
    (Recording { f, dir, context }, agent.unwrap())
}

fn spin(f: &Fixture) {
    for _ in 0..80 {
        f.rt.block_on(tokio::task::yield_now());
    }
}

fn act(
    f: &Fixture,
    cx: &mut gpui_kit::TestAppContext,
    run: impl FnOnce(&mut Desktop, &mut gpui_kit::Window, &mut gpui_kit::Context<Desktop>),
) {
    f.run(cx, |entity, w, cx| entity.update(cx, |v, cx| run(v, w, cx)));
}

/// Commit one caption, on screen and on disk.
fn say(v: &mut Desktop, line: &str, ms: u64, cx: &mut gpui_kit::Context<Desktop>) {
    let mut rows = (*v.turns).clone();
    let words = line.split_once(" · ").unwrap().1;
    rows.push(TranscriptTurn::new(rows.len() as u64 + 1, words));
    v.meter["ms"] = json!(ms);
    let text = format!(
        "{}
{line}",
        v.transcript
    );
    let dir = store::folder(&v.backend.root, ID).unwrap();
    store::recover_transcript(&dir, &text).unwrap();
    store::save_turns(&dir, &rows).unwrap();
    v.update_captions(text, rows, cx);
}

fn stop(f: &Fixture, cx: &mut gpui_kit::TestAppContext) {
    act(f, cx, |v, _, _| {
        v.recording = false;
        v.end_after = true;
        v.session.finishing = true;
    });
    f.finish(cx);
}

#[gpui_kit::test]
fn agent_follows_the_meeting_and_hands_the_thread_over(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    act(&f, cx, |v, _, cx| {
        let mut rows = (*v.turns).clone();
        for (row, start) in rows.iter_mut().zip([1000, 5000, 9000]) {
            row.span = Some(store::TurnSpan {
                start,
                end: start + 3100,
                source: 1,
            });
        }
        store::save_turns(&dir, &rows).unwrap();
        v.update_captions(TALK.into(), rows, cx);
    });
    let mut server = attach(&f, &agent, context.path());
    let folder = dir.clone();
    let cwd = context.path().to_owned();
    let script = f.rt.spawn(async move {
        let p = server.persist().await;
        assert_eq!(Path::new(p["cwd"].as_str().unwrap()), cwd);
        assert_eq!(p["config"]["web_search"], "disabled");
        assert!(p["developerInstructions"].as_str().unwrap().contains("transcript_ops"));
        // The folder is read before the first captions need an answer.
        let p = server.begin("t0").await;
        assert!(message(&p).starts_with("### Meeting starting"));
        assert_eq!(p["effort"], "low");
        assert_eq!(p["outputSchema"],agent_tools::update());
        server.answer("t0", &update(json!({"summary_line":"I will apply the rubric."})), 100).await;

        let p = server.begin("t1").await;
        assert_eq!(p["effort"], "low");
        assert_eq!(p["outputSchema"], agent_tools::update());
        let text = message(&p);
        assert!(text.contains("### Live transcript 00:01–00:13\n[00:01] Ada · We ordered"), "{text}");
        // People read this message in Codex Desktop. IDs stay in the context.
        assert!(!text.contains("turn_id") && !text.contains("_rev"), "{text}");
        let s = state(&p);
        assert_eq!(s["captions"], json!([[1, "00:01"], [2, "00:05"], [3, "00:09"]]));
        assert_eq!(s["meeting_spans"]["3"], json!([[3,9000,12100]]));
        assert_eq!(s["topics"], json!([]));
        assert!(s["board_rev"].is_u64() && s.get("document").is_none());
        let reply = update(json!({
            "board_ops":[
                {"op":"create_topic","title":"Party food","summary":null,"ref":"new-1"},
                {"op":"add_fact","topic_id":"new-1","kind":"decision","text":"40 trays of salmon ordered","turn_id":1,
                    "quote":"40 trays of salmn","replaces_entry_id":null,"owner":null,"deadline":null},
                {"op":"open_question","topic_id":"new-1","text":"Who brings the rice?","intent":"rice-owner",
                    "turn_ids":[2],"known":null,"gaps":null,"ref":"new-2"},
                {"op":"update_question","question_id":"new-2","state":"answered","known":null,"gaps":null,
                    "answer":"Ben, on Friday","answer_turn_id":3,"answer_quote":"Ben brings the rice","speaker_independent":null},
                {"op":"update_topic","topic_id":"missing","title":"No","status":null,"summary":null}
            ],
            "hint_ops":[{"op":"show","kind":"suggest","text":"Confirm the delivery time","why":"It is open","source_turn_ids":[1],
                "intent":"delivery","topic_id":"new-1","subject":null,"requested":null,"request_turn_id":null,
                "qa":null,"importance":null,"merge_targets":null}],
            "note_ops":[
                {"op":"set_title","title":"Party plan"},
                {"op":"set_tldr","markdown":"The salmon is ordered."},
                {"op":"upsert_section","layer":"note","section_id":"order","heading":"Order","markdown":"- 40 trays of salmon","after_section_id":null},
                {"op":"upsert_section","layer":"details","section_id":"order","heading":"Evidence","markdown":"[[t1:40 trays of salmon]] · Ada confirmed the quantity.\n\n[[t2:unverified wording]] · Check the question.","after_section_id":null}
            ],
            "transcript_ops":[{"op":"correct","turn_id":1,"heard":"salmn","likely":"salmon",
                "reason":"glossary","confidence":0.99,"vocabulary":null}]
        }));
        server.answer("t1", &reply, 200).await;

        let p = server.begin("t2").await;
        assert_eq!(message(&p), "### Live transcript 00:14\n[00:14] Ben · The van arrives at noon\n");
        let s = state(&p);
        assert_eq!(s["topics"][0]["title"], "Party food");
        assert_eq!(s["note"]["sections"][0]["section_id"], "order");
        // New IDs and rejections come back with the next batch.
        let results = s["last_results"]["board_ops"].as_array().unwrap();
        assert_eq!(results[0]["topic_id"], s["topics"][0]["topic_id"]);
        assert!(results[1]["entry_id"].is_string());
        assert_eq!(results[4]["code"], "unknown_topic");
        assert_eq!(s["last_results"]["note_ops"][3]["unresolved_sources"],json!([{"turn_id":2,"quote":"unverified wording"}]));
        server.answer("t2", &update(json!({"transcript_ops":[]})), 300).await;

        // The board caught up, but a note review was deferred until Stop.
        assert_eq!(s["note_due"],false);
        let p = server.begin("flush").await;
        assert!(message(&p).starts_with("### Recording stopped"));
        assert_eq!(state(&p)["note_due"],true);
        let ops = json!([{"op":"set_tldr","markdown":"The van arrives at noon."}]);
        server.answer("flush",&update(json!({"note_ops":ops})),400).await;
        let p = server.respond("thread/name/set", json!({})).await;
        assert_eq!(p["name"], "Minuta · Review");
        let text = server.handover().await;
        let transcript = store::transcript_path(&folder).unwrap();
        for path in [
            folder.join("Minuta.md"),
            folder.join("summary.md"),
            folder.join("topics.json"),
            transcript,
        ] {
            let path = path.display().to_string();
            assert!(text.contains(&path), "{path} is missing: {text}");
        }
        let p = server.respond("thread/settings/update", json!({})).await;
        assert_eq!(p, json!({"threadId":"a","approvalPolicy":"on-request"}));
        // Closing stdin releases the thread. Nothing deletes it.
        let end = server.receive().await;
        assert!(end.is_none(), "unexpected request after the handover: {end:?}");
    });
    spin(&f);
    act(&f, cx, |v, w, cx| v.open_agent(w, cx));
    f.until(cx, |v| v.pending == 0);
    act(&f, cx, |v, w, cx| {
        assert!(v.message.is_empty(), "{}", v.message);
        let (thread, sources) = v.agent().unwrap().thread().unwrap();
        assert_eq!((thread.id.as_str(), sources.len()), ("a", 1));
        v.session.hint_requested = true;
        v.request("memory", w, cx).unwrap();
    });
    f.until(cx, |v| v.pending == 0 && v.streams.is_empty());
    act(&f, cx, |v, w, cx| {
        assert!(v.message.is_empty(), "{}", v.message);
        let topic = &v.topics.topics[0];
        assert_eq!(topic.questions[0].state, store::AnswerState::Answered);
        let shown = v.hints.iter().filter(|h| !h.hidden).collect::<Vec<_>>();
        assert_eq!(shown[0].text, "Confirm the delivery time");
        assert!(v.transcript.contains("40 trays of salmon\n"));
        assert_eq!(v.last_analysis, v.transcript);
        assert!(v.session.drafts.ready.is_some());
        say(v, LATER, 40_000, cx);
        v.request("memory", w, cx).unwrap();
    });
    f.until(cx, |v| v.pending == 0 && v.streams.is_empty());
    stop(&f, cx);
    f.rt.block_on(script).unwrap();
    act(&f, cx, |v, _, _| {
        assert!(v.message.is_empty(), "{}", v.message);
        assert!(!v.session.handing_off && v.session.drafts.listener.is_none());
        assert_eq!(v.session.codex_thread.as_ref().unwrap().id, "a");
    });
    let saved: Value =
        serde_json::from_slice(&std::fs::read(dir.join("meeting.json")).unwrap()).unwrap();
    assert_eq!(saved["codex_thread_id"], "a");
    assert_eq!(saved["codex_thread_title"], "Minuta · Review");
    assert_eq!(
        Path::new(saved["codex_thread_cwd"].as_str().unwrap()),
        context.path()
    );
    let note = std::fs::read_to_string(dir.join("summary.md")).unwrap();
    let (overview, details) = store::note_parts(&note);
    let (tldr, body) = store::note_layers(overview);
    assert!(tldr.contains("The van arrives at noon."));
    assert!(body.contains("40 trays of salmon"));
    assert!(details.contains("00:01–00:05 · 40 trays of salmon · Ada"));
    assert!(details.contains("≈00:05 · unverified wording · Check the question."));
    assert!(
        std::fs::read_to_string(dir.join("Minuta.md"))
            .unwrap()
            .contains(details)
    );
    // Three live turns and the final note review. The handover costs nothing.
    let costs = json!(crate::costs::Report::load(&dir).unwrap());
    let tasks = costs["tasks"].as_array().unwrap();
    let find = |mode: &str| tasks.iter().find(|t| t["mode"] == mode);
    assert_eq!(find("memory").unwrap()["input"], 300);
    assert!(find("final").is_some(), "{costs}");
}

#[gpui_kit::test]
fn agent_urgent_request_steers_the_running_turn(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let running = Arc::new(tokio::sync::Notify::new());
    let ready = running.clone();
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("t1").await;
        server.item("started", "t1", json!({"type":"commandExecution"})).await;
        ready.notify_one();
        let mut p = server.receive().await.unwrap();
        assert_eq!(p["method"], "turn/steer");
        server.send(json!({"id":p["id"],"result":{"turnId":"t1"}})).await;
        let p = p["params"].take();
        assert_eq!(p["expectedTurnId"], "t1");
        assert!(message(&p).starts_with("### Urgent\nThe user asks for a hint now."));
        // Captions that arrived meanwhile come along.
        assert!(message(&p).contains("[00:14] Ben · The van arrives at noon"));
        // The turn already has its own captions.
        assert!(!message(&p).contains("40 trays"), "{}", message(&p));
        assert_eq!(state(&p)["guidance"]["requested"], true);
        let hint = json!([{"op":"show","kind":"suggest","text":"Ask for the van's number","why":"Noon is close","source_turn_ids":[4],
            "intent":"van","topic_id":null,"subject":"Delivery","requested":true,"request_turn_id":null,
            "qa":null,"importance":null,"merge_targets":null}]);
        server.answer("t1", &update(json!({"hint_ops":hint})), 100).await;

        // The next urgent request finds no turn it could join.
        let p = server.begin("t2").await;
        // The answered request covered the caption it brought.
        assert!(message(&p).starts_with("### Live transcript 00:20"), "{}", message(&p));
        ready.notify_one();
        let p = server.receive().await.unwrap();
        assert_eq!(p["method"], "turn/steer");
        server.send(json!({"id":p["id"],"error":{"code":-32600,"message":"no active turn to steer"}}))
            .await;
        server.answer("t2", &update(json!({})), 200).await;
        let p = server.begin("t3").await;
        assert!(message(&p).contains("### Hint requested"), "{}", message(&p));
        server.answer("t3", &update(json!({})), 300).await;
        while server.receive().await.is_some() {}
    });
    spin(&f);
    act(&f, cx, |v, w, cx| {
        // The notes request comes first and carries no hint request.
        v.session.hint_due = None;
        v.request("memory", w, cx).unwrap();
    });
    f.rt.block_on(running.notified());
    f.until(cx, |v| v.agent().unwrap().running());
    act(&f, cx, |v, w, cx| {
        say(v, LATER, 40_000, cx);
        v.session.urgent = false;
        v.click(A::Hint, w, cx);
        assert!(v.session.queued.contains_key("memory"));
        v.automate(Duration::ZERO, w, cx);
        // One request is enough.
        v.automate(Duration::ZERO, w, cx);
    });
    f.until(cx, |v| v.pending == 0 && v.streams.is_empty());
    act(&f, cx, |v, w, cx| {
        assert!(v.message.is_empty(), "{}", v.message);
        let shown = v.hints.iter().filter(|h| !h.hidden).collect::<Vec<_>>();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].text, "Ask for the van's number");
        assert!(!v.session.hint_requested);
        // Nothing new was said, so no turn is spent on it.
        v.session.hint_due = None;
        v.request("memory", w, cx).unwrap();
    });
    f.until(cx, |v| v.pending == 0 && v.streams.is_empty());
    // A request that was never made is not counted.
    assert_eq!(task(&dir, "memory")["calls"], 1);
    act(&f, cx, |v, w, cx| {
        assert!(v.message.is_empty(), "{}", v.message);
        say(v, "[00:20] Ada · Good", 60_000, cx);
        v.session.hint_due = None;
        v.request("memory", w, cx).unwrap();
    });
    f.rt.block_on(running.notified());
    f.until(cx, |v| v.agent().unwrap().running());
    act(&f, cx, |v, w, cx| {
        v.click(A::Hint, w, cx);
    });
    // The window's clock keeps asking until the request has been answered.
    let limit = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let mut done = false;
        act(&f, cx, |v, w, cx| {
            v.automate(Duration::ZERO, w, cx);
            done = v.pending == 0 && v.streams.is_empty() && !v.session.hint_requested;
        });
        if done {
            break;
        }
        assert!(std::time::Instant::now() < limit, "the request was lost");
        f.poll(cx);
    }
    act(&f, cx, |v, _, _| {
        v.session.drafts.listener = None;
    });
    drop(agent);
    f.poll(cx);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn agent_skipped_turn_keeps_its_captions_for_the_next_update(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("t1").await;
        server
            .item("started", "t1", json!({"type":"commandExecution"}))
            .await;
        let p = server.respond("turn/interrupt", json!({})).await;
        assert_eq!(p, json!({"threadId":"a","turnId":"t1"}));
        server.usage("t1", [100, 0, 10], [100, 0, 10]).await;
        server.finish("t1", "interrupted").await;
        // Stop brings the note up to date on the same thread.
        let p = server.begin("t2").await;
        assert_eq!(p["effort"], "medium");
        assert!(message(&p).starts_with("### Recording stopped"));
        // No update covers its captions yet.
        assert!(
            message(&p).contains("### Still to cover"),
            "{}",
            message(&p)
        );
        assert!(message(&p).contains("40 trays"), "{}", message(&p));
        let note = json!([{"op":"set_tldr","markdown":"The salmon is ordered."}]);
        server
            .answer("t2", &update(json!({"note_ops":note})), 200)
            .await;
        server.respond("thread/name/set", json!({})).await;
        // A refused closing message still leaves a usable thread.
        let request = server.receive().await.unwrap();
        assert_eq!(request["method"], "thread/inject_items");
        server
            .send(json!({"id":request["id"],"error":{"code":-32600,"message":"no"}}))
            .await;
        let p = server.respond("thread/settings/update", json!({})).await;
        assert_eq!(p["approvalPolicy"], "on-request");
        while server.receive().await.is_some() {}
    });
    spin(&f);
    act(&f, cx, |v, w, cx| v.request("memory", w, cx).unwrap());
    f.until(cx, |v| {
        v.agent()
            .unwrap()
            .activity()
            .is_some_and(|(kind, _)| kind == crate::quality::Activity::Reading)
    });
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.prefs.metrics = true;
            v.ui.no_hints = true;
            v.ui.no_notes = true;
            cx.notify()
        });
        w.render_frame(cx);
        let label = w.find("astra-live-progress").label().unwrap().to_owned();
        assert!(
            label.starts_with("Astra Agent · Reading files · "),
            "{label}"
        );
        w.click("SkipTurn", cx);
    });
    f.until(cx, |v| v.pending == 0 && v.streams.is_empty());
    act(&f, cx, |v, _, _| {
        assert!(v.message.is_empty(), "{}", v.message);
        assert!(!v.session.failed.contains(&"memory"));
        // Nothing covers these captions yet.
        assert!(v.session.drafts.covered.is_empty());
        assert!(v.session.drafts.ready.is_none());
        assert_eq!(v.last_analysis, v.transcript);
        v.meter["ms"] = json!(312_000);
    });
    f.run(cx, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find_all("frontier-analysis-lag").is_empty());
        assert_eq!(w.find("analysis-lag").label(), Some("Agent: Caught up"));
    });
    stop(&f, cx);
    f.rt.block_on(script).unwrap();
    act(&f, cx, |v, _, _| {
        assert!(
            v.message
                .starts_with("The note is saved. The Codex thread was not fully prepared."),
            "{}",
            v.message
        );
        assert_eq!(v.session.codex_thread.as_ref().unwrap().id, "a");
    });
    let note = std::fs::read_to_string(dir.join("summary.md")).unwrap();
    assert!(note.contains("The salmon is ordered."));
}

/// Audio and an archive for TALK, as the recorder leaves them after Stop.
pub(super) fn capture(dir: &Path) {
    let mut writer = hound::WavWriter::create(dir.join("audio.wav"), crate::audio::SPEC).unwrap();
    for n in 0..24_000 * 12 {
        let sample = (n % 200) as i16 * 40;
        writer.write_sample(sample).unwrap();
        writer.write_sample(sample).unwrap();
    }
    writer.finalize().unwrap();
    let turns = TALK
        .lines()
        .zip(TranscriptTurn::legacy(TALK))
        .zip([1_000u64, 5_000, 9_000])
        .map(|((line, row), start)| {
            json!({"start":start,"end":start + 2_000,"source":1,"offset":0,"file":"audio.wav",
                "voiced":2_000,"line":line,"manual":false,"repaired":false,"estimated":false,"layer":row})
        })
        .collect::<Vec<_>>();
    let archive = json!({"sheet":{"turns":turns,"crlf":false,"trailing":false},"undo":null,
        "languages":[],"latest":"audio.wav","model":"whisper"});
    std::fs::write(dir.join("quality.json"), archive.to_string()).unwrap();
}

#[gpui_kit::test]
fn agent_audio_lane_corrects_captions_outside_the_saved_thread(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
    capture(&dir);
    let seen = Arc::new(Mutex::new(String::new()));
    let log = seen.clone();
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        let p = server.persist().await;
        assert!(
            p["developerInstructions"]
                .as_str()
                .unwrap()
                .contains("separate editor")
        );
        let p = server.begin("t1").await;
        // The other session owns the captions.
        assert_eq!(p["outputSchema"], agent_tools::update());
        assert_eq!(state(&p)["captions"].as_array().unwrap().len(), 3);
        log.lock().unwrap().push_str(&p.to_string());
        let note = json!([{"op":"set_tldr","markdown":"40 trays are ordered."}]);
        server
            .answer("t1", &update(json!({"note_ops":note})), 100)
            .await;
        let p = server.begin("t2").await;
        log.lock().unwrap().push_str(&p.to_string());
        let text = message(&p);
        assert!(text.contains("### Corrected captions"), "{text}");
        assert!(
            text.contains("[00:01] Ada · We ordered 40 trays of salmon"),
            "{text}"
        );
        // Evidence still quotes the recognized words.
        assert_eq!(state(&p)["quote_text"]["1"], "We ordered 40 trays of salmn");
        server.answer("t2", &update(json!({})), 200).await;
        while server.receive().await.is_some() {}
    });

    let (client, stream) = duplex(1 << 22);
    let (reader, writer) = split(client);
    let lane = agent.editor().unwrap().clone();
    f.rt.spawn(async move {
        if let Err(error) = lane.attach(reader, writer).await {
            panic!("{}", error.message());
        }
    });
    let mut listener = peer(stream);
    let audio = f.rt.spawn(async move {
        listener
            .respond(
                "account/read",
                json!({"account":{"type":"chatgpt","email":"a@example.com"}}),
            )
            .await;
        let mut request = listener.receive().await.unwrap();
        let p = request["params"].take();
        assert_eq!((&p["ephemeral"], &p["isolatedDynamicTools"]), (&json!(true), &json!(true)));
        // This session can only edit captions.
        assert_eq!(p["dynamicTools"], json!(agent_tools::editor()));
        assert_eq!(p["dynamicTools"].as_array().unwrap().len(), 1);
        listener
            .send(json!({"id":request["id"],"result":{
                "thread":{"id":"a","ephemeral":true},"isolatedDynamicTools":true,
                "model":"gpt-6.3-astra","modelProvider":"openai","cwd":p["cwd"],
                "sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"never",
                "approvalsReviewer":"user","instructionSources":[]}}))
            .await;
        let p = listener.respond("turn/start", json!({"turn":{"id":"e1"}})).await;
        assert!(p["input"][1]["url"].as_str().unwrap().starts_with("data:audio/wav;base64,"));
        let batch: Value = serde_json::from_str(message(&p)).unwrap();
        assert_eq!(batch["audio_map"].as_array().unwrap().len(), 3);
        let reply = listener
            .call("e1", "transcript_patch", json!({"base_rev":batch["transcript_rev"],"ops":[
                {"op":"correct","turn_id":1,"heard":"salmn","likely":"salmon","reason":"clip","confidence":0.99}
            ]}))
            .await;
        assert_eq!(reply["status"], "ok", "{reply}");
        listener.usage("e1", [700, 0, 20], [700, 0, 20]).await;
        listener.finish("e1", "completed").await;
        while listener.receive().await.is_some() {}
    });
    spin(&f);
    act(&f, cx, |v, w, cx| v.request("memory", w, cx).unwrap());
    f.until(cx, |v| v.pending == 0 && v.streams.is_empty());
    act(&f, cx, |v, w, cx| {
        assert!(v.message.is_empty(), "{}", v.message);
        assert!(v.drive_editor(w, cx), "the audio lane did not start");
    });
    f.until(cx, |v| v.pending == 0);
    act(&f, cx, |v, w, cx| {
        assert!(v.message.is_empty(), "{}", v.message);
        assert!(v.transcript.contains("40 trays of salmon\n"));
        // Heard captions are not sent twice.
        v.meter["ms"] = json!(400_000);
        assert!(!v.drive_editor(w, cx));
        say(v, LATER, 400_000, cx);
        v.request("memory", w, cx).unwrap();
    });
    f.until(cx, |v| v.streams.is_empty());
    let seen = seen.lock().unwrap().clone();
    assert!(!seen.contains("data:audio") && !seen.contains("audio_map"));
    let costs = json!(crate::costs::Report::load(&dir).unwrap());
    let tasks = costs["tasks"].as_array().unwrap();
    let lane = tasks.iter().find(|t| t["mode"] == "corrections").unwrap();
    assert_eq!(
        (&lane["plan_calls"], &lane["input"]),
        (&json!(1), &json!(700))
    );
    act(&f, cx, |v, _, _| v.session.drafts.listener = None);
    drop(agent);
    f.poll(cx);
    f.rt.block_on(async {
        script.await.unwrap();
        audio.await.unwrap();
    });
}

#[gpui_kit::test]
fn agent_resumes_the_thread_of_a_continued_meeting(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, context, .. }, _) = record(cx, AgentAudio::Off);
    let thread = store::CodexThread {
        id: "a".into(),
        cwd: context.path().to_owned(),
        title: "Minuta · Review".into(),
    };
    let mut agent = None;
    act(&f, cx, |v, w, cx| {
        v.session.codex_thread = Some(thread);
        v.begin_session();
        assert!(v.session.codex_thread.is_some());
        v.start_agent(w, cx);
        v.last_analysis.clear();
        agent = v.agent().cloned();
    });
    let agent = agent.unwrap();
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.respond("config/read", json!({"config":{}})).await;
        let mut request = server.receive().await.unwrap();
        assert_eq!(request["method"], "thread/resume");
        let p = request["params"].take();
        assert_eq!(
            (&p["threadId"], &p["approvalPolicy"]),
            (&json!("a"), &json!("never"))
        );
        server
            .send(json!({"id":request["id"],"result":started(&p["cwd"])}))
            .await;
        server
            .respond("mcpServerStatus/list", json!({"data":[],"nextCursor":null}))
            .await;
        // The user may have renamed the thread. No second one is created.
        let p = server.begin("t1").await;
        assert!(
            message(&p).starts_with("### Recording resumed"),
            "{}",
            message(&p)
        );
        server.answer("t1", &update(json!({})), 100).await;
        while server.receive().await.is_some() {}
    });
    spin(&f);
    act(&f, cx, |v, w, cx| {
        v.session.refresh_board = true;
        v.request("memory", w, cx).unwrap()
    });
    f.until(cx, |v| v.pending == 0 && v.streams.is_empty());
    act(&f, cx, |v, _, _| {
        assert!(v.message.is_empty(), "{}", v.message);
        assert!(v.session.retry_analysis_at.is_none());
        v.session.drafts.listener = None;
    });
    drop(agent);
    f.poll(cx);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn agent_is_unavailable_in_private_meetings(cx: &mut gpui_kit::TestAppContext) {
    let f = Fixture::new(cx, true);
    let mut dir = PathBuf::new();
    act(&f, cx, |v, w, cx| {
        v.prefs.account = "personal".into();
        v.session.mode = Some(Mode::Device);
        v.set("final_model", "gpt-6.3-astra", w, cx);
        v.click(A::AstraNotes("agent".into()), w, cx);
        assert!(v.agent_mode(cx));
        dir = store::folder(&v.backend.root, ID).unwrap();
        v.click(A::MeetingMode("private".into()), w, cx);
        assert!(!v.agent_mode(cx));
        v.click(A::AstraNotes("session".into()), w, cx);
        assert_eq!(v.prefs.profiles["personal"]["astra_notes"], "agent");
        v.start_agent(w, cx);
        assert!(v.agent().is_none());
        // A meeting that is private on disk stops even a prepared session.
        v.click(A::MeetingMode("device".into()), w, cx);
        v.start_agent(w, cx);
        let mut meeting = store::read(&dir).unwrap();
        meeting.private_meeting = true;
        store::save(&dir, &meeting).unwrap();
        v.open_agent(w, cx);
    });
    f.until(cx, |v| v.pending == 0);
    act(&f, cx, |v, _, _| {
        assert_eq!(v.message, "Private meeting");
        assert!(v.agent().unwrap().thread().is_none());
    });
}

#[test]
fn agent_settings_stay_compatible() {
    let old: Preferences = serde_json::from_value(json!({"analysis":true})).unwrap();
    assert!(old.agent_context_dir.is_none());
    assert_eq!(old.agent_web_search, WebSearch::Disabled);
    assert_eq!(old.agent_audio, AgentAudio::Ephemeral);
    assert!(old.agent_persist);
    let set: Preferences = serde_json::from_value(
        json!({"agent_context_dir":"D:\\Work","agent_web_search":"live","agent_audio":"off"}),
    )
    .unwrap();
    let saved = json!(set);
    assert_eq!(saved["agent_context_dir"], "D:\\Work");
    assert_eq!(
        (&saved["agent_web_search"], &saved["agent_audio"]),
        (&json!("live"), &json!("off"))
    );
    // A value from a newer build must not reset the remaining settings.
    let newer: Preferences = serde_json::from_value(
        json!({"agent_web_search":"deep","agent_audio":"native","polish":true}),
    )
    .unwrap();
    assert!(newer.polish);
    assert_eq!(newer.agent_web_search, WebSearch::Disabled);
    assert_eq!(newer.agent_audio, AgentAudio::Ephemeral);

    let old = json!({"id":ID,"title":"","language":"en","duration":0,"manual":""});
    let mut meeting: store::Meeting = serde_json::from_value(old).unwrap();
    assert!(meeting.codex_thread().is_none());
    assert!(json!(meeting).get("codex_thread_id").is_none());
    // The ID ends up in a link that Windows opens.
    meeting.codex_thread_id = Some("a\" & calc".into());
    assert!(meeting.codex_thread().is_none());
}

#[gpui_kit::test]
fn audio_edit_during_main_batch_invalidates_note_without_aging_lag(
    cx: &mut gpui_kit::TestAppContext,
) {
    // The lane can finish its last batch after the user picks another mode.
    for mode in [AgentAudio::Ephemeral, AgentAudio::Single] {
        let (Recording { f, dir, .. }, agent) = record(cx, AgentAudio::Ephemeral);
        capture(&dir);
        f.run(cx, |entity,w,cx| {
        entity.update(cx, |v,cx| {
            let before = v.turns.clone();
            let batch = v.delta_batch().unwrap();
            let call = crate::quality::ToolCall {
                thread_id:"audio".into(),turn_id:"t".into(),call_id:"edit".into(),
                namespace:None,tool:"transcript_patch".into(),supported_result_format:None,
                arguments:json!({"base_rev":batch["state"]["transcript_rev"],"ops":[
                    {"op":"correct","turn_id":1,"heard":"salmn","likely":"salmon","reason":"clip","confidence":0.99}
                ]}),
            };
            v.prefs.agent_audio = mode;
            v.sync_editor();
            let reply = v.editor_call(&call,cx);
            assert_eq!(reply["status"],"ok","{reply}");
            assert!(v.transcript.contains("salmon"));
            v.finish_delta(TALK,&before);
            assert!(v.session.drafts.updated_ms.is_none());
            v.meter["ms"] = json!(312_000);
            v.prefs.metrics = true;
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find("analysis-lag").label(),Some("Agent: Caught up"));
    });
        end(&f, cx, agent);
    }
}

#[gpui_kit::test]
fn agent_lag_tracks_accepted_turns_and_separate_audio(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, .. }, agent) = record(cx, AgentAudio::Ephemeral);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            crate::i18n::set_ui_language("en");
            v.prefs.metrics = true;
            v.meter["ms"] = json!(1500);
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all("frontier-analysis-lag").is_empty());
        assert!(w.find_all("frontier-audio-lag").is_empty());
        entity.update(cx, |v, cx| {
            v.meter["ms"] = json!(36_000);
            v.delta_batch().unwrap();
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(
            w.find("frontier-analysis-lag").label(),
            Some("Agent · 35s behind · 3 turns")
        );
        assert_eq!(
            w.find("frontier-audio-lag").label(),
            Some("Audio · 35s behind")
        );
        let order = [
            "rail/HideTranscript",
            "rail/HideHints",
            "rail/HideNotes",
            "rail/Toggle(Metrics)",
            "rail/Panel(Ask)",
        ]
        .map(|id| w.find(id).bounds().top());
        assert!(order.windows(2).all(|p| p[0] < p[1]), "{order:?}");
        assert_eq!(w.find("analysis-lag").label(), Some("Agent: 35s · 3t"));
        assert_eq!(w.find("audio-lag").label(), Some("Audio: 35s"));
        entity.update(cx, |v, cx| {
            v.finish_delta(&v.transcript.clone(), &v.turns.clone());
            v.meter["ms"] = json!(76_000);
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all("frontier-analysis-lag").is_empty());
        assert_eq!(w.find("analysis-lag").label(), Some("Agent: Caught up"));
        assert_eq!(w.find("audio-lag").label(), Some("Audio: 1m 15s"));
        entity.update(cx, |v, cx| {
            v.session
                .drafts
                .agent
                .as_mut()
                .unwrap()
                .editor
                .as_mut()
                .unwrap()
                .seen
                .extend([1, 2, 3]);
            crate::i18n::set_ui_language("pl");
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find("analysis-lag").label(), Some("Agent: Nadąża"));
        assert!(w.find_all("frontier-audio-lag").is_empty());
        assert_eq!(w.find("audio-lag").label(), Some("Audio: Nadąża"));
        entity.update(cx, |v, cx| {
            v.session.drafts.covered.remove(&2);
            v.session
                .drafts
                .agent
                .as_mut()
                .unwrap()
                .editor
                .as_mut()
                .unwrap()
                .seen
                .remove(&1);
            v.prefs.metrics = false;
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(
            w.find("frontier-analysis-lag").label(),
            Some("Agent · 1m 11s w tyle · 1 wyp.")
        );
        assert_eq!(
            w.find("frontier-audio-lag").label(),
            Some("Audio · 1m 15s w tyle")
        );
        let lanes = &entity.read(cx).session.lanes;
        assert_eq!(lanes[0].frontier.unwrap().0, 1);
        assert_eq!(lanes[1].frontier.unwrap().0, 0);
        // A stopped audio session has no lag to report.
        entity.update(cx, |v, cx| {
            let agent = v.session.drafts.agent.as_mut().unwrap();
            agent.editor.as_mut().unwrap().off = true;
            v.prefs.metrics = true;
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all("audio-lag").is_empty());
        crate::i18n::set_ui_language("en");
    });
    end(&f, cx, agent);
}

#[test]
fn agent_update_schema_is_strict_and_matches_the_engine() {
    fn strict(schema: &Value) {
        if schema["type"] == "object" {
            assert_eq!(schema["additionalProperties"], false, "{schema}");
            let mut fields = schema["properties"]
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>();
            let mut required = schema["required"]
                .as_array()
                .unwrap()
                .iter()
                .collect::<Vec<_>>();
            fields.sort();
            required.sort_by_key(|v| v.as_str());
            assert!(
                fields.iter().zip(&required).all(|(a, b)| *b == *a),
                "{schema}"
            );
            assert_eq!(fields.len(), required.len(), "{schema}");
        }
        match schema {
            Value::Object(o) => o.values().for_each(strict),
            Value::Array(a) => a.iter().for_each(strict),
            _ => {}
        }
    }
    let schema = agent_tools::update();
    strict(&schema);
    let ops = &schema["properties"]["hint_ops"]["items"]["anyOf"];
    assert_eq!(
        ops[0]["properties"]["source_turn_ids"]["items"]["type"],
        "integer"
    );
    assert!(ops[1]["properties"].get("source_turn_ids").is_none());
    let editor = json!(agent_tools::editor());
    assert_eq!(
        editor[0]["inputSchema"]["properties"]["ops"]["items"]["properties"]["spelling_only"]["type"],
        "boolean"
    );
    let order = schema["properties"]
        .as_object()
        .unwrap()
        .keys()
        .collect::<Vec<_>>();
    assert_eq!(&order[..3], &["board_ops", "hint_ops", "note_ops"]);
    assert_eq!(json!(order), schema["required"]);
    // Every advertised operation is one the tools describe.
    let tools = json!(agent_tools::functions());
    for (field, tool) in [
        ("board_ops", 1),
        ("note_ops", 2),
        ("transcript_ops", 3),
        ("hint_ops", 4),
    ] {
        let known =
            &tools[tool]["inputSchema"]["properties"]["ops"]["items"]["properties"]["op"]["enum"];
        let offered = schema["properties"][field]["items"]["anyOf"]
            .as_array()
            .unwrap()
            .iter()
            .map(|op| op["properties"]["op"]["enum"][0].clone())
            .collect::<Vec<_>>();
        assert_eq!(json!(offered), *known, "{field}");
    }
}

#[test]
fn agent_instructions_come_from_the_repository() {
    let repo = tempfile::tempdir().unwrap();
    let inner = repo.path().join("feedback/ada");
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(repo.path().join("AGENTS.md"), "root").unwrap();
    std::fs::write(inner.join("AGENTS.md"), "inner").unwrap();
    // Without a repository Codex reads the chosen folder only.
    assert_eq!(instructions(&inner), [inner.join("AGENTS.md")]);
    std::fs::create_dir(repo.path().join(".git")).unwrap();
    assert_eq!(
        instructions(&inner),
        [repo.path().join("AGENTS.md"), inner.join("AGENTS.md")]
    );
}

#[gpui_kit::test]
fn agent_controls_work_in_both_languages(cx: &mut gpui_kit::TestAppContext) {
    let context = tempfile::tempdir().unwrap();
    std::fs::write(context.path().join("AGENTS.md"), "Rubric").unwrap();
    let f = Fixture::new(cx, true);
    act(&f, cx, |v, w, cx| {
        v.prefs.account = "personal".into();
        v.session.mode = Some(Mode::Device);
        v.set("final_model", "gpt-6.3-astra", w, cx);
        v.click(A::AstraNotes("agent".into()), w, cx);
        v.set_context_dir(Some(context.path().to_owned()), w, cx)
            .unwrap();
        v.click(A::AgentSearch("cached".into()), w, cx);
        v.click(A::AgentAudio("off".into()), w, cx);
        v.ui.show(Page::Models);
        v.session.codex_thread = Some(store::CodexThread {
            id: "0199-abc".into(),
            cwd: context.path().to_owned(),
            title: "Minuta · Review".into(),
        });
    });
    f.until(cx, |v| v.pending == 0);
    for _ in 0..2 {
        f.run(cx, |entity, w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find("agent-folder").label(),
                Some(&*context.path().display().to_string())
            );
            let sources = w.find("agent-sources").label().unwrap().to_owned();
            assert_eq!(sources, "✓ AGENTS.md");
            assert!(
                w.find("codex-thread")
                    .label()
                    .unwrap()
                    .ends_with("0199-abc")
            );
            w.click("CopyThread", cx);
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some("0199-abc")
            );
            entity.update(cx, |v, cx| {
                v.click(A::Toggle(crate::desktop::Flag::Ui), w, cx)
            });
        });
    }
    // Every line a user sees has a Polish version.
    act(&f, cx, |v, _, _| {
        crate::i18n::set_ui_language("pl");
        for line in [
            "Context folder",
            "Web search",
            "Fast mode",
            "Live audio & resegment",
            "Keep in Codex Desktop",
            "Temporary session. Nothing saved in Codex Desktop.",
            "Saved in Codex Desktop (~/.codex).",
            "One session hears speech and voice commands and updates everything. Codex Desktop keeps the clips.",
            "One session hears speech and voice commands and updates everything. Nothing saved in Codex Desktop.",
            "2-lane audio",
            "1-session audio",
            "Read-only access can extend beyond this folder.",
            "Assistant",
            "After Stop",
            "Delta updates + resegment",
            "Open in Codex",
            "Skip this update",
            "Stop answer",
            "Questions after Stop · fallback model",
            "Read-only. Web queries use meeting content.",
        ] {
            assert_ne!(t(line), line);
        }
        crate::i18n::set_ui_language("en");
        let (saved, error) = Preferences::recover(&v.backend.root);
        assert!(error.is_empty());
        assert_eq!(saved.agent_web_search, WebSearch::Cached);
        assert_eq!(saved.agent_audio, AgentAudio::Off);
        assert_eq!(saved.agent_context_dir.as_deref(), Some(context.path()));
    });
    // An unrelated recording cannot reconfigure the next agent.
    act(&f, cx, |v, w, cx| {
        v.recording = true;
        v.click(A::AgentSearch("live".into()), w, cx);
        v.click(A::AgentFolderClear, w, cx);
        assert_eq!(v.prefs.agent_web_search, WebSearch::Cached);
        assert!(v.prefs.agent_context_dir.is_some());
        v.recording = false;
        v.click(A::AgentFolderClear, w, cx);
        assert!(v.prefs.agent_context_dir.is_none());
        v.prefs.agent_context_dir = Some(context.path().join("gone"));
        assert!(v.check_agent().unwrap_err().contains("gone"));
    });
}

/// The usage recorded for one kind of request.
fn task(dir: &Path, mode: &str) -> Value {
    let costs = json!(crate::costs::Report::load(dir).unwrap());
    let tasks = costs["tasks"].as_array().unwrap();
    let found = tasks.iter().find(|t| t["mode"] == mode);
    found.unwrap_or_else(|| panic!("{costs}")).clone()
}

fn complete_note() -> Value {
    json!([
        {"op":"set_tldr","markdown":"40 trays."},
        {"op":"upsert_section","layer":"note","section_id":"order","heading":"Order","markdown":"Salmon ordered.","after_section_id":null},
        {"op":"upsert_section","layer":"details","section_id":"order","heading":"Evidence","markdown":"00:01 · Ada confirmed the quantity.","after_section_id":null}
    ])
}

fn note(text: &str) -> Value {
    json!([{"op":"set_tldr","markdown":text}])
}

/// Every kind of change one update can make.
fn everything() -> Value {
    json!({
        "board_ops":[{"op":"create_topic","title":"Party food","summary":null,"ref":null}],
        "hint_ops":[{"op":"show","kind":"suggest","text":"Confirm the time","why":"Open","intent":"time","source_turn_ids":[],
            "topic_id":null,"subject":"Delivery","requested":true,"request_turn_id":null,"qa":null,
            "importance":null,"merge_targets":null}],
        "note_ops":note("The salmon is ordered."),
        "transcript_ops":[{"op":"correct","turn_id":1,"heard":"salmn","likely":"salmon","reason":"glossary",
            "confidence":0.99,"vocabulary":null}]
    })
}

fn untouched(v: &Desktop) {
    assert!(v.topics.topics.is_empty());
    assert!(v.hints.iter().all(|h| h.hidden));
    assert!(v.transcript.contains("salmn"));
    assert!(v.session.drafts.ready.is_none());
    let engine = &v.session.drafts.delta.as_ref().unwrap().engine;
    assert!(engine.note.is_empty());
}

/// Send a request for the captions on screen, without a hint.
fn update_now(f: &Fixture, cx: &mut gpui_kit::TestAppContext) {
    act(f, cx, |v, w, cx| {
        v.session.hint_due = None;
        v.session.urgent = false;
        v.request("memory", w, cx).unwrap();
    });
}

fn idle(v: &Desktop) -> bool {
    v.pending == 0 && v.streams.is_empty()
}

fn end(f: &Fixture, cx: &mut gpui_kit::TestAppContext, agent: Agent) {
    act(f, cx, |v, _, _| v.session.drafts.listener = None);
    drop(agent);
    f.poll(cx);
}

impl Peer {
    async fn delta(&mut self, turn: &str, item: &str, chunk: &str) {
        self.send(json!({"method":"item/agentMessage/delta","params":{
            "threadId":"a","turnId":turn,"itemId":item,"delta":chunk
        }}))
        .await;
    }

    async fn stream_cards(&mut self, turn: &str, fields: &Value) {
        let prefix =
            json!({"board_ops":fields["board_ops"],"hint_ops":fields["hint_ops"]}).to_string();
        let prefix = prefix.strip_suffix('}').unwrap();
        self.item(
            "started",
            turn,
            json!({"type":"agentMessage","id":"comment","phase":"commentary"}),
        )
        .await;
        self.delta(turn, "comment", prefix).await;
        self.item(
            "started",
            turn,
            json!({"type":"agentMessage","id":"final","phase":"final_answer"}),
        )
        .await;
        self.delta("earlier", "final", "garbage").await;
        self.delta(turn, "other", "garbage").await;
        // Split an escaped string, nested arrays, and the closing bracket.
        for ch in prefix.chars() {
            self.delta(turn, "final", &ch.to_string()).await;
        }
    }
}

#[gpui_kit::test]
fn streamed_agent_cards_reconcile_with_the_final_update(cx: &mut gpui_kit::TestAppContext) {
    for case in [
        "accept", "dismiss", "invalid", "changed", "stop", "reject", "skip", "pin", "stale",
        "multiple",
    ] {
        let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
        let mut server = attach(&f, &agent, context.path());
        let (release, wait) = tokio::sync::oneshot::channel();
        let script=f.rt.spawn(async move {
            server.persist().await;
            let p=server.begin("live").await;
            assert_eq!(state(&p)["guidance"]["live_hints"],true);
            let mut fields=everything();
            fields["board_ops"][0]["ref"]=json!("new");
            fields["hint_ops"][0]["topic_id"]=json!("new");
            fields["hint_ops"][0]["why"]=json!("Check \"Friday\" ] before łąka [");
            fields["transcript_ops"]=json!([]);
            fields["command_ops"]=json!([{"op":"dismiss_hints"},{"op":"add_task","text":"Unsolicited"}]);
            if case=="accept" {
                for i in 1..6 {
                    fields["board_ops"].as_array_mut().unwrap().push(json!({"op":"create_topic","title":format!("Order {i}"),"ref":null,"summary":null}));
                }
                fields["note_ops"]=complete_note();
                fields["note_ops"].as_array_mut().unwrap().extend([
                    json!({"op":"set_title","title":"Lunch"}),
                    json!({"op":"upsert_section","layer":"note","section_id":"van","heading":"Van","markdown":"Confirm delivery.","after_section_id":null})
                ]);
            }
            if case=="multiple" {
                let mut second=fields["hint_ops"][0].clone();
                second["text"]=json!("Ask about delivery");
                second["intent"]=json!("delivery");
                fields["hint_ops"].as_array_mut().unwrap().push(second);
            }
            server.stream_cards("live",&fields).await;
            wait.await.unwrap();
            match case {
                "invalid"=>fields["summary_line"]=json!(42),
                "changed"=>fields["hint_ops"]=json!([]),
                "skip"=>{server.respond("turn/interrupt",json!({})).await;},
                "reject"=>fields["hint_ops"][0]["topic_id"]=json!("missing"),
                _=>(),
            }
            server.answer("live",&update(fields),100).await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        act(&f, cx, |v, w, cx| {
            v.session.hint_requested = true;
            v.request("memory", w, cx).unwrap();
        });
        f.until(cx, |v| v.hints.iter().any(|h| !h.hidden));
        let mut id = 0;
        act(&f, cx, |v, w, cx| {
            assert!(agent.running());
            assert!(v.topics.topics.is_empty());
            assert!(
                v.session
                    .drafts
                    .delta
                    .as_ref()
                    .unwrap()
                    .engine
                    .note
                    .is_empty()
            );
            let count = if case == "multiple" { 2 } else { 1 };
            assert_eq!(v.hints.len(), count);
            id = v.hints[0].hint_id;
            assert!(v.hints[0].record.is_none());
            assert!(v.hints[0].topic.is_empty());
            assert_eq!(v.session.hint_run.as_ref().unwrap().timing.previewed, count);
            match case {
                "stale" => v.session.revision += 1,
                "pin" => v.change_hint(0, true, cx).unwrap(),
                "dismiss" => v.change_hint(0, false, cx).unwrap(),
                "stop" => v.recording = false,
                "skip" => v.click(A::SkipTurn, w, cx),
                _ => (),
            }
        });
        release.send(()).unwrap();
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert_eq!(v.action_count(), 0);
            let visible = v.hints.iter().filter(|h| !h.hidden).count();
            let expected = match case {
                "accept" | "pin" => 1,
                "multiple" => 2,
                _ => 0,
            };
            assert_eq!(visible, expected, "{case}");
            if case == "multiple" {
                assert_eq!(v.hints.len(), 2);
                assert!(v.hints.iter().all(|h| h.record.is_some()));
            }
            if case == "pin" {
                assert!(v.hints[0].pinned);
            }
            if case == "accept" {
                assert_eq!(v.hints.len(), 1);
                assert_eq!(v.hints[0].hint_id, id);
                assert!(v.hints[0].record.is_some());
                assert_eq!(v.hints[0].topic, "item-1");
                assert_eq!(v.topics.topics.len(), 6);
                let note = &v.session.drafts.delta.as_ref().unwrap().engine.note;
                assert_eq!(note.title(), "Lunch");
                assert!(note.summary().contains("Confirm delivery."));
            }
            if matches!(case, "skip" | "invalid") {
                untouched(v);
            }
            if case != "dismiss" && expected == 0 {
                assert!(
                    crate::desktop::opportunities::history(&v.topics).is_empty(),
                    "{case}"
                );
            }
        });
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn agent_time_to_first_card_with_and_without_deltas(cx: &mut gpui_kit::TestAppContext) {
    for streaming in [false, true] {
        let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Ephemeral);
        let mut server = attach(&f, &agent, context.path());
        let (corrected, wait) = tokio::sync::oneshot::channel();
        let (seen, preview) = tokio::sync::oneshot::channel();
        let script = f.rt.spawn(async move {
            server.persist().await;
            let p = server.begin("t1").await;
            assert_eq!(capabilities(&p)["audio"], "separate");
            wait.await.unwrap();
            let mut fields = everything();
            fields["note_ops"] = complete_note();
            let start = std::time::Instant::now();
            let prefix =
                json!({"board_ops":fields["board_ops"],"hint_ops":fields["hint_ops"]}).to_string();
            server
                .item(
                    "started",
                    "t1",
                    json!({"type":"agentMessage","phase":"final_answer","id":"msg"}),
                )
                .await;
            if streaming {
                server
                    .delta("t1", "msg", prefix.strip_suffix('}').unwrap())
                    .await;
            }
            // Simulate the remaining note and summary generation.
            tokio::time::sleep(Duration::from_millis(500)).await;
            if streaming {
                preview.await.unwrap();
            }
            server.answer("t1", &update(fields), 100).await;
            let elapsed = start.elapsed();
            assert!(server.receive().await.is_none());
            elapsed
        });
        spin(&f);
        let start = std::time::Instant::now();
        update_hint(&f, cx);
        f.until(cx, |_| agent.running());
        act(&f, cx, |v, _, cx| hear_salmon(v, cx));
        corrected.send(()).unwrap();
        f.until(cx, |v| idle(v) || v.hints.iter().any(|h| !h.hidden));
        let first = start.elapsed();
        if streaming {
            act(&f, cx, |v, _, _| {
                assert!(agent.running());
                assert!(v.hints[0].record.is_none());
            });
            seen.send(()).unwrap();
        }
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert_eq!(v.hints.len(), 1);
            assert!(v.hints[0].record.is_some());
            assert!(!v.hints[0].hidden);
            assert!(v.transcript.contains("salmon"));
        });
        end(&f, cx, agent);
        let tail = f.rt.block_on(script).unwrap();
        eprintln!(
            "Synthetic parallel correction, deltas={streaming}, request to visible={first:?}, server tail={tail:?}"
        );
    }
}

#[gpui_kit::test]
fn agent_note_cadence_uses_recording_time_and_explicit_refresh(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        for (i, due) in [true, false, true, false, true].into_iter().enumerate() {
            let turn = format!("t{i}");
            let p = server.begin(&turn).await;
            assert_eq!(state(&p)["note_due"], due, "{i}");
            let ops = if due { complete_note() } else { json!([]) };
            server
                .answer(
                    &turn,
                    &update(json!({"note_ops":ops})),
                    100 + i as u64 * 100,
                )
                .await;
        }
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, _, _| v.meter["ms"] = json!(20_000));
    update_now(&f, cx);
    f.until(cx, idle);
    for (i, ms) in [69_999, 70_000, 74_000, 75_000].into_iter().enumerate() {
        act(&f, cx, |v, _, cx| {
            say(v, &format!("[01:00] Ada · Order {i}"), ms, cx);
            v.session.refresh_board = i == 3;
        });
        update_now(&f, cx);
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert_eq!(
                v.session.drafts.updated_ms,
                Some([20_000, 70_000, 70_000, 75_000][i])
            );
        });
    }
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

/// The server can finish a turn before or in spite of the interrupt.
#[gpui_kit::test]
fn agent_skip_discards_a_reply_that_still_completes(cx: &mut gpui_kit::TestAppContext) {
    for refused in [false, true] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
        let mut server = attach(&f, &agent, context.path());
        let script = f.rt.spawn(async move {
            server.persist().await;
            server.begin("t1").await;
            server
                .item("started", "t1", json!({"type":"commandExecution"}))
                .await;
            let request = server.receive().await.unwrap();
            assert_eq!(request["method"], "turn/interrupt");
            let answer = if refused {
                json!({"id":request["id"],"error":{"code":-32600,"message":"no active turn"}})
            } else {
                json!({"id":request["id"],"result":{}})
            };
            server.send(answer).await;
            server.answer("t1", &update(everything()), 100).await;

            // The user can still get these captions covered.
            let p = server.begin("t2").await;
            assert!(
                message(&p).starts_with("### Still to cover"),
                "{}",
                message(&p)
            );
            assert!(message(&p).contains("40 trays of salmn"));
            server.answer("t2", &update(everything()), 200).await;
            while server.receive().await.is_some() {}
        });
        spin(&f);
        update_now(&f, cx);
        f.until(cx, |v| {
            v.agent()
                .unwrap()
                .activity()
                .is_some_and(|(kind, _)| kind == crate::quality::Activity::Reading)
        });
        act(&f, cx, |v, w, cx| {
            v.click(A::SkipTurn, w, cx);
            // The discarded reply cannot answer a request made now.
            assert!(v.agent().unwrap().running());
        });
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert!(v.message.is_empty(), "{}", v.message);
            untouched(v);
        });
        let spent = task(&dir, "memory");
        assert_eq!((&spent["calls"], &spent["input"]), (&json!(1), &json!(100)));

        act(&f, cx, |v, _, cx| say(v, LATER, 40_000, cx));
        update_now(&f, cx);
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert_eq!(v.topics.topics.len(), 1);
            assert!(v.transcript.contains("40 trays of salmon\n"));
        });
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn agent_applies_nothing_from_a_reply_outside_the_schema(cx: &mut gpui_kit::TestAppContext) {
    let mut missing: Value = serde_json::from_str(&update(everything())).unwrap();
    missing.as_object_mut().unwrap().remove("hint_ops");
    let changed = |edit: &dyn Fn(&mut Value)| {
        let mut all: Value = serde_json::from_str(&update(everything())).unwrap();
        edit(&mut all);
        all.to_string()
    };
    let replies = vec![
        "Noted.".to_owned(),
        "null".into(),
        "{}".into(),
        "[]".into(),
        missing.to_string(),
        changed(&|all| all["note_ops"] = json!({"op":"set_tldr"})),
        changed(&|all| all["summary_line"] = json!(1)),
        changed(&|all| all["command_ops"] = json!([{"op":"unknown"}])),
        changed(&|all| all["memory_ops"] = json!([])),
        // One malformed operation makes the whole reply unreliable.
        changed(&|all| all["board_ops"][0]["owner"] = json!("Ada")),
        changed(&|all| all["board_ops"][0]["op"] = json!("delete_topic")),
        changed(&|all| all["transcript_ops"][0]["turn_id"] = json!("1")),
        changed(&|all| {
            all["hint_ops"][0]
                .as_object_mut()
                .unwrap()
                .remove("source_turn_ids");
        }),
    ];
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let bad = replies.clone();
    let script = f.rt.spawn(async move {
        server.persist().await;
        for (i, reply) in bad.iter().enumerate() {
            let turn = format!("t{i}");
            let p = server.begin(&turn).await;
            if i > 0 {
                let text = message(&p);
                assert!(text.starts_with("### Previous reply"), "{text}");
                assert!(text.contains("### Still to cover"), "{text}");
                assert!(text.contains("40 trays of salmn"), "{text}");
                assert_eq!(state(&p)["captions"].as_array().unwrap().len(), 3);
            }
            server.answer(&turn, reply, 100 * (i as u64 + 1)).await;
        }
        server.begin("good").await;
        server.answer("good", &update(everything()), 5_000).await;
        let p = server.begin("next").await;
        // The accepted update covered everything before.
        assert_eq!(
            message(&p),
            "### Live transcript 00:14\n[00:14] Ben · The van arrives at noon\n"
        );
        server
            .answer("next", &update(json!({"transcript_ops":[]})), 5_100)
            .await;
        while server.receive().await.is_some() {}
    });
    spin(&f);
    for (i, reply) in replies.iter().enumerate() {
        update_now(&f, cx);
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            untouched(v);
            assert!(v.last_analysis.is_empty(), "{reply} covered the captions");
            // A few automatic retries, then the user hears about it.
            assert_eq!(v.session.retry_analysis_at.is_some(), i < 2, "{reply}");
            assert_eq!(v.message == "Astra returned an unusable update.", i >= 2);
        });
        assert_eq!(task(&dir, "memory")["calls"], i + 1);
    }
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| {
        assert_eq!(v.topics.topics.len(), 1);
        say(v, LATER, 40_000, cx);
    });
    update_now(&f, cx);
    f.until(cx, idle);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn agent_text_thread_cannot_edit_captions_next_to_the_audio_lane(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Ephemeral);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("t1").await;
        server.answer("t1", &update(everything()), 100).await;
        while server.receive().await.is_some() {}
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, _, _| {
        assert_eq!(v.transcript, TALK);
        assert!(v.session.drafts.working().is_some());
        assert_eq!(v.topics.topics.len(), 1);
    });
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

/// The board cursor passes the captions of a skipped turn. The thread must not.
#[gpui_kit::test]
fn agent_skipped_captions_return_with_the_next_speech(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("t1").await;
        server.item("started", "t1", json!({"type":"commandExecution"})).await;
        server.respond("turn/interrupt", json!({})).await;
        server.finish("t1", "interrupted").await;
        let p = server.begin("t2").await;
        let text = message(&p);
        let (late, new) = text.split_once("### Live transcript 00:14\n").unwrap();
        assert!(late.starts_with("### Still to cover"), "{text}");
        assert!(late.contains("[00:01] Ada · We ordered 40 trays of salmn\n"), "{text}");
        assert!(late.contains("[00:09] Ada · Ben brings the rice on Friday\n"), "{text}");
        assert_eq!(new, "[00:14] Ben · The van arrives at noon\n");
        // Each caption can be cited again.
        let ids = state(&p)["captions"].as_array().unwrap().iter().map(|c| c[0].clone()).collect::<Vec<_>>();
        assert_eq!(json!(ids), json!([1, 2, 3, 4]));
        let fact = json!([
            {"op":"create_topic","title":"Party food","summary":null,"ref":"new-1"},
            {"op":"add_fact","topic_id":"new-1","kind":"decision","text":"40 trays ordered","turn_id":1,
                "quote":"40 trays of salmn","replaces_entry_id":null,"owner":null,"deadline":null}
        ]);
        server.answer("t2", &update(json!({"board_ops":fact,"note_ops":complete_note(),"transcript_ops":[]})), 200).await;
        // Everything is covered, so Stop asks for no further update.
        server.respond("thread/name/set", json!({})).await;
        server.handover().await;
        server.respond("thread/settings/update", json!({})).await;
        while server.receive().await.is_some() {}
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, |v| {
        v.agent()
            .unwrap()
            .activity()
            .is_some_and(|(kind, _)| kind == crate::quality::Activity::Reading)
    });
    act(&f, cx, |v, w, cx| v.click(A::SkipTurn, w, cx));
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| say(v, LATER, 40_000, cx));
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, _, _| {
        assert_eq!(v.topics.topics[0].related.len(), 1);
        let ready = v.session.drafts.ready.as_ref().unwrap();
        assert!(ready.speech.contains("40 trays") && ready.speech.contains("van"));
    });
    stop(&f, cx);
    f.rt.block_on(script).unwrap();
    assert!(
        std::fs::read_to_string(dir.join("summary.md"))
            .unwrap()
            .contains("40 trays.")
    );
}

/// What the audio lane does to a caption, without its session.
fn hear_salmon(v: &mut Desktop, cx: &mut gpui_kit::Context<Desktop>) {
    correct_caption(v, cx, 1, "salmn", "salmon", true);
}

fn correct_caption(
    v: &mut Desktop,
    cx: &mut gpui_kit::Context<Desktop>,
    id: u64,
    heard: &str,
    likely: &str,
    spelling: bool,
) {
    let rev = v.transcript_revision().unwrap();
    let mut op = json!({"op":"correct","turn_id":id,"heard":heard,"likely":likely,"reason":"clip","confidence":0.99});
    if spelling {
        op["spelling_only"] = json!(true);
    }
    let reply = v.editor_call(
        &crate::quality::ToolCall {
            thread_id: "lane".into(),
            turn_id: format!("edit-{rev}"),
            call_id: "c1".into(),
            namespace: None,
            tool: "transcript_patch".into(),
            arguments: json!({"base_rev":rev,"ops":[op]}),
            supported_result_format: None,
        },
        cx,
    );
    assert_eq!(reply["status"], "ok", "{reply}");
}

#[gpui_kit::test]
fn replacement_steer_only_adds_new_speech_and_leaves_edits_for_the_next_batch(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (Recording { f, context, .. }, agent) = record_with_persistence(cx, AgentAudio::Off, false);
    let mut old = attach(&f, &agent, context.path());
    let (client, stream) = duplex(1 << 20);
    let mut next = peer(stream);
    let script = f.rt.spawn(async move {
        old.temporary_or_resume(false).await;
        old.begin("first").await;
        old.answer("first", &update(json!({})), 100).await;
        assert!(old.receive().await.is_none());
        next.temporary_or_resume(false).await;
        let p = next.begin("seed").await;
        assert!(message(&p).contains("40 trays of salmn"));
        next.answer("seed", &update(json!({})), 100).await;
        next.begin("live").await;
        let request = next.receive().await.unwrap();
        assert_eq!(request["method"], "turn/steer");
        let p = &request["params"];
        assert!(message(p).contains("The van arrives at noon"));
        assert_eq!(
            state(p)["captions"],
            json!([[5, "00:13"], [6, "00:14"]]),
            "{}",
            message(p)
        );
        next.send(json!({"id":request["id"],"result":{"turnId":"live"}}))
            .await;
        next.answer("live", &update(json!({})), 200).await;
        let p = next.begin("corrected").await;
        assert!(message(&p).contains("### Corrected captions"));
        assert!(message(&p).contains("40 trays of salmon"));
        assert!(!message(&p).contains("van arrives"));
        next.answer("corrected", &update(json!({})), 300).await;
        assert!(next.receive().await.is_none());
    });
    spin(&f);
    f.rt.block_on(agent.replace_on_reconnect(client));
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        v.click(A::AgentSearch("live".into()), w, cx)
    });
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| {
        say(v, "[00:12] Ada · Order confirmed", 40_000, cx)
    });
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| {
        say(v, "[00:13] Ben · Who drives?", 40_000, cx)
    });
    update_now(&f, cx);
    f.until(cx, |_| agent.running());
    act(&f, cx, |v, w, cx| {
        hear_salmon(v, cx);
        say(v, LATER, 40_000, cx);
        v.click(A::Hint, w, cx);
        v.preempt_agent(w, cx);
    });
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| {
        say(v, "[00:20] Ada · Thanks", 60_000, cx)
    });
    update_now(&f, cx);
    f.until(cx, idle);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn agent_steering_never_hides_a_correction_made_meanwhile(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Ephemeral);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        let p = server.begin("t1").await;
        assert!(message(&p).contains("40 trays of salmn"));
        server
            .item("started", "t1", json!({"type":"commandExecution"}))
            .await;
        let mut request = server.receive().await.unwrap();
        assert_eq!(request["method"], "turn/steer");
        let p = request["params"].take();
        assert!(!message(&p).contains("40 trays"), "{}", message(&p));
        // The steered context replaces the first one and keeps its captions.
        let captions = state(&p)["captions"].clone();
        assert_eq!(
            captions,
            json!([[1, "00:01"], [2, "00:05"], [3, "00:09"], [4, "00:14"]])
        );
        server
            .send(json!({"id":request["id"],"result":{"turnId":"t1"}}))
            .await;
        server
            .answer(
                "t1",
                &update(json!({"note_ops":note("40 trays of salmn.")})),
                100,
            )
            .await;
        let p = server.begin("t2").await;
        let text = message(&p);
        assert!(text.starts_with("### Corrected captions"), "{text}");
        assert!(
            text.contains("[00:01] Ada · We ordered 40 trays of salmon\n"),
            "{text}"
        );
        // The steered caption and the unchanged ones are covered.
        assert!(!text.contains("van") && !text.contains("rice"), "{text}");
        assert!(
            text.ends_with("### Live transcript 00:20\n[00:20] Ada · Good\n"),
            "{text}"
        );
        server
            .answer(
                "t2",
                &update(json!({"note_ops":note("40 trays of salmon.")})),
                200,
            )
            .await;
        let p = server.begin("t3").await;
        assert!(
            !message(&p).contains("Corrected captions"),
            "{}",
            message(&p)
        );
        server.answer("t3", &update(json!({})), 300).await;
        while server.receive().await.is_some() {}
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, |v| {
        v.agent()
            .unwrap()
            .activity()
            .is_some_and(|(kind, _)| kind == crate::quality::Activity::Reading)
    });
    act(&f, cx, |v, w, cx| {
        hear_salmon(v, cx);
        say(v, LATER, 40_000, cx);
        v.session.urgent = false;
        v.click(A::Hint, w, cx);
        v.preempt_agent(w, cx);
    });
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| {
        assert!(v.message.is_empty(), "{}", v.message);
        // The note doesn't know the corrected word, so it is not current.
        assert!(v.session.drafts.ready.is_none());
        say(v, "[00:20] Ada · Good", 60_000, cx);
    });
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| {
        let ready = v.session.drafts.ready.as_ref().unwrap();
        assert!(ready.speech.contains("salmon"));
        say(v, "[00:30] Ada · Bye", 70_000, cx);
    });
    update_now(&f, cx);
    f.until(cx, idle);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

/// Connect the audio lane to a script and answer its checks.
fn attach_lane(f: &Fixture, agent: &Agent) -> Peer {
    let (client, stream) = duplex(1 << 22);
    let (reader, writer) = split(client);
    let lane = agent.editor().unwrap().clone();
    f.rt.spawn(async move {
        if let Err(error) = lane.attach(reader, writer).await {
            panic!("{}", error.message());
        }
    });
    peer(stream)
}

impl Peer {
    async fn isolate(&mut self) -> Value {
        self.respond(
            "account/read",
            json!({"account":{"type":"chatgpt","email":"a@example.com"}}),
        )
        .await;
        let mut request = self.receive().await.unwrap();
        assert_eq!(request["method"], "thread/start");
        let p = request["params"].take();
        self.send(json!({"id":request["id"],"result":{
            "thread":{"id":"a","ephemeral":true},"isolatedDynamicTools":true,
            "model":"gpt-6.3-astra","modelProvider":"openai","cwd":p["cwd"],
            "sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"never",
            "approvalsReviewer":"user","instructionSources":[]}}))
            .await;
        p
    }
}

#[gpui_kit::test]
fn agent_stop_revokes_an_audio_lane_that_takes_too_long(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
    capture(&dir);
    let mut server = attach(&f, &agent, context.path());
    let settled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done = settled.clone();
    let script = f.rt.spawn(async move {
        server.persist().await;
        let p = server.begin("t1").await;
        // The final update starts from captions that can no longer change.
        assert!(done.load(std::sync::atomic::Ordering::SeqCst));
        assert!(message(&p).contains("40 trays of salmn"), "{}", message(&p));
        server
            .answer("t1", &update(json!({"note_ops":complete_note()})), 100)
            .await;
        server.respond("thread/name/set", json!({})).await;
        server.handover().await;
        server.respond("thread/settings/update", json!({})).await;
        while server.receive().await.is_some() {}
    });
    let mut lane = attach_lane(&f, &agent);
    let running = Arc::new(tokio::sync::Notify::new());
    let ready = running.clone();
    let audio = f.rt.spawn(async move {
        lane.isolate().await;
        let p = lane.respond("turn/start", json!({"turn":{"id":"e1"}})).await;
        let batch: Value = serde_json::from_str(message(&p)).unwrap();
        lane.send(json!({"method":"turn/started","params":{"threadId":"a","turn":{"id":"e1"}}}))
            .await;
        ready.notify_one();
        let stop = lane.receive().await.unwrap();
        assert_eq!(stop["method"], "turn/interrupt");
        // A correction that was already on its way arrives too late.
        let id = lane
            .request("e1", "transcript_patch", json!({"base_rev":batch["transcript_rev"],"ops":[
                {"op":"correct","turn_id":1,"heard":"salmn","likely":"salmon","reason":"clip","confidence":0.99}
            ]}))
            .await;
        let reply = lane.receive().await.unwrap();
        assert_eq!(reply["id"], id.as_str());
        assert_ne!(reply["result"]["success"], true, "{reply}");
        lane.send(json!({"id":stop["id"],"result":{}})).await;
        lane.usage("e1", [700, 0, 20], [700, 0, 20]).await;
        settled.store(true, std::sync::atomic::Ordering::SeqCst);
        lane.finish("e1", "interrupted").await;
        while lane.receive().await.is_some() {}
    });
    spin(&f);
    act(&f, cx, |v, w, cx| assert!(v.drive_editor(w, cx)));
    f.rt.block_on(running.notified());
    let mut seen = String::new();
    act(&f, cx, |v, w, cx| {
        v.recording = false;
        v.end_after = true;
        v.session.finishing = true;
        assert!(
            v.drive_editor(w, cx),
            "Stop did not wait for the audio lane"
        );
        // Its time is up.
        let editor = v
            .session
            .drafts
            .agent
            .as_mut()
            .unwrap()
            .editor
            .as_mut()
            .unwrap();
        editor.until = Some(std::time::Instant::now() - Duration::from_secs(1));
        assert!(v.drive_editor(w, cx), "the turn has not settled");
        seen.clone_from(&v.message);
    });
    assert_eq!(
        seen,
        "Checking the recording took too long. Captions left as recognized: 3."
    );
    f.finish(cx);
    f.rt.block_on(async {
        audio.await.unwrap();
        script.await.unwrap();
    });
    act(&f, cx, |v, _, _| assert!(v.transcript.contains("salmn")));
    assert!(store::document(&dir).unwrap().transcript.contains("salmn"));
    let spent = task(&dir, "corrections");
    assert_eq!((&spent["calls"], &spent["input"]), (&json!(1), &json!(700)));
    assert!(
        std::fs::read_to_string(dir.join("summary.md"))
            .unwrap()
            .contains("40 trays.")
    );
}

#[gpui_kit::test]
fn agent_replaces_a_linked_thread_only_when_it_is_gone(cx: &mut gpui_kit::TestAppContext) {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Case {
        Missing,
        Writer,
        Verification,
        Refused,
        Lost,
    }
    for case in [
        Case::Missing,
        Case::Writer,
        Case::Verification,
        Case::Refused,
        Case::Lost,
    ] {
        let (Recording { f, dir, context }, _) = record(cx, AgentAudio::Off);
        let old = store::CodexThread {
            id: "old".into(),
            cwd: context.path().to_owned(),
            title: "Minuta · Review".into(),
        };
        let mut meeting = store::read(&dir).unwrap();
        meeting.set_codex_thread(&old);
        store::save(&dir, &meeting).unwrap();
        let mut agent = None;
        act(&f, cx, |v, w, cx| {
            v.session.codex_thread = Some(old.clone());
            v.start_agent(w, cx);
            agent = v.agent().cloned();
        });
        let agent = agent.unwrap();
        let (client, stream) = duplex(1 << 20);
        let (reader, writer) = split(client);
        let mut server = peer(stream);
        let script = f.rt.spawn(async move {
            server.respond("config/read", json!({"config":{}})).await;
            let request = server.receive().await.unwrap();
            assert_eq!(request["method"], "thread/resume");
            assert_eq!(request["params"]["threadId"], "old");
            let refuse =
                |text: &str| json!({"id":request["id"],"error":{"code":-32600,"message":text}});
            match case {
                Case::Missing => {
                    server
                        .send(refuse("no rollout found for thread id old"))
                        .await;
                    server.persist().await;
                }
                Case::Writer => {
                    server
                        .send(refuse("thread already has an active writer"))
                        .await
                }
                Case::Refused => server.send(refuse("thread old is archived")).await,
                Case::Verification => {
                    let mut wrong = started(&request["params"]["cwd"]);
                    wrong["thread"]["id"] = json!("old");
                    wrong["approvalPolicy"] = json!("on-request");
                    server
                        .send(json!({"id":request["id"],"result":wrong}))
                        .await;
                    // A rejected resume drains the cleanup request and closes
                    // the connection without waiting for an acknowledgement.
                    let cleanup = server.receive().await.expect("missing unsubscribe");
                    assert_eq!(cleanup["method"], "thread/unsubscribe");
                    assert_eq!(cleanup["params"], json!({"threadId":"old"}));
                    assert!(cleanup["id"].is_u64());
                    assert_ne!(cleanup["id"], request["id"]);
                }
                Case::Lost => return,
            }
            // No other thread takes its place.
            let next = server.receive().await;
            assert!(next.is_none(), "{case:?}: {next:?}");
        });
        let result = f.rt.block_on(agent.attach(reader, writer, context.path()));
        let error = result.err();
        let text = error
            .clone()
            .map(crate::notes::Failure::message)
            .unwrap_or_default();
        let retry = matches!(error, Some(crate::notes::Failure::Transient(_)));
        let expected = match case {
            Case::Missing => ("", false),
            Case::Writer => ("open in another app", true),
            Case::Verification => ("settings Minuta doesn't allow", false),
            Case::Refused => ("could not reopen this meeting's thread", false),
            Case::Lost => ("Codex", true),
        };
        assert!(
            text.contains(expected.0) && retry == expected.1,
            "{case:?}: {text}"
        );
        let thread = agent.thread().map(|(thread, _)| thread.id);
        assert_eq!(thread.as_deref(), (case == Case::Missing).then_some("a"));
        act(&f, cx, |v, _, _| {
            let notice = v.session.drafts.listener.as_ref().unwrap().notice();
            assert_eq!(notice.is_some(), case == Case::Missing);
            assert_eq!(v.session.codex_thread.as_ref(), Some(&old));
        });
        assert_eq!(store::read(&dir).unwrap().codex_thread(), Some(old));
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

/// The user's version stays in summary.md, even when it is empty.
#[gpui_kit::test]
fn agent_handover_names_both_notes_after_a_conflict(cx: &mut gpui_kit::TestAppContext) {
    for edited in ["My own words", ""] {
        let (Recording { f, dir, context }, _) = record(cx, AgentAudio::Off);
        std::fs::write(dir.join("summary.md"), "Earlier note").unwrap();
        let mut agent = None;
        act(&f, cx, |v, w, cx| {
            v.start_agent(w, cx);
            agent = v.agent().cloned();
        });
        std::fs::write(dir.join("summary.md"), edited).unwrap();
        let agent = agent.unwrap();
        let mut server = attach(&f, &agent, context.path());
        let folder = dir.clone();
        let script = f.rt.spawn(async move {
            server.persist().await;
            server.begin("t1").await;
            server
                .answer(
                    "t1",
                    &update(json!({"transcript_ops":[],"note_ops":complete_note()})),
                    100,
                )
                .await;
            server.respond("thread/name/set", json!({})).await;
            let text = server.handover().await;
            for (name, label) in [
                ("summary.md", " (the user's own version"),
                ("summary.generated-1.md", " (the note from this recording"),
            ] {
                let line = format!("- `{}`{label}", folder.join(name).display());
                assert!(text.contains(&line), "{line} is missing: {text}");
            }
            server.respond("thread/settings/update", json!({})).await;
            while server.receive().await.is_some() {}
        });
        spin(&f);
        stop(&f, cx);
        drop(agent);
        f.rt.block_on(script).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("summary.md")).unwrap(),
            edited
        );
        let generated = std::fs::read_to_string(dir.join("summary.generated-1.md")).unwrap();
        assert!(generated.contains("40 trays."));
    }
}

#[gpui_kit::test]
fn agent_handover_needs_no_quota(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    std::fs::write(dir.join("summary.md"), "Earlier note").unwrap();
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("t1").await;
        server
            .send(
                json!({"method":"turn/completed","params":{"threadId":"a","turn":{
                "id":"t1","status":"failed",
                "error":{"codexErrorInfo":"usageLimitExceeded","message":"limit"}}}}),
            )
            .await;
        server.respond("thread/name/set", json!({})).await;
        server.handover().await;
        server.respond("thread/settings/update", json!({})).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, idle);
    let mut app = None;
    act(&f, cx, |v, _, _| app = Some(v.backend.clone()));
    let link =
        f.rt.block_on(agent.hand_off(&app.unwrap(), &dir, ID, "Review"))
            .map_err(|e| e.message())
            .unwrap();
    assert_eq!(link.unwrap().id, "a");
    f.rt.block_on(script).unwrap();
}

/// Stop saves the copy of the meeting it took when the recording started,
/// while the agent links a thread that has just opened.
#[test]
fn agent_link_and_stop_both_reach_the_saved_meeting() {
    let root = tempfile::tempdir().unwrap();
    let app = crate::desktop::backend(root.path().join("Spotkania")).unwrap();
    let dir = app.root.join(ID);
    std::fs::create_dir(&dir).unwrap();
    let thread = |id: &str| store::CodexThread {
        id: id.into(),
        cwd: root.path().to_owned(),
        title: "Minuta · Review".into(),
    };
    let start = |linked: Option<&store::CodexThread>| {
        let mut meeting = store::Meeting {
            id: ID.into(),
            language: "en".into(),
            ..Default::default()
        };
        if let Some(thread) = linked {
            meeting.set_codex_thread(thread);
        }
        store::save(&dir, &meeting).unwrap();
        meeting.duration = 9_000;
        meeting.manual = "My notes".into();
        meeting
    };
    let check = |id: &str| {
        let saved = store::read(&dir).unwrap();
        assert_eq!((saved.duration, &*saved.manual), (9_000, "My notes"));
        assert_eq!(saved.codex_thread(), Some(thread(id)));
    };
    // The copy may hold no thread or the one of the previous recording.
    for earlier in [None, Some(thread("earlier"))] {
        let mut stopped = start(earlier.as_ref());
        crate::link_codex(&app, ID, &thread("new")).unwrap();
        crate::save_stopped(&app, &dir, &mut stopped).unwrap();
        check("new");
        let mut stopped = start(earlier.as_ref());
        crate::save_stopped(&app, &dir, &mut stopped).unwrap();
        crate::link_codex(&app, ID, &thread("new")).unwrap();
        check("new");
    }
    // Both wait for the same lock before they read or write the file.
    let mut stopped = start(None);
    let before = std::fs::read(dir.join("meeting.json")).unwrap();
    let guard = app.billing.lock().unwrap();
    std::thread::scope(|scope| {
        let stop = scope.spawn(|| crate::save_stopped(&app, &dir, &mut stopped).unwrap());
        let link = scope.spawn(|| crate::link_codex(&app, ID, &thread("new")).unwrap());
        std::thread::sleep(Duration::from_millis(100));
        assert!(!stop.is_finished() && !link.is_finished());
        assert_eq!(std::fs::read(dir.join("meeting.json")).unwrap(), before);
        assert!(!dir.join("meeting.tmp").exists());
        drop(guard);
    });
    check("new");
}

#[gpui_kit::test]
fn agent_skipping_the_final_update_keeps_the_note(cx: &mut gpui_kit::TestAppContext) {
    for lost in [false, true] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
        let mut server = attach(&f, &agent, context.path());
        let script = f.rt.spawn(async move {
            server.persist().await;
            server.begin("t1").await;
            let ops = json!({"note_ops":note("40 trays.")});
            server.answer("t1", &update(ops), 100).await;
            let p = server.begin("t2").await;
            assert!(message(&p).starts_with("### Recording stopped"));
            assert!(message(&p).contains("### Corrected captions"));
            server
                .item("started", "t2", json!({"type":"commandExecution"}))
                .await;
            if lost {
                // The connection breaks before the turn is known to have ended.
                assert_eq!(server.receive().await.unwrap()["method"], "turn/interrupt");
                return;
            }
            server.respond("turn/interrupt", json!({})).await;
            server.finish("t2", "interrupted").await;
            // No second attempt.
            server.respond("thread/name/set", json!({})).await;
            server.handover().await;
            server.respond("thread/settings/update", json!({})).await;
            while server.receive().await.is_some() {}
        });
        spin(&f);
        update_now(&f, cx);
        f.until(cx, idle);
        let mut skipped = false;
        let mut notice = false;
        act(&f, cx, |v, _, cx| {
            hear_salmon(v, cx);
            v.recording = false;
            v.end_after = true;
            v.session.finishing = true;
            // The user changed this caption, so the agent has to hear about it.
            let mut rows = (*v.turns).clone();
            rows[1].display_text = "Who brings the sushi rice?".into();
            rows[1].manual_edit = Some("Who brings the sushi rice?".into());
            let text = v
                .transcript
                .replace("Who brings the rice?", "Who brings the sushi rice?");
            store::recover_transcript(&dir, &text).unwrap();
            store::save_turns(&dir, &rows).unwrap();
            v.update_captions(text, rows, cx);
        });
        let limit = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let mut finished = false;
            act(&f, cx, |v, w, cx| {
                v.automate(Duration::ZERO, w, cx);
                if !skipped
                    && v.agent().is_some_and(|a| {
                        a.activity()
                            .is_some_and(|(kind, _)| kind == crate::quality::Activity::Reading)
                    })
                {
                    v.click(A::SkipTurn, w, cx);
                    skipped = true;
                }
                notice |= v.message.starts_with("The final update was skipped.");
                finished = !v.session.finishing && v.pending == 0;
            });
            if finished {
                break;
            }
            assert!(std::time::Instant::now() < limit, "Stop did not finish");
            f.poll(cx);
        }
        // Only the handover looks for the thread again, never a second attempt.
        assert_eq!(f.rt.block_on(agent.reconnections()), usize::from(lost));
        drop(agent);
        f.rt.block_on(script).unwrap();
        assert!(skipped && notice);
        let note = std::fs::read_to_string(dir.join("summary.md")).unwrap();
        assert!(
            note.contains("40 trays.") && !note.contains("Live transcript"),
            "{note}"
        );
    }
}

#[gpui_kit::test]
fn agent_skip_with_a_lost_connection_repeats_nothing(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("t1").await;
        server
            .item("started", "t1", json!({"type":"commandExecution"}))
            .await;
        assert_eq!(server.receive().await.unwrap()["method"], "turn/interrupt");
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, |v| {
        v.agent()
            .unwrap()
            .activity()
            .is_some_and(|(kind, _)| kind == crate::quality::Activity::Reading)
    });
    act(&f, cx, |v, w, cx| v.click(A::SkipTurn, w, cx));
    f.until(cx, idle);
    act(&f, cx, |v, _, _| {
        assert!(v.message.is_empty(), "{}", v.message);
        assert!(v.session.retry_analysis_at.is_none());
        assert!(!v.session.failed.contains(&"memory"));
        untouched(v);
    });
    assert_eq!(f.rt.block_on(agent.reconnections()), 0);
    f.rt.block_on(script).unwrap();
    end(&f, cx, agent);
}

/// Captions can change while no session is there to hear about it.
#[gpui_kit::test]
fn agent_resumed_thread_learns_edits_made_between_recordings(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("t1").await;
        server
            .answer("t1", &update(json!({"note_ops":note("40 trays.")})), 100)
            .await;
        while server.receive().await.is_some() {}
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, idle);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();

    let mut agent = None;
    act(&f, cx, |v, w, cx| {
        v.recording = false;
        let mut rows = (*v.turns).clone();
        rows[0].display_text = "We ordered 45 trays of salmon".into();
        rows[0].manual_edit = Some("We ordered 45 trays of salmon".into());
        let text = v
            .transcript
            .replace("40 trays of salmn", "45 trays of salmon");
        store::recover_transcript(&dir, &text).unwrap();
        store::save_turns(&dir, &rows).unwrap();
        v.update_captions(text, rows, cx);
        v.session.codex_thread = Some(store::CodexThread {
            id: "a".into(),
            cwd: context.path().to_owned(),
            title: "Minuta · Review".into(),
        });
        v.recording = true;
        v.begin_session();
        v.start_agent(w, cx);
        say(v, LATER, 40_000, cx);
        agent = v.agent().cloned();
    });
    let agent = agent.unwrap();
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.respond("config/read", json!({"config":{}})).await;
        let request = server.receive().await.unwrap();
        assert_eq!(request["method"], "thread/resume");
        let cwd = &request["params"]["cwd"];
        server
            .send(json!({"id":request["id"],"result":started(cwd)}))
            .await;
        server
            .respond("mcpServerStatus/list", json!({"data":[],"nextCursor":null}))
            .await;
        let p = server.begin("t2").await;
        let text = message(&p);
        assert!(text.starts_with("### Recording resumed"), "{text}");
        let (earlier, new) = text.split_once("### Live transcript 00:14\n").unwrap();
        assert!(
            earlier.contains(
                "### Transcript so far 00:01\n[00:01] Ada · We ordered 45 trays of salmon\n"
            ),
            "{text}"
        );
        assert_eq!(new, "[00:14] Ben · The van arrives at noon\n");
        assert_eq!(state(&p)["captions"].as_array().unwrap().len(), 4);
        server.answer("t2", &update(json!({})), 200).await;
        // Once is enough.
        let p = server.begin("t3").await;
        assert_eq!(
            message(&p),
            "### Live transcript 00:20\n[00:20] Ada · Good\n"
        );
        server.answer("t3", &update(json!({})), 300).await;
        while server.receive().await.is_some() {}
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| {
        assert!(v.message.is_empty(), "{}", v.message);
        say(v, "[00:20] Ada · Good", 60_000, cx);
    });
    update_now(&f, cx);
    f.until(cx, idle);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

/// The model finds the ID of a caption by its position in the messages.
#[gpui_kit::test]
fn agent_steering_keeps_the_order_of_the_captions_sent(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Ephemeral);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("t1").await;
        server.answer("t1", &update(json!({})), 100).await;
        server.begin("t2").await;
        server
            .item("started", "t2", json!({"type":"commandExecution"}))
            .await;
        server.respond("turn/interrupt", json!({})).await;
        server.finish("t2", "interrupted").await;

        // An uncovered caption comes before an older one that was corrected.
        let p = server.begin("t3").await;
        let sent = json!([[4, "00:14"], [1, "00:01"], [5, "00:20"]]);
        assert_eq!(state(&p)["captions"], sent);
        let order = message(&p)
            .lines()
            .filter(|l| l.starts_with('['))
            .map(|l| &l[1..6])
            .collect::<Vec<_>>();
        assert_eq!(json!(order), json!(["00:14", "00:01", "00:20"]));
        let quotes = state(&p)["quote_text"].clone();
        assert_eq!(quotes, json!({"1":"We ordered 40 trays of salmn"}));
        server
            .item("started", "t3", json!({"type":"commandExecution"}))
            .await;
        let mut request = server.receive().await.unwrap();
        assert_eq!(request["method"], "turn/steer");
        let p = request["params"].take();
        assert_eq!(
            state(&p)["captions"],
            json!([[4, "00:14"], [1, "00:01"], [5, "00:20"], [6, "00:30"]])
        );
        assert_eq!(state(&p)["quote_text"], quotes);
        server
            .send(json!({"id":request["id"],"result":{"turnId":"t3"}}))
            .await;
        server.answer("t3", &update(json!({})), 200).await;
        while server.receive().await.is_some() {}
    });
    let reading = |v: &Desktop| {
        v.agent()
            .unwrap()
            .activity()
            .is_some_and(|(kind, _)| kind == crate::quality::Activity::Reading)
    };
    spin(&f);
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| say(v, LATER, 40_000, cx));
    update_now(&f, cx);
    f.until(cx, reading);
    act(&f, cx, |v, w, cx| v.click(A::SkipTurn, w, cx));
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| {
        hear_salmon(v, cx);
        say(v, "[00:20] Ada · Good", 60_000, cx);
    });
    update_now(&f, cx);
    f.until(cx, reading);
    act(&f, cx, |v, w, cx| {
        say(v, "[00:30] Ada · Bye", 70_000, cx);
        v.session.urgent = false;
        v.click(A::Hint, w, cx);
        v.preempt_agent(w, cx);
    });
    f.until(cx, idle);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

/// A refused name means nothing anywhere else in the same update.
#[gpui_kit::test]
fn agent_refused_refs_reach_no_hint(cx: &mut gpui_kit::TestAppContext) {
    let show = |topic: &str, targets: Value, intent: &str| {
        json!({"op":"show","kind":"suggest","text":format!("Check {intent}"),"why":"Open","intent":intent,"source_turn_ids":[],
            "topic_id":topic,"subject":null,"requested":true,"request_turn_id":null,"qa":null,
            "importance":null,"merge_targets":targets})
    };
    let topic = |title: &str, name: &str| json!({"op":"create_topic","title":title,"summary":null,"ref":name});
    let first = json!({"board_ops":[topic("Budget", "new-1"), topic("Venue", "new-2")]});
    // The existing topic, a repeated name and a name whose item was refused.
    let second = json!({
        "board_ops":[topic("Food", "item-1"), topic("Rice", "new-1"), topic("Van", "new-1"),
            topic(" ", "new-3"), topic("Drinks", "new-4")],
        "hint_ops":[show("item-1", Value::Null, "food"), show("new-1", Value::Null, "rice"),
            show("new-3", Value::Null, "blank"), show("new-4", json!(["item-1"]), "merge"),
            show("new-4", Value::Null, "drinks")]
    });
    let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("t1").await;
        server.answer("t1", &update(first), 100).await;
        let p = server.begin("t2").await;
        assert_eq!(state(&p)["topics"][0]["topic_id"], "item-1");
        server.stream_cards("t2", &second).await;
        server.answer("t2", &update(second), 200).await;
        let p = server.begin("t3").await;
        let results = state(&p)["last_results"].clone();
        let codes = |field: &str| {
            results[field]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["code"].clone())
                .collect::<Value>()
        };
        assert_eq!(codes("board_ops")[0], "reserved_ref", "{results}");
        assert_eq!(codes("board_ops")[2], "duplicate_ref", "{results}");
        assert_eq!(
            codes("hint_ops"),
            json!([
                "unclear_ref",
                "unclear_ref",
                "unclear_ref",
                "unclear_ref",
                null
            ]),
            "{results}"
        );
        // The next update may use the topic by its real ID again.
        let hint = json!({"hint_ops":[show("item-1", Value::Null, "budget")]});
        server.answer("t3", &update(hint), 300).await;
        let p = server.begin("t4").await;
        assert_eq!(
            state(&p)["last_results"]["hint_ops"][0]["status"],
            "ok",
            "{}",
            state(&p)
        );
        server.answer("t4", &update(json!({})), 400).await;
        while server.receive().await.is_some() {}
    });
    spin(&f);
    for (i, line) in [
        "[00:14] Ben · One",
        "[00:20] Ben · Two",
        "[00:30] Ben · Three",
    ]
    .into_iter()
    .enumerate()
    {
        update_hint(&f, cx);
        f.until(cx, idle);
        act(&f, cx, |v, _, cx| {
            say(v, line, 40_000 + i as u64 * 10_000, cx)
        });
    }
    update_hint(&f, cx);
    f.until(cx, idle);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

fn update_hint(f: &Fixture, cx: &mut gpui_kit::TestAppContext) {
    act(f, cx, |v, w, cx| {
        v.session.hint_requested = true;
        v.request("memory", w, cx).unwrap();
    });
}

#[gpui_kit::test]
fn agent_audio_time_runs_from_the_stop_button(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, .. }, agent) = record(cx, AgentAudio::Ephemeral);
    let until = |v: &Desktop| {
        let agent = v.session.drafts.agent.as_ref().unwrap();
        agent.editor.as_ref().unwrap().until
    };
    let mut limit = None;
    act(&f, cx, |v, w, cx| {
        assert!(until(v).is_none());
        v.click(A::Stop, w, cx);
        assert!(v.session.stopping && !v.session.finishing, "Stop is saving");
        limit = until(v);
    });
    let left = limit.unwrap() - std::time::Instant::now();
    assert!(left <= Duration::from_secs(45) && left > Duration::from_secs(30));
    // Saving takes its time from the same limit.
    f.until(cx, |v| v.session.finishing && v.busy.is_none());
    act(&f, cx, |v, w, cx| {
        v.drive_editor(w, cx);
        assert_eq!(until(v), limit);
    });
    f.until(cx, |v| v.pending == 0);
    end(&f, cx, agent);
}

#[gpui_kit::test]
fn assistant_modes_render_only_active_settings(cx: &mut gpui_kit::TestAppContext) {
    let f = Fixture::new(cx, false);
    act(&f, cx, |v, w, cx| {
        v.prefs.account = "personal".into();
        v.session.mode = Some(Mode::Device);
        v.set("final_model", "gpt-6.3-astra", w, cx);
        v.ui.show(Page::Models);
    });
    for (mode, label) in [
        ("audio", "Saved mode · Live drafts with Codex audio"),
        ("live", "Saved mode · Live drafts from text"),
    ] {
        act(&f, cx, |v, w, cx| {
            v.click(A::AstraNotes(mode.into()), w, cx);
            v.prefs = Preferences::load(&v.backend.root).unwrap();
            assert_eq!(v.draft_mode(), mode);
        });
        f.run(cx, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("assistant-mode-description").label(), Some(t(label)));
            assert!(
                w.find_all(format!("{:?}", A::AstraNotes(mode.into())))
                    .is_empty()
            );
        });
    }
    for mode in ["after", "session", "agent"] {
        act(&f, cx, |v, w, cx| {
            v.click(A::AstraNotes(mode.into()), w, cx)
        });
        f.run(cx, |_, w, cx| {
            w.render_frame(cx);
            let visible = |id: &str| !w.find_all(id.to_owned()).is_empty();
            for choice in ["after", "session", "agent"] {
                assert!(visible(&format!("{:?}", A::AstraNotes(choice.into()))));
            }
            for choice in ["live", "audio"] {
                assert!(!visible(&format!("{:?}", A::AstraNotes(choice.into()))));
            }
            for field in ["memory_model", "ask_model", "final_model"] {
                assert_eq!(
                    visible(&format!("{:?}", A::Picker(field))),
                    mode == "after" || mode == "session" && field == "ask_model",
                    "{mode}: {field}"
                );
            }
            assert_eq!(visible("choose-CompactAt(\"\")"), mode == "after");
            assert!(visible("Cadence(\"balanced\")"));
            assert_eq!(visible("AstraDelta"), mode == "session");
            assert_eq!(visible("AgentPersist"), mode == "agent");
            for audio in ["off", "ephemeral", "single"] {
                assert_eq!(
                    visible(&format!("{:?}", A::AgentAudio(audio.into()))),
                    mode == "agent"
                );
            }
        });
    }
    for (key, expected) in [
        ("off", AgentAudio::Off),
        ("ephemeral", AgentAudio::Ephemeral),
        ("single", AgentAudio::Single),
    ] {
        act(&f, cx, |v, w, cx| {
            v.click(A::AgentAudio(key.into()), w, cx);
            assert_eq!(
                Preferences::load(&v.backend.root).unwrap().agent_audio,
                expected
            );
        });
    }
    for persisted in [true, false, true] {
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                if v.prefs.agent_persist != persisted {
                    v.click(A::Toggle(crate::desktop::Flag::AgentPersist), w, cx);
                }
                assert_eq!(
                    Preferences::load(&v.backend.root).unwrap().agent_persist,
                    persisted
                );
            });
            w.render_frame(cx);
            assert_eq!(
                w.find_all(format!("{:?}", A::Picker("ask_model")))
                    .is_empty(),
                persisted
            );
            assert_eq!(
                w.find("agent-disclosure").label(),
                Some(t(if persisted {
                    "One session hears speech and voice commands and updates everything. Codex Desktop keeps the clips."
                } else {
                    "One session hears speech and voice commands and updates everything. Nothing saved in Codex Desktop."
                }))
            );
        });
    }
}

#[gpui_kit::test]
fn agent_queues_private_answers_without_covering_new_captions(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let (release, wait) = tokio::sync::oneshot::channel();
    let (finish, waiting) = tokio::sync::oneshot::channel();
    let (started, answering) = tokio::sync::oneshot::channel();
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("board").await;
        wait.await.unwrap();
        server
            .answer(
                "board",
                &update(json!({"note_ops":note("Rice on Friday.")})),
                100,
            )
            .await;
        let p = server.begin("question").await;
        assert!(message(&p).contains("When is the van due?"));
        assert_eq!(p["effort"], "low");
        assert_eq!(p["outputSchema"], agent_tools::update());
        assert!(
            p["additionalContext"]["minuta_material"]["value"]
                .as_str()
                .unwrap()
                .contains("van arrives at noon")
        );
        started.send(()).unwrap();
        waiting.await.unwrap();
        server
            .answer("question", &update(json!({"answer":"At noon."})), 200)
            .await;
        let p = server.begin("next").await;
        assert!(message(&p).contains("van arrives at noon"));
        assert!(!message(&p).contains("trays"));
        assert_eq!(state(&p)["captions"], json!([[4, "00:14"]]));
        assert!(state(&p)["last_results"]["note_ops"].is_array());
        server.answer("next", &update(json!({})), 300).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, |_| agent.running());
    act(&f, cx, |v, w, cx| {
        say(v, LATER, 40_000, cx);
        v.set("ask_model", "", w, cx);
        v.set("question", "When is the van due?", w, cx);
        v.click(A::Ask, w, cx);
        assert!(v.streams.contains_key("ask"), "{}", v.message);
    });
    release.send(()).unwrap();
    f.until(cx, |v| !v.streams.contains_key("memory"));
    f.rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(10), answering)
            .await
            .unwrap()
            .unwrap()
    });
    assert!(agent.running() && agent.answering());
    assert!(
        !f.rt
            .block_on(agent.steer(json!({}), json!({}), String::new()))
    );
    finish.send(()).unwrap();
    f.until(cx, idle);
    act(&f, cx, |v, _, _| {
        assert!(v.message.is_empty(), "{}", v.message);
        assert!(v.topics.topics.is_empty());
        assert_eq!(
            v.session.drafts.working().unwrap(),
            "## TL;DR\n\nRice on Friday.\n\n<!-- minuta:note -->"
        );
        let q = v.questions.last().unwrap();
        assert_eq!(q.answer.as_deref(), Some("At noon."));
        assert_eq!(q.model, "gpt-6.3-astra");
        assert!(!q.after);
    });
    let spend = task(&dir, "ask");
    assert_eq!(spend["input"], 100);
    assert_eq!(spend["plan_calls"], 1);
    assert_eq!(
        json!(crate::costs::Report::load(&dir).unwrap())["llm_usd"],
        0.0
    );
    update_now(&f, cx);
    f.until(cx, idle);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn agent_followup_resumes_only_the_saved_thread_and_keeps_writer_conflicts_recoverable(
    cx: &mut gpui_kit::TestAppContext,
) {
    let f = Fixture::new(cx, true);
    let context = tempfile::tempdir().unwrap();
    let thread = store::CodexThread {
        id: "a".into(),
        cwd: context.path().into(),
        title: "Review".into(),
    };
    let mut app = None;
    act(&f, cx, |v, w, cx| {
        v.session.mode = Some(Mode::Device);
        v.prefs.account = "personal".into();
        v.set("ask_model", "other", w, cx);
        assert_eq!(v.question_model(cx), "other");
        assert!(v.question_listener(ID).is_none());
        v.session.codex_thread = Some(thread.clone());
        assert_eq!(v.question_model(cx), "gpt-6.3-astra");
        app = Some(v.backend.clone());
    });
    let app = app.unwrap();
    let dir = store::folder(&app.root, ID).unwrap();
    crate::link_codex(&app, ID, &thread).unwrap();
    for (busy, billing_error) in [(true, false), (false, false), (false, true)] {
        let costs = dir.join("costs.json");
        let mut listener = None;
        act(&f, cx, |v, _, _| listener = v.question_listener(ID));
        let listener = listener.unwrap();
        let agent = listener.as_agent().unwrap();
        let (client, stream) = duplex(1 << 20);
        let (reader, writer) = split(client);
        let mut server = peer(stream);
        let script=f.rt.spawn(async move {
            server.respond("config/read",json!({"config":{}})).await;
            let request=server.receive().await.unwrap();
            assert_eq!(request["method"],"thread/resume");
            let p=&request["params"];
            assert_eq!(p["threadId"],"a");
            assert_eq!(p["approvalPolicy"],"on-request");
            if busy {
                server.send(json!({"id":request["id"],"error":{"code":-32600,"message":"thread already has an active writer"}})).await;
            } else {
                let mut result=started(&p["cwd"]);
                result["approvalPolicy"]=json!("on-request");
                server.send(json!({"id":request["id"],"result":result})).await;
                server.respond("mcpServerStatus/list",json!({"data":[],"nextCursor":null})).await;
                let p=server.begin("ask").await;
                assert!(message(&p).contains("Who brings rice?"));
                assert!(message(&p).contains("answer_topic_id"));
                assert!(message(&p).contains("supersede earlier thread text"));
                assert!(message(&p).contains("meeting.json"));
                let material: Value = serde_json::from_str(p["additionalContext"]["minuta_material"]["value"].as_str().unwrap()).unwrap();
                assert_eq!(material["manual"], "Updated after Stop");
                let transcript = material["current_transcript"].as_str().unwrap();
                assert!(transcript.ends_with(LATER) && transcript.len() <= 48_000);
                assert!(transcript.contains("salmon") && !transcript.contains("salmn"));
                assert_eq!(material["topics"],json!([{"id":"food","title":"Catering"}]));
                if billing_error {
                    // Simulate a file error after the initial cost report check.
                    std::fs::write(costs,"corrupt report").unwrap();
                }
                server.answer("ask",&update(json!({"answer":"Ben.","answer_topic_id":"food"})),500).await;
            }
            assert!(server.receive().await.is_none());
        });
        let result = f.rt.block_on(agent.attach(reader, writer, context.path()));
        assert!(!f.rt.block_on(agent.followup_unavailable()));
        if busy {
            assert!(result.unwrap_err().message().contains("Codex Desktop"));
        } else {
            result.unwrap();
            let mut request = crate::Request {
                mode: "ask".into(),
                after: true,
                model: "gpt-6.3-astra".into(),
                account: "personal".into(),
                question: "Who brings rice?".into(),
                snapshot: format!("{}\n{}\n{LATER}", "[00:00] Ada · Earlier\n".repeat(3000),TALK.replace("salmn","salmon")),
                request_id: Some(format!("followup-{billing_error}")),
                extra: crate::notes::Extra {
                    manual: "Updated after Stop".into(),
                    topics: vec![serde_json::from_value(json!({"id":"food","title":"Catering","status":"open","detail":"not needed"})).unwrap()],
                    listener: Some(listener),
                    ..Default::default()
                },
                glossary: vec![],
                previous: String::new(),
                prompt: String::new(),
                reply_to: None,
                topic_id: None,
            };
            let stream = crate::ReplyStream::new(std::sync::mpsc::channel().0);
            let answer =
                f.rt.block_on(crate::assist(&app, ID.into(), &mut request, &stream));
            let rows = store::questions(&dir).unwrap();
            let saved = rows.last().unwrap();
            assert!(saved.after);
            assert_eq!(saved.topic_id.as_deref(), Some("food"));
            assert_eq!(saved.answer.as_deref(), Some("Ben."));
            if billing_error {
                assert!(answer.err().unwrap().message().contains("cost report"));
                assert!(!f.rt.block_on(super::use_question_fallback(
                    &mut request,
                    "other".into(),
                    "auto".into()
                )));
            } else {
                assert_eq!(answer.unwrap().text, "Ben.");
                assert_eq!(task(&dir, "followup")["plan_calls"], 1);
                assert_eq!(task(&dir, "followup")["input"], 100);
            }
        }
        f.rt.block_on(script).unwrap();
        assert_eq!(
            store::read(&dir).unwrap().codex_thread(),
            Some(thread.clone())
        );
    }
}

#[gpui_kit::test]
fn single_session_hears_corrects_and_updates_in_one_thread_with_or_without_history(
    cx: &mut gpui_kit::TestAppContext,
) {
    for persist in [true, false] {
        let (Recording { f, dir, context }, agent) =
            record_with_persistence(cx, AgentAudio::Single, persist);
        f.run(cx, |v, _, cx| assert!(!v.read(cx).audio_lane()));
        capture(&dir);
        let path = dir.join("quality.json");
        let mut archive: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let turns = &mut archive["sheet"]["turns"];
        turns[1]["private_audio"] = json!(true);
        turns[2]["source"] = json!(0);
        turns[2]["muted_ranges"] = json!([[9050, 9100]]);
        std::fs::write(path, archive.to_string()).unwrap();
        let mut server = attach(&f, &agent, context.path());
        let (release, wait) = tokio::sync::oneshot::channel();
        let script=f.rt.spawn(async move {
            let p=if persist {
                server.persist().await
            } else {
                server.respond("config/read",json!({"config":{"mcp_servers":{"test":{}}}})).await;
                let req=server.receive().await.unwrap();
                assert_eq!(req["method"],"thread/start");
                let p=req["params"].clone();
                assert_eq!(p["ephemeral"],true);
                assert!(p.get("historyMode").is_none());
                assert!(p.get("isolatedDynamicTools").is_none());
                assert_eq!(p["config"]["mcp_servers"]["test"]["enabled"],false);
                assert_eq!(p["approvalPolicy"],"never");
                let mut response=started(&p["cwd"]);
                response["thread"]["ephemeral"]=json!(true);
                server.send(json!({"id":req["id"],"result":response})).await;
                for _ in 0..2 {
                    server.respond("mcpServerStatus/list",json!({"data":[],"nextCursor":null})).await;
                }
                p
            };
            assert!(p["developerInstructions"].as_str().unwrap().contains("audio_map"));
            let p=server.respond("turn/start",json!({"turn":{"id":"first"}})).await;
            assert_eq!(p["outputSchema"],agent_tools::update());
            let schema=p["outputSchema"]["properties"]["transcript_ops"].to_string();
            assert!(schema.contains("correct") && schema.contains("resegment"));
            assert_eq!(p["threadId"],"a");
            assert_eq!(capabilities(&p)["audio"],"attached");
            assert!(message(&p).contains("We ordered 40 trays of salmn"));
            // Private and muted speech stays out of the clips.
            assert_eq!(p["input"].as_array().unwrap().len(),2);
            assert_eq!(p["input"][1]["type"],"audio");
            assert!(p["input"][1]["url"].as_str().unwrap().starts_with("data:audio/wav;base64,UklGR"));
            assert_eq!(state(&p)["audio_map"],json!([{"turn_id":1,"start":0,"end":2000,"time":"00:01","text":"We ordered 40 trays of salmn"}]));
            let note_ops=json!([
                {"op":"set_tldr","markdown":"The order is confirmed."},
                {"op":"upsert_section","layer":"note","section_id":"order","heading":"Order","markdown":"40 trays.","after_section_id":null},
                {"op":"upsert_section","layer":"details","section_id":"order","heading":"Evidence","markdown":"00:01 · Ada confirmed the quantity.","after_section_id":null}
            ]);
            // One reply corrects the caption and updates everything else.
            let mut reply=everything();
            reply["hint_ops"][0]["source_turn_ids"]=json!([1]);
            reply["note_ops"]=note_ops;
            server.stream_cards("first",&reply).await;
            wait.await.unwrap();
            server.answer("first",&update(reply),100).await;
            let p=server.begin("question").await;
            assert!(message(&p).contains("How many?"));
            server.stream_cards("question",&everything()).await;
            server.answer("question",&update(json!({"answer":"40."})),200).await;
            let p=server.begin("refresh").await;
            // The thread already holds the clip.
            assert!(state(&p).get("audio_map").is_none());
            assert_eq!(state(&p)["note"]["sections"][1]["layer"],"details");
            server.answer("refresh",&update(json!({})),300).await;
            if persist {
                server.respond("thread/name/set",json!({})).await;
                server.handover().await;
                let p=server.respond("thread/settings/update",json!({})).await;
                assert_eq!(p["approvalPolicy"],"on-request");
            }
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        act(&f, cx, |v, w, cx| {
            assert!(!v.drive_editor(w, cx));
            v.prefs.use_qa = false;
            v.session.hint_requested = true;
            v.request("memory", w, cx).unwrap();
        });
        f.until(cx, |v| v.hints.iter().any(|h| !h.hidden));
        act(&f, cx, |v, _, _| {
            assert!(v.transcript.contains("salmn"));
            assert!(v.topics.topics.is_empty());
        });
        release.send(()).unwrap();
        f.until(cx, idle);
        act(&f, cx, |v, w, cx| {
            assert!(v.transcript.contains("salmon"), "{}", v.message);
            assert_eq!((v.topics.topics.len(), v.hints.len()), (1, 1));
            assert!(!v.hints[0].hidden && v.hints[0].record.is_some());
            assert_eq!(agent.thread().is_some(), persist);
            v.set("question", "How many?", w, cx);
            v.click(A::Ask, w, cx);
        });
        f.until(cx, idle);
        act(&f, cx, |v, w, cx| {
            assert_eq!(v.questions.last().unwrap().answer.as_deref(), Some("40."));
            v.session.refresh_board = true;
            v.request("memory", w, cx).unwrap();
        });
        f.until(cx, idle);
        stop(&f, cx);
        f.rt.block_on(script).unwrap();
        let meeting = store::read(&dir).unwrap();
        assert_eq!(meeting.codex_thread_id.is_some(), persist);
        let summary = std::fs::read_to_string(dir.join("summary.md")).unwrap();
        let (overview, details) = store::note_parts(&summary);
        assert!(
            overview.contains("### Order") && !overview.contains("00:01"),
            "{summary}"
        );
        assert!(details.contains("00:01 · Ada"), "{summary}");
        act(&f, cx, |v, w, cx| {
            v.set("ask_model", "fallback", w, cx);
            assert_eq!(v.agent_questions(), persist);
            assert_eq!(
                v.question_model(cx),
                if persist { "gpt-6.3-astra" } else { "fallback" }
            );
            assert_eq!(v.saved_thread().is_some(), persist);
            // Stop leaves the saved title in place instead of opening its editor.
            assert!(!v.session.rename);
        });
    }
}

/// Show the first captions of TALK, as if the rest had not been said yet.
fn reveal(v: &mut Desktop, count: usize, cx: &mut gpui_kit::Context<Desktop>) {
    let text = TALK.lines().take(count).collect::<Vec<_>>().join("\n");
    let rows = TranscriptTurn::legacy(TALK)[..count].to_vec();
    v.update_captions(text, rows, cx);
}

fn live_update(collect: bool, notes: Value) -> String {
    json!({"hint_ops":[],"board_ops":[],"transcript_ops":[],"note_ops":notes,"collect":collect})
        .to_string()
}

#[gpui_kit::test]
fn replay_recovers_retained_clips_only_after_a_valid_update(cx: &mut gpui_kit::TestAppContext) {
    for invalid in [false, true] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Single);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let script = f.rt.spawn(async move {
            server.persist().await;
            let p = server
                .respond("turn/start", json!({"turn":{"id":"a"}}))
                .await;
            assert_eq!(clips(&p), [1, 2]);
            if invalid {
                server.answer("a", "{}", 100).await;
            } else {
                // Like a settled timeout, a completed turn with no final
                // message retains the input but leaves the batch unanswered.
                server.finish("a", "completed").await;
            }
            let p = server
                .respond("turn/start", json!({"turn":{"id":"b"}}))
                .await;
            assert_eq!(clips(&p), [3]);
            server.answer("b", &update(json!({})), 200).await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        act(&f, cx, |v, _, cx| reveal(v, 2, cx));
        update_now(&f, cx);
        f.until(cx, idle);
        let events = agent.replay_events();
        assert!(
            events
                .iter()
                .any(|(_, e)| e["event"] == if invalid { "invalid" } else { "unanswered" }),
            "{events:?}"
        );
        assert!(!events.iter().any(|(_, e)| e["event"] == "accepted"));
        act(&f, cx, |v, _, cx| reveal(v, 3, cx));
        update_now(&f, cx);
        f.until(cx, idle);
        let events = agent.replay_events();
        assert!(
            events.iter().any(|(_, e)| e["event"] == "accepted"
                && e["recovered"] == json!([1, 2])
                && e["audio"] == json!([1, 2, 3])),
            "{events:?}"
        );
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

impl Peer {
    async fn temporary_or_resume(&mut self, saved: bool) {
        self.respond("config/read", json!({"config":{}})).await;
        let req = self.receive().await.unwrap();
        if saved {
            assert_eq!(req["method"], "thread/resume");
            assert_eq!(req["params"]["threadId"], "a");
        } else {
            assert_eq!(req["method"], "thread/start");
            assert_eq!(req["params"]["ephemeral"], true);
        }
        let mut response = started(&req["params"]["cwd"]);
        response["thread"]["ephemeral"] = json!(!saved);
        self.send(json!({"id":req["id"],"result":response})).await;
        self.respond("mcpServerStatus/list", json!({"data":[],"nextCursor":null}))
            .await;
    }

    async fn speech(&mut self, turn: &str, ids: &[u64]) -> Value {
        let p = self
            .respond("turn/start", json!({"turn":{"id":turn}}))
            .await;
        assert_eq!(clips(&p), ids, "{turn}");
        p
    }

    /// Expire the actual live deadline, then race a late reply with the
    /// interrupt. Its usage still belongs to the interrupted turn.
    async fn miss_deadline(&mut self, turn: &str, total: u64) {
        tokio::time::pause();
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(46)).await;
        tokio::time::resume();
        let p = self.respond("turn/interrupt", json!({})).await;
        assert_eq!(p["turnId"], turn);
        self.answer(turn, &update(json!({"note_ops":note("Too late")})), total)
            .await;
    }
}

#[gpui_kit::test]
fn stalled_audio_reconnects_once_and_preserves_saved_followup(cx: &mut gpui_kit::TestAppContext) {
    for (saved, adaptive, outage) in [
        (false, true, false),
        (true, false, false),
        (true, true, true),
    ] {
        let (Recording { f, dir, context }, agent) =
            record_with_options(cx, AgentAudio::Single, saved, adaptive);
        capture(&dir);
        let mut old = attach(&f, &agent, context.path());
        let (client, stream) = duplex(1 << 20);
        let mut next = peer(stream);
        let script = f.rt.spawn(async move {
            if saved {
                old.persist().await;
            } else {
                old.temporary_or_resume(false).await;
            }
            let reply = |ops: Value| {
                if adaptive {
                    live_update(false, ops)
                } else {
                    update(json!({"note_ops":ops}))
                }
            };
            old.speech("first", &[1]).await;
            old.answer("first", &reply(complete_note()), 100).await;
            old.speech("stall1", &[2]).await;
            old.miss_deadline("stall1", 200).await;
            let p = old.speech("stall2", &[3]).await;
            assert_eq!(state(&p)["review_clips"], json!([2]));
            if adaptive {
                old.item(
                    "completed",
                    "stall2",
                    json!({"type":"contextCompaction","id":"c"}),
                )
                .await;
            }
            old.miss_deadline("stall2", 300).await;
            assert!(old.receive().await.is_none());
            next.temporary_or_resume(saved).await;
            let p = next.speech("recovery", &[2, 3]).await;
            assert!(state(&p)["review_clips"].is_null());
            assert_eq!(state(&p)["note"]["tldr"], "40 trays.");
            assert_eq!(message(&p).contains("Meeting background"), !saved);
            assert_eq!(message(&p).contains("40 trays of salmn"), !saved);
            assert!(message(&p).contains("Who brings the rice?"));
            if outage {
                next.miss_deadline("recovery", 400).await;
            } else {
                next.answer("recovery", &reply(json!([])), 400).await;
            }
            let p = next.begin("question").await;
            assert!(message(&p).contains("How many?"));
            next.answer("question", &update(json!({"answer":"40."})), 500)
                .await;
            let p = next.speech("new", &[]).await;
            assert!(message(&p).contains("The van arrives at noon"));
            if outage {
                assert_eq!(state(&p)["review_clips"], json!([2, 3]));
            }
            next.answer("new", &reply(complete_note()), 600).await;
            if saved {
                next.respond("thread/name/set", json!({})).await;
                next.handover().await;
                next.respond("thread/settings/update", json!({})).await;
            }
            assert!(next.receive().await.is_none());
        });
        spin(&f);
        f.rt.block_on(agent.replace_on_reconnect(client));
        for count in 1..=3 {
            act(&f, cx, |v, _, cx| reveal(v, count, cx));
            update_now(&f, cx);
            f.until(cx, idle);
            assert_eq!(agent.delayed(), count == 3);
            assert_eq!(agent.listened(), [1].into());
        }
        f.resize(cx, 1280., 960.);
        act(&f, cx, |v, _, cx| {
            v.prefs.metrics = true;
            v.ui.no_hints = true;
            v.ui.no_notes = true;
            cx.notify();
        });
        f.run(cx, |_, w, _| {
            assert!(
                w.find("astra-live-progress")
                    .label()
                    .unwrap()
                    .contains("Live updates delayed")
            );
        });
        act(&f, cx, |v, w, cx| {
            v.automate(Duration::ZERO, w, cx);
            assert!(v.streams.contains_key("memory"));
        });
        f.until(cx, idle);
        assert_eq!(agent.delayed(), outage);
        if outage {
            let now = std::time::Instant::now();
            assert_eq!(agent.automatic_update(now), (true, true));
            assert_eq!(
                agent.automatic_update(now + Duration::from_secs(31)),
                (false, true)
            );
        }
        f.run(cx, |_, w, _| {
            assert_eq!(
                w.find("astra-live-progress")
                    .label()
                    .unwrap()
                    .contains("Live updates delayed"),
                outage
            );
        });
        assert_eq!(agent.listened().len(), if outage { 1 } else { 3 });
        assert_eq!(f.rt.block_on(agent.reconnections()), 1);
        act(&f, cx, |v, w, cx| {
            if outage {
                for _ in 0..4 {
                    v.automate(Duration::ZERO, w, cx);
                    assert!(v.streams.is_empty());
                }
            }
            v.set("question", "How many?", w, cx);
            v.click(A::Ask, w, cx);
        });
        f.until(cx, idle);
        act(&f, cx, |v, w, cx| {
            assert_eq!(v.questions.last().unwrap().answer.as_deref(), Some("40."));
            say(v, LATER, 60_000, cx);
            v.automate(Duration::ZERO, w, cx);
            if outage {
                assert!(v.streams.is_empty());
            }
        });
        stop(&f, cx);
        f.rt.block_on(script).unwrap();
        let events = agent.replay_events();
        let outcomes = events
            .iter()
            .filter(|(_, e)| e["event"] == "live_outcome")
            .map(|(_, e)| e["details"]["timeout_streak"].as_u64().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(outcomes, [0, 1, 2, if outage { 3 } else { 0 }, 0]);
        assert!(
            events
                .iter()
                .any(|(_, e)| e["event"] == "accepted" && e["recovered"] == json!([2, 3]))
        );
        assert_eq!(task(&dir, "memory")["calls"], 5);
        assert_eq!(agent.listened(), [1, 2, 3].into());
        assert!(agent.covered().contains(&4));
        let meeting = store::read(&dir).unwrap();
        assert_eq!(meeting.codex_thread_id.as_deref(), saved.then_some("a"));
        let summary = std::fs::read_to_string(dir.join("summary.md")).unwrap();
        let (overview, details) = store::note_parts(&summary);
        let (tldr, note) = store::note_layers(overview);
        assert!(tldr.contains("40 trays.") && note.contains("Salmon ordered."));
        assert!(details.contains("00:01 · Ada") && !summary.contains("Too late"));
    }
}

#[gpui_kit::test]
fn stalled_audio_compaction_during_success_requires_real_clips(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Single);
    capture(&dir);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.speech("late", &[1, 2]).await;
        server.miss_deadline("late", 100).await;
        let p = server.speech("reply", &[3]).await;
        assert_eq!(state(&p)["review_clips"], json!([1, 2]));
        server
            .send(json!({"method":"thread/compacted","params":{"threadId":"a","turnId":"reply"}}))
            .await;
        server.answer("reply", &update(json!({})), 200).await;
        let p = server.speech("retry", &[1, 2]).await;
        assert!(state(&p)["review_clips"].is_null());
        server.answer("retry", &update(json!({})), 300).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    for count in 2..=3 {
        act(&f, cx, |v, _, cx| reveal(v, count, cx));
        update_now(&f, cx);
        f.until(cx, idle);
    }
    assert_eq!(agent.listened(), [3].into());
    act(&f, cx, |v, w, cx| v.automate(Duration::ZERO, w, cx));
    f.until(cx, idle);
    assert_eq!(agent.listened(), [1, 2, 3].into());
    assert_eq!(f.rt.block_on(agent.reconnections()), 0);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn stalled_audio_stop_after_one_compacted_timeout_reattaches_once(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (Recording { f, dir, context }, agent) =
        record_with_persistence(cx, AgentAudio::Single, false);
    capture(&dir);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.temporary_or_resume(false).await;
        server.speech("late", &[1, 2, 3]).await;
        server
            .item(
                "completed",
                "late",
                json!({"type":"contextCompaction","id":"c"}),
            )
            .await;
        server.miss_deadline("late", 100).await;
        let p = server.speech("drain", &[1, 2, 3]).await;
        assert!(state(&p)["review_clips"].is_null());
        server
            .answer("drain", &update(json!({"note_ops":complete_note()})), 200)
            .await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, idle);
    assert!(!agent.delayed());
    assert!(agent.listened().is_empty());
    stop(&f, cx);
    f.rt.block_on(script).unwrap();
    assert_eq!(agent.listened(), [1, 2, 3].into());
    assert_eq!(f.rt.block_on(agent.reconnections()), 0);
}

#[gpui_kit::test]
fn transient_audio_recovery_survives_three_failures_and_still_drains_at_stop(
    cx: &mut gpui_kit::TestAppContext,
) {
    for action in ["quiet", "speech", "stop", "refresh", "outage", "quota"] {
        let (Recording { f, dir, context }, agent) =
            record_with_persistence(cx, AgentAudio::Single, false);
        capture(&dir);
        let mut old = attach(&f, &agent, context.path());
        let (client, stream) = duplex(1 << 20);
        let mut next = peer(stream);
        let failures = if matches!(action, "outage" | "stop") {
            5
        } else {
            3
        };
        let script = f.rt.spawn(async move {
            old.temporary_or_resume(false).await;
            old.speech("late", &[1]).await;
            old.miss_deadline("late", 100).await;
            old.speech("again", if action == "stop" { &[2, 3] } else { &[2] })
                .await;
            old.miss_deadline("again", 200).await;
            assert!(old.receive().await.is_none());
            next.temporary_or_resume(false).await;
            for attempt in 1..=failures {
                let request = next.receive().await.unwrap();
                assert_eq!(request["method"], "turn/start");
                assert_eq!(
                    clips(&request["params"]),
                    if action == "stop" {
                        vec![1, 2, 3]
                    } else {
                        vec![1, 2]
                    }
                );
                let code = if action == "quota" && attempt == 3 {
                    "usageLimitExceeded"
                } else {
                    "serverOverloaded"
                };
                next.send(
                    json!({"id":request["id"],"error":{"code":-32001,"message":"offline",
                    "data":{"codexErrorInfo":code}}}),
                )
                .await;
            }
            if action != "quota" {
                let ids: &[u64] = if matches!(action, "refresh" | "quiet") {
                    &[1, 2]
                } else {
                    &[1, 2, 3]
                };
                let p = next.speech("recovered", ids).await;
                assert!(message(&p).contains("Who brings the rice?"));
                next.answer(
                    "recovered",
                    &update(json!({"note_ops":complete_note()})),
                    100,
                )
                .await;
            }
            assert!(next.receive().await.is_none());
        });
        spin(&f);
        f.rt.block_on(agent.replace_on_reconnect(client));
        for count in [1, if action == "stop" { 3 } else { 2 }] {
            act(&f, cx, |v, _, cx| reveal(v, count, cx));
            update_now(&f, cx);
            f.until(cx, idle);
        }
        for (i, delay) in [5, 10, 30, 60, 120].into_iter().take(failures).enumerate() {
            let before = std::time::Instant::now();
            act(&f, cx, |v, w, cx| {
                if i > 0 {
                    v.session.retry_analysis_at = Some(before);
                }
                v.automate(Duration::ZERO, w, cx);
                assert!(v.streams.contains_key("memory"), "{action} attempt {i}");
            });
            f.until(cx, idle);
            act(&f, cx, |v, w, cx| {
                if action == "quota" && i == 2 {
                    assert!(v.session.failed.contains(&"memory"));
                    assert!(v.session.retry_analysis_at.is_none());
                } else {
                    assert_eq!(v.hint_status(cx), "Live updates delayed");
                    assert!(
                        !v.session.failed.contains(&"memory"),
                        "{action} failure {}: {}",
                        i + 1,
                        v.message
                    );
                    assert!(
                        v.session.retry_analysis_at.unwrap() >= before + Duration::from_secs(delay)
                    );
                }
                v.automate(Duration::ZERO, w, cx);
                assert!(v.streams.is_empty());
            });
        }
        if failures == 5 {
            act(&f, cx, |v, w, cx| {
                v.session.retry_analysis_at = Some(std::time::Instant::now());
                v.automate(Duration::ZERO, w, cx);
                assert!(v.streams.is_empty(), "silence exhausted the retry budget");
            });
        }
        match action {
            "stop" => stop(&f, cx),
            "refresh" => act(&f, cx, |v, w, cx| v.click(A::Summary, w, cx)),
            _ => act(&f, cx, |v, w, cx| {
                if action == "outage" {
                    let mut rows = TranscriptTurn::legacy(TALK);
                    rows[2].private_audio = true;
                    v.update_captions(TALK.into(), rows, cx);
                    v.automate(Duration::ZERO, w, cx);
                    assert!(v.streams.is_empty(), "private speech woke the queue");
                }
                if action != "quiet" {
                    reveal(v, 3, cx);
                }
                if action != "quota" {
                    v.session.retry_analysis_at = Some(std::time::Instant::now());
                }
                v.automate(Duration::ZERO, w, cx);
                assert_eq!(v.streams.contains_key("memory"), action != "quota");
            }),
        }
        f.until(cx, idle);
        if action != "quota" {
            assert_eq!(
                agent.listened().len(),
                if matches!(action, "refresh" | "quiet") {
                    2
                } else {
                    3
                },
                "{action}"
            );
            assert!(!agent.delayed());
            act(&f, cx, |v, _, _| assert_eq!(v.session.analysis_misses, 0));
        }
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn stalled_audio_final_text_alone_warns_and_preserves_partial_work(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (Recording { f, dir, context }, agent) =
        record_with_persistence(cx, AgentAudio::Single, false);
    capture(&dir);
    let mut old = attach(&f, &agent, context.path());
    let (client, stream) = duplex(1 << 20);
    let mut next = peer(stream);
    let script = f.rt.spawn(async move {
        old.temporary_or_resume(false).await;
        old.speech("first", &[1]).await;
        old.answer("first", &update(json!({"note_ops":complete_note()})), 100)
            .await;
        old.speech("miss", &[2]).await;
        old.miss_deadline("miss", 200).await;
        old.speech("again", &[3]).await;
        old.miss_deadline("again", 300).await;
        assert!(old.receive().await.is_none());
        next.temporary_or_resume(false).await;
        next.speech("drain", &[2, 3]).await;
        next.item(
            "completed",
            "drain",
            json!({"type":"contextCompaction","id":"c"}),
        )
        .await;
        next.miss_deadline("drain", 100).await;
        let p = next.begin("final").await;
        assert_eq!(p["effort"], "medium");
        assert!(message(&p).contains("Live updates stalled"));
        assert!(state(&p)["review_clips"].is_null());
        next.answer("final", &update(json!({})), 200).await;
        assert!(next.receive().await.is_none());
    });
    spin(&f);
    f.rt.block_on(agent.replace_on_reconnect(client));
    for count in 1..=3 {
        act(&f, cx, |v, _, cx| reveal(v, count, cx));
        update_now(&f, cx);
        f.until(cx, idle);
    }
    stop(&f, cx);
    f.rt.block_on(script).unwrap();
    assert_eq!(agent.covered(), [1, 2, 3].into());
    assert_eq!(agent.listened(), [1].into());
    assert!(agent.recovery_pending());
    let summary = std::fs::read_to_string(dir.join("summary.md")).unwrap();
    assert!(
        summary.contains("Salmon ordered.") && summary.contains("analysis is incomplete"),
        "{summary}"
    );
    assert_eq!(store::document(&dir).unwrap().transcript, TALK);
    act(&f, cx, |v, _, _| {
        assert!(
            v.message.contains("analysis is incomplete"),
            "{}",
            v.message
        )
    });
    assert!(
        agent
            .replay_events()
            .iter()
            .any(|(_, e)| e["event"] == "accepted"
                && e["task"] == "final"
                && e["recovery_note_pending"] == true)
    );
}

#[gpui_kit::test]
fn stalled_audio_drains_older_clips_after_text_acceptance_in_silence(
    cx: &mut gpui_kit::TestAppContext,
) {
    for stop_midway in [false, true] {
        drain_stalled_audio(cx, stop_midway, false);
    }
}

fn backlog(dir: &Path) -> (Vec<String>, Vec<TranscriptTurn>) {
    capture(dir);
    let lines = (1..=24)
        .map(|id| format!("[00:{:02}] Ada · Order {id}", (id - 1) / 2))
        .collect::<Vec<_>>();
    let text = lines.join("\n");
    let rows = TranscriptTurn::legacy(&text);
    let turns = lines
        .iter()
        .zip(&rows)
        .enumerate()
        .map(|(i, (line, row))| {
            let start = 500 * i;
            json!({"start":start,"end":start+500,"source":1,"offset":0,"file":"audio.wav",
            "voiced":500,"line":line,"manual":false,"repaired":false,"estimated":false,
            "private_audio":row.turn_id == 4,"layer":row})
        })
        .collect::<Vec<_>>();
    store::recover_transcript(dir, &text).unwrap();
    store::save_turns(dir, &rows).unwrap();
    let archive = json!({"sheet":{"turns":turns,"crlf":false,"trailing":false},"undo":null,
        "languages":[],"latest":"audio.wav","model":"whisper"});
    std::fs::write(dir.join("quality.json"), archive.to_string()).unwrap();
    (lines, rows)
}

fn expire_snapshot(f: &Fixture, cx: &mut gpui_kit::TestAppContext, agent: &Agent, dir: &Path) {
    // Let Tokio reach the deadline without polling the view.
    act(f, cx, |v, _, _| {
        let err = f.rt.block_on(async {
            tokio::time::pause();
            let result = agent
                .command(
                    &v.backend,
                    dir,
                    ID,
                    crate::quality::Command {
                        words: "Review lunch.".into(),
                        clip: None,
                    },
                )
                .await;
            tokio::time::resume();
            result.err().unwrap()
        });
        assert!(
            matches!(err, crate::notes::Failure::Transient(_)),
            "{}",
            err.message()
        );
    });
}

#[gpui_kit::test]
fn snapshot_timeout_while_the_view_is_busy_is_transient(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    f.rt.block_on(server.persist());
    spin(&f);
    expire_snapshot(&f, cx, &agent, &dir);
    end(&f, cx, agent);
    assert!(f.rt.block_on(server.receive()).is_none());
}

#[gpui_kit::test]
fn resumed_replacement_gets_background_once_after_snapshot_timeout(
    cx: &mut gpui_kit::TestAppContext,
) {
    resume_replacement(cx, FirstTurn::SnapshotTimeout);
}

#[gpui_kit::test]
fn resumed_replacement_gets_background_once_after_lost_start(cx: &mut gpui_kit::TestAppContext) {
    resume_replacement(cx, FirstTurn::LostStart);
}

#[gpui_kit::test]
fn resumed_replacement_skips_background_after_ask_timeout(cx: &mut gpui_kit::TestAppContext) {
    resume_replacement(cx, FirstTurn::AskTimeout);
}

#[gpui_kit::test]
fn resumed_replacement_skips_background_after_rejected_voice(cx: &mut gpui_kit::TestAppContext) {
    resume_replacement(cx, FirstTurn::RejectedVoice);
}

#[derive(Clone, Copy, PartialEq)]
enum FirstTurn {
    SnapshotTimeout,
    LostStart,
    AskTimeout,
    RejectedVoice,
}

// The shared Peer helpers target the original thread A.
async fn finish_replacement(server: &mut Peer, turn: &str, reply: Option<String>) {
    let status = if let Some(text) = reply {
        let item = json!({"type":"agentMessage","phase":"final_answer","text":text});
        server
            .send(json!({"method":"item/completed","params":{
                "threadId":"b","turnId":turn,"item":item
            }}))
            .await;
        "completed"
    } else {
        "interrupted"
    };
    server
        .send(json!({"method":"turn/completed","params":{
            "threadId":"b","turn":{"id":turn,"status":status,"error":null}
        }}))
        .await;
}

fn resume_replacement(cx: &mut gpui_kit::TestAppContext, attempt: FirstTurn) {
    use crate::desktop::talk::{Destination, Spoken};
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    let mut old = attach(&f, &agent, context.path());
    let first = f.rt.spawn(async move {
        old.persist().await;
        old.begin("first").await;
        old.answer("first", &update(json!({"note_ops":complete_note()})), 100)
            .await;
        assert!(old.receive().await.is_none());
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, idle);
    let reconnect = |search: &str, cx: &mut gpui_kit::TestAppContext| {
        let (client, stream) = duplex(1 << 20);
        f.rt.block_on(agent.replace_on_reconnect(client));
        act(&f, cx, |v, w, cx| {
            v.click(A::AgentSearch(search.into()), w, cx)
        });
        peer(stream)
    };
    let mut replacement = reconnect("live", cx);
    let created = f.rt.spawn(async move {
        replacement
            .respond("config/read", json!({"config":{}}))
            .await;
        let req = replacement.receive().await.unwrap();
        assert_eq!(req["method"], "thread/resume");
        assert_eq!(req["params"]["threadId"], "a");
        let error = json!({"code":-32600,"message":"no rollout found for thread id a"});
        replacement
            .send(json!({"id":req["id"],"error":error}))
            .await;
        replacement
            .respond("config/read", json!({"config":{}}))
            .await;
        let req = replacement.receive().await.unwrap();
        assert_eq!(req["method"], "thread/start");
        let mut result = started(&req["params"]["cwd"]);
        result["thread"]["id"] = json!("b");
        replacement
            .send(json!({"id":req["id"],"result":result}))
            .await;
        replacement
            .respond("mcpServerStatus/list", json!({"data":[],"nextCursor":null}))
            .await;
        replacement.respond("thread/name/set", json!({})).await;
        replacement
    });
    f.until(cx, idle);
    f.rt.block_on(first).unwrap();
    let mut replacement = f.rt.block_on(created).unwrap();
    let mut previous = if attempt == FirstTurn::LostStart {
        let lost = f.rt.spawn(async move {
            let req = replacement.receive().await.unwrap();
            assert_eq!(req["method"], "turn/start");
            assert!(message(&req["params"]).contains("Meeting background"));
            // Drop this transport before it acknowledges the turn.
        });
        act(&f, cx, |v, w, cx| v.click(A::Summary, w, cx));
        f.until(cx, idle);
        f.rt.block_on(lost).unwrap();
        act(&f, cx, |v, _, _| {
            assert!(v.session.retry_analysis_at.is_some(), "{}", v.message)
        });
        None
    } else if attempt == FirstTurn::SnapshotTimeout {
        expire_snapshot(&f, cx, &agent, &dir);
        Some(replacement)
    } else {
        let script = f.rt.spawn(async move {
            let p = replacement
                .respond("turn/start", json!({"turn":{"id":"initial"}}))
                .await;
            assert_eq!(p["threadId"], "b");
            assert!(message(&p).contains("Meeting background"));
            assert!(message(&p).contains("40 trays of salmn"));
            let reply = if attempt == FirstTurn::AskTimeout {
                assert!(message(&p).contains("How many trays?"));
                tokio::time::pause();
                tokio::task::yield_now().await;
                tokio::time::advance(Duration::from_secs(46)).await;
                tokio::time::resume();
                let interrupt = replacement.respond("turn/interrupt", json!({})).await;
                assert_eq!(interrupt["turnId"], "initial");
                None
            } else {
                assert_eq!(p["input"][1]["type"], "audio");
                // With no recognized command text the operation is rejected.
                Some(update(
                    json!({"command_ops":[{"op":"add_task","text":"Imagined"}]}),
                ))
            };
            finish_replacement(&mut replacement, "initial", reply).await;
            replacement
        });
        act(&f, cx, |v, w, cx| {
            if attempt == FirstTurn::AskTimeout {
                v.set("question", "How many trays?", w, cx);
                v.click(A::Ask, w, cx);
            } else {
                v.click(A::AgentAudio("single".into()), w, cx);
                let spoken = Spoken::new("Add a task".into(), Some(vec![0; 24_000]));
                v.dispatch_spoken(
                    4_000,
                    Destination::Command,
                    spoken,
                    v.voice_target(cx),
                    w,
                    cx,
                )
                .unwrap();
            }
        });
        f.until(cx, idle);
        if attempt == FirstTurn::RejectedVoice {
            act(&f, cx, |v, w, cx| {
                let (_, feedback) = v.session.command_feedback.as_ref().unwrap();
                assert!(feedback.starts_with("Nothing heard"), "{feedback}");
                assert_eq!(v.action_count(), 0);
                v.click(A::AgentAudio("off".into()), w, cx);
            });
            f.until(cx, idle);
        }
        Some(f.rt.block_on(script).unwrap())
    };
    let pending = matches!(attempt, FirstTurn::SnapshotTimeout | FirstTurn::LostStart);
    for (search, line, background) in [
        ("cached", LATER, pending),
        ("live", "[00:20] Ada · Good", false),
    ] {
        let mut resumed = reconnect(search, cx);
        let script = f.rt.spawn(async move {
            resumed.respond("config/read", json!({"config":{}})).await;
            let req = resumed.receive().await.unwrap();
            assert_eq!(req["method"], "thread/resume");
            assert_eq!(req["params"]["threadId"], "b");
            let mut result = started(&req["params"]["cwd"]);
            result["thread"]["id"] = json!("b");
            resumed.send(json!({"id":req["id"],"result":result})).await;
            resumed
                .respond("mcpServerStatus/list", json!({"data":[],"nextCursor":null}))
                .await;
            let p = resumed
                .respond("turn/start", json!({"turn":{"id":"next"}}))
                .await;
            assert_eq!(p["threadId"], "b");
            finish_replacement(&mut resumed, "next", Some(update(json!({})))).await;
            (resumed, p)
        });
        f.until(cx, idle);
        if let Some(mut old) = previous {
            assert!(f.rt.block_on(old.receive()).is_none());
        }
        act(&f, cx, |v, _, cx| say(v, line, 60_000, cx));
        update_now(&f, cx);
        f.until(cx, idle);
        let (server, p) = f.rt.block_on(script).unwrap();
        previous = Some(server);
        assert_eq!(
            message(&p).contains("Meeting background"),
            background,
            "{}",
            message(&p)
        );
        assert_eq!(message(&p).contains("40 trays of salmn"), background);
        assert!(message(&p).contains(line));
        assert_eq!(state(&p)["captions"].as_array().unwrap().len(), 1);
    }
    assert_eq!(agent.covered().len(), 5);
    end(&f, cx, agent);
    assert!(f.rt.block_on(previous.unwrap().receive()).is_none());
}

#[gpui_kit::test]
fn final_retry_skips_background_after_an_acknowledged_start(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) =
        record_with_persistence(cx, AgentAudio::Off, false);
    let mut old = attach(&f, &agent, context.path());
    let (client, stream) = duplex(1 << 20);
    let mut next = peer(stream);
    let script = f.rt.spawn(async move {
        old.temporary_or_resume(false).await;
        old.begin("live").await;
        old.answer("live", &update(json!({"note_ops":note("40 trays.")})), 100)
            .await;
        assert!(old.receive().await.is_none());
        next.temporary_or_resume(false).await;
        let p = next.begin("final").await;
        assert!(message(&p).starts_with("### Recording stopped"));
        assert!(message(&p).contains("40 trays of salmn"));
        next.answer("final", "{}", 100).await;
        let p = next.begin("retry").await;
        assert!(message(&p).starts_with("### Recording stopped"));
        assert!(
            !message(&p).contains("Meeting background"),
            "{}",
            message(&p)
        );
        next.answer("retry", &update(json!({"note_ops":complete_note()})), 200)
            .await;
        assert!(next.receive().await.is_none());
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, idle);
    f.rt.block_on(agent.replace_on_reconnect(client));
    act(&f, cx, |v, w, cx| {
        v.click(A::AgentSearch("live".into()), w, cx)
    });
    f.until(cx, idle);
    stop(&f, cx);
    f.rt.block_on(script).unwrap();
    let summary = store::document(&dir).unwrap().summary;
    let (overview, details) = store::note_parts(&summary);
    let (tldr, note) = store::note_layers(overview);
    assert!(tldr.contains("40 trays.") && note.contains("Salmon ordered."));
    assert!(details.contains("00:01 · Ada"));
}

#[gpui_kit::test]
fn replacement_context_reaches_the_first_question_command_or_update(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::desktop::talk::Destination;
    for action in ["ask", "command", "update", "stall"] {
        let (Recording { f, dir, context }, agent) =
            record_with_persistence(cx, AgentAudio::Single, false);
        let (mut lines, mut rows) = backlog(&dir);
        rows[0].manual_edit = Some("Revised first item".into());
        lines[0] = "[00:00] Ada · Revised first item".into();
        lines[1] = format!("[00:00] {} · Order 2", crate::live::MUTED);
        rows[3].private_audio = true;
        let mut old = attach(&f, &agent, context.path());
        let (client, stream) = duplex(1 << 20);
        let mut next = peer(stream);
        let script = f.rt.spawn(async move {
            old.temporary_or_resume(false).await;
            old.respond("turn/start",json!({"turn":{"id":"first"}})).await;
            old.answer("first",&update(json!({"note_ops":complete_note(),"board_ops":[
                {"op":"create_topic","title":"Food","summary":null,"ref":"new-1"},
                {"op":"add_fact","topic_id":"new-1","kind":"decision","text":"Confirmed lunch","turn_id":5,
                    "quote":"Order 5","replaces_entry_id":null,"owner":null,"deadline":null}
            ]})),100).await;
            if action == "stall" {
                for (id, clip) in [("late",23),("again",24)] {
                    old.speech(id, &[clip]).await;
                    old.miss_deadline(id, clip*100).await;
                }
            }
            assert!(old.receive().await.is_none());
            next.temporary_or_resume(false).await;
            let p = next.speech("replacement", if action == "stall" { &[23,24] } else { &[] }).await;
            let snapshot = state(&p);
            assert!(message(&p).contains("Order 5\n"), "{action}: {}",message(&p));
            assert!(message(&p).contains("Revised first item"));
            for omitted in ["Order 1\n","Order 2\n","Order 4\n"] {
                assert!(!message(&p).contains(omitted), "{action}: {omitted}");
            }
            assert_eq!(snapshot["note"]["sections"][0]["markdown"], "Salmon ordered.");
            let fact = &snapshot["topics"][0]["facts"][0];
            assert_eq!(fact["text"], "Confirmed lunch");
            assert!(fact["entry_id"].as_str().is_some_and(|id| !id.is_empty()));
            next.answer("replacement", &update(json!({"answer":"Lunch."})),100).await;
            if action=="stall" {
                let p = next.begin("question").await;
                assert!(message(&p).contains("What was order 5?"));
                assert!(!p["additionalContext"].to_string().contains("Order 4"));
                next.answer("question",&update(json!({"answer":"Lunch."})),200).await;
            }
            assert!(next.receive().await.is_none());
        });
        spin(&f);
        f.rt.block_on(agent.replace_on_reconnect(client));
        let counts: &[usize] = if action == "stall" {
            &[22, 23, 24]
        } else {
            &[24]
        };
        for &count in counts {
            act(&f, cx, |v, _, cx| {
                v.update_captions(lines[..count].join("\n"), rows[..count].to_vec(), cx)
            });
            update_now(&f, cx);
            f.until(cx, idle);
        }
        if action != "stall" {
            act(&f, cx, |v, w, cx| {
                v.click(A::AgentSearch("live".into()), w, cx)
            });
            f.until(cx, idle);
        }
        if action == "stall" {
            act(&f, cx, |v, w, cx| v.automate(Duration::ZERO, w, cx));
            f.until(cx, idle);
        }
        act(&f, cx, |v, w, cx| match action {
            "ask" | "stall" => {
                v.set("question", "What was order 5?", w, cx);
                v.click(A::Ask, w, cx);
            }
            "command" => v
                .dispatch_voice(
                    1000,
                    Destination::Command,
                    "Review lunch.".into(),
                    v.voice_target(cx),
                    w,
                    cx,
                )
                .unwrap(),
            _ => {
                v.session.refresh_board = true;
                v.request("memory", w, cx).unwrap();
            }
        });
        f.until(cx, idle);
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn stalled_audio_skip_defers_large_review_to_stop_without_reconnecting(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (Recording { f, dir, context }, agent) =
        record_with_persistence(cx, AgentAudio::Single, false);
    let (lines, rows) = backlog(&dir);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.temporary_or_resume(false).await;
        let all = (1..=24).filter(|id| *id != 4).collect::<Vec<_>>();
        server.speech("skip", &all).await;
        server.respond("turn/interrupt", json!({})).await;
        server.finish("skip", "interrupted").await;
        for (i, batch) in all.chunks(8).enumerate() {
            let turn = format!("drain{i}");
            let p = server.speech(&turn, &[]).await;
            assert_eq!(state(&p)["review_clips"], json!(batch));
            assert_eq!(state(&p)["note_due"], i != 1);
            server
                .answer(
                    &turn,
                    &update(json!({"note_ops":complete_note()})),
                    (i as u64 + 1) * 100,
                )
                .await;
        }
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, _, cx| {
        v.update_captions(lines.join("\n"), rows, cx)
    });
    update_now(&f, cx);
    f.until(cx, |_| agent.running());
    assert!(agent.skip(false));
    f.until(cx, idle);
    assert!(!agent.delayed());
    assert_eq!(
        agent.automatic_update(std::time::Instant::now()),
        (false, false)
    );
    stop(&f, cx);
    f.rt.block_on(script).unwrap();
    assert_eq!(agent.listened().len(), 23);
    assert_eq!(f.rt.block_on(agent.reconnections()), 0);
}

#[gpui_kit::test]
fn stalled_audio_retries_rejected_last_review_in_silence(cx: &mut gpui_kit::TestAppContext) {
    drain_stalled_audio(cx, false, true);
}

fn drain_stalled_audio(cx: &mut gpui_kit::TestAppContext, stop_midway: bool, reject_last: bool) {
    let (Recording { f, dir, context }, agent) =
        record_with_persistence(cx, AgentAudio::Single, false);
    let (lines, rows) = backlog(&dir);
    let mut old = attach(&f, &agent, context.path());
    let (client, stream) = duplex(1 << 20);
    let mut next = peer(stream);
    let (replacement, server) = duplex(1 << 20);
    let mut replacement_server = Some(server);
    let script = f.rt.spawn(async move {
        old.temporary_or_resume(false).await;
        old.speech("first", &[1]).await;
        old.answer("first", &update(json!({})), 100).await;
        old.speech("miss", &(2..=20).filter(|id| *id != 4).collect::<Vec<_>>())
            .await;
        old.miss_deadline("miss", 200).await;
        let p = old.speech("again", &[]).await;
        assert_eq!(state(&p)["review_clips"], json!([2, 3, 5, 6, 7, 8, 9, 10]));
        old.miss_deadline("again", 300).await;
        assert!(old.receive().await.is_none());
        next.temporary_or_resume(false).await;
        for (i, range) in [5..=12, 13..=20, 21..=24].into_iter().enumerate() {
            let turn = format!("drain{i}");
            let ids = range.collect::<Vec<_>>();
            if stop_midway && i == 1 {
                let lost = next.receive().await.unwrap();
                assert_eq!(clips(&lost["params"]), ids);
                assert_eq!(state(&lost["params"])["note_due"], false);
                // Lose the transport before the start acknowledgment.
                next = peer(replacement_server.take().unwrap());
                next.temporary_or_resume(false).await;
            }
            let p = next.speech(&turn, &ids).await;
            assert!(state(&p)["review_clips"].is_null());
            assert_eq!(state(&p)["note_due"], i != 1, "{turn}, stop={stop_midway}");
            if i == 0 {
                assert!(message(&p).contains("Order 24"));
            }
            let ops = match i {
                0 => complete_note(),
                2 if reject_last => {
                    json!([{"op":"remove_section","layer":"note","section_id":"missing"}])
                }
                _ => json!([]),
            };
            next.answer(
                &turn,
                &update(json!({"note_ops":ops})),
                100 * (i as u64 + 1),
            )
            .await;
        }
        if reject_last {
            let p = next.begin("retry").await;
            assert_eq!(state(&p)["note_due"], true);
            assert!(state(&p)["last_results"]["note_ops"].is_array());
            next.answer(
                "retry",
                &update(json!({"note_ops":note("Reviewed after refusal.")})),
                400,
            )
            .await;
        }
        if let Some(req) = next.receive().await {
            assert!(stop_midway);
            assert_eq!(req["method"], "turn/start");
            let p = &req["params"];
            assert!(clips(p).is_empty());
            assert_eq!(p["effort"], "medium", "{}", message(p));
            next.send(json!({"id":req["id"], "result":{"turn":{"id":"final"}}}))
                .await;
            next.answer("final", &update(json!({})), 400).await;
            assert!(next.receive().await.is_none());
        }
    });
    spin(&f);
    f.rt.block_on(agent.replace_on_reconnect(client));
    for count in [1, 20, 23] {
        act(&f, cx, |v, _, cx| {
            v.update_captions(lines[..count].join("\n"), rows[..count].to_vec(), cx)
        });
        update_now(&f, cx);
        f.until(cx, idle);
    }
    // Two previously sent clips became ineligible before reconnection.
    act(&f, cx, |v, _, cx| {
        let mut rows = rows.clone();
        rows[1].manual_edit = Some("Revised".into());
        let mut lines = lines.clone();
        lines[1] = "[00:00] Ada · Revised".into();
        lines[2] = format!("[00:01] {} · Order 3", crate::live::MUTED);
        let text = lines.join("\n");
        store::recover_transcript(&dir, &text).unwrap();
        store::save_turns(&dir, &rows).unwrap();
        v.update_captions(text, rows, cx);
    });
    for last in [12, 20, 24] {
        act(&f, cx, |v, w, cx| {
            v.meter["ms"] = json!(40_000 + last * 100);
            v.automate(Duration::ZERO, w, cx);
            assert!(v.streams.contains_key("memory"), "through {last}");
        });
        f.until(cx, idle);
        assert!(agent.covered().contains(&23));
        act(&f, cx, |v, _, _| {
            assert_eq!(
                v.session.drafts.updated_ms,
                Some(if last == 24 && !reject_last {
                    42_400
                } else {
                    41_200
                })
            );
        });
        assert_eq!(
            agent.listened(),
            std::iter::once(1).chain(5..=last).collect()
        );
        if stop_midway {
            f.rt.block_on(agent.replace_on_reconnect(replacement));
            stop(&f, cx);
            assert_eq!(agent.listened(), std::iter::once(1).chain(5..=24).collect());
            assert_eq!(f.rt.block_on(agent.reconnections()), 2);
            f.rt.block_on(script).unwrap();
            return;
        }
    }
    if reject_last {
        silent_tick(&f, cx, 92_399, false);
        silent_tick(&f, cx, 92_400, true);
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert_eq!(v.session.drafts.updated_ms, Some(92_400));
            assert!(
                v.session
                    .drafts
                    .ready
                    .as_ref()
                    .unwrap()
                    .text
                    .contains("Reviewed after refusal.")
            );
        });
        silent_tick(&f, cx, 600_000, false);
    }
    act(&f, cx, |v, w, cx| {
        v.automate(Duration::ZERO, w, cx);
        assert!(v.streams.is_empty());
    });
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn adaptive_text_steer_leaves_the_clip_for_stop_even_when_refused(
    cx: &mut gpui_kit::TestAppContext,
) {
    for (accepted, unanswered) in [(true, false), (false, false), (true, true)] {
        let (Recording { f, dir, context }, agent) =
            record_with_options(cx, AgentAudio::Single, true, true);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let script=f.rt.spawn(async move{
            server.persist().await;
            let p=server.respond("turn/start",json!({"turn":{"id":"a"}})).await;
            assert_eq!(clips(&p),[1,2]);
            let steer=server.receive().await.unwrap();
            assert_eq!(steer["method"],"turn/steer");
            assert!(message(&steer["params"]).contains("Ben brings the rice"));
            assert_eq!(steer["params"]["input"].as_array().unwrap().len(),1);
            if accepted {
                server.send(json!({"id":steer["id"],"result":{"turnId":"a"}})).await;
            } else {
                server.send(json!({"id":steer["id"],"error":{"code":-32600,"message":"no active turn to steer"}})).await;
            }
            server.answer("a",&live_update(false,json!([])),100).await;
            let p=server.respond("turn/start",json!({"turn":{"id":"b"}})).await;
            assert_eq!(clips(&p),[3]);
            if unanswered {
                server.finish("b","completed").await;
            }else{
                server.answer("b",&live_update(false,complete_note()),200).await;
            }
            while let Some(req)=server.receive().await {
                if req["method"]=="turn/start" {
                    assert_eq!(req["params"]["outputSchema"],agent_tools::update());
                    if unanswered {
                        assert_eq!(clips(&req["params"]),Vec::<u64>::new());
                        assert_eq!(state(&req["params"])["review_clips"],json!([3]));
                    }
                    server.send(json!({"id":req["id"],"result":{"turn":{"id":"stop"}}})).await;
                    server.answer("stop",&update(json!({"note_ops":complete_note()})),300).await;
                }else{server.send(json!({"id":req["id"],"result":{}})).await;}
            }
        });
        spin(&f);
        act(&f, cx, |v, _, cx| reveal(v, 2, cx));
        update_now(&f, cx);
        f.until(cx, |v| v.agent().unwrap().running());
        act(&f, cx, |v, w, cx| {
            reveal(v, 3, cx);
            v.click(A::Hint, w, cx);
            v.automate(Duration::ZERO, w, cx);
        });
        stop(&f, cx);
        assert_eq!(agent.covered().len(), 3);
        if unanswered {
            assert!(
                agent
                    .replay_events()
                    .iter()
                    .any(|(_, e)| e["event"] == "accepted" && e["recovered"] == json!([3]))
            );
        }
        drop(agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn adaptive_stages_only_between_turns_and_flushes_on_silence_refusal_or_stop(
    cx: &mut gpui_kit::TestAppContext,
) {
    for case in [
        "local",
        "refused",
        "stop",
        "cloud",
        "muted",
        "switch",
        "expired",
        "disconnected",
        "priority",
    ] {
        let (Recording { f, dir, context }, agent) =
            record_with_options(cx, AgentAudio::Single, true, true);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let script = f.rt.spawn(async move {
            let config = server.persist().await;
            assert_eq!(
                config["config"]["model_auto_compact_token_limit"],
                crate::pricing::LONG_CONTEXT_INPUT
            );
            assert!(
                config["developerInstructions"]
                    .as_str()
                    .unwrap()
                    .contains("hint_ops first")
            );
            let p = server
                .respond("turn/start", json!({"turn":{"id":"a"}}))
                .await;
            assert_eq!(clips(&p), [1, 2]);
            assert_eq!(
                p["outputSchema"]["required"],
                json!([
                    "hint_ops",
                    "board_ops",
                    "transcript_ops",
                    "note_ops",
                    "collect"
                ])
            );
            server
                .answer("a", &live_update(true, complete_note()), 100)
                .await;
            let req = server.receive().await.unwrap();
            assert_eq!(req["method"], "thread/inject_items");
            let content = &req["params"]["items"][0]["content"];
            assert_eq!(content[1]["type"], "input_audio");
            assert!(
                content[1]["audio_url"]
                    .as_str()
                    .unwrap()
                    .starts_with("data:audio/wav;base64,")
            );
            if case == "refused" {
                server
                    .send(json!({"id":req["id"],"error":{"code":-32601,"message":"unsupported"}}))
                    .await;
            } else {
                server.send(json!({"id":req["id"],"result":{}})).await;
            }
            if matches!(case, "muted" | "switch") {
                assert!(server.receive().await.is_none());
                return;
            }
            let p = server
                .respond("turn/start", json!({"turn":{"id":"b"}}))
                .await;
            assert!(message(&p).contains("Ben brings the rice"));
            assert_eq!(clips(&p), if case == "refused" { vec![3] } else { vec![] });
            server
                .answer("b", &live_update(false, json!([])), 200)
                .await;
            while let Some(req) = server.receive().await {
                if req["method"] == "turn/start" {
                    assert_eq!(req["params"]["outputSchema"], agent_tools::update());
                    server
                        .send(json!({"id":req["id"],"result":{"turn":{"id":"stop"}}}))
                        .await;
                    server
                        .answer("stop", &update(json!({"note_ops":complete_note()})), 300)
                        .await;
                } else {
                    server.send(json!({"id":req["id"],"result":{}})).await;
                }
            }
        });
        spin(&f);
        let mut captions = crate::live::Captions::default();
        captions.connected[1] = true;
        if case != "local" {
            captions.agent_activity = Some(Default::default());
        }
        let mut local = crate::cohere::ReplayActivity::default();
        let mut packet =
            |v: &mut Desktop, captions: &mut crate::live::Captions, end: u64, level: i16| {
                let p = crate::audio::Packet {
                    source: 1,
                    ms: end - 50,
                    pcm: vec![level; 1200],
                };
                if let Some(activity) = &mut captions.agent_activity {
                    activity.observe(&p, true);
                } else {
                    captions.remote_processed = Some(end);
                    if local.observe(&p) {
                        captions.remote_speech_end = Some(end);
                    }
                    v.meter["remote_processed"] = json!(captions.remote_processed);
                    v.meter["remote_speech_end"] = json!(captions.remote_speech_end);
                }
                let now = if case == "local" { end + 2000 } else { end };
                v.meter["ms"] = json!(now);
                v.meter["agent_speaking"] = json!(captions.agent_speaking(now));
            };
        act(&f, cx, |v, w, cx| {
            reveal(v, 2, cx);
            v.session.urgent = false;
            v.session.listening_due = 100_000;
            packet(v, &mut captions, 40_000, 500);
            v.automate(Duration::ZERO, w, cx);
            assert!(v.streams.contains_key("memory"));
        });
        f.until(cx, idle);
        assert_eq!(agent.covered().len(), 2);
        act(&f, cx, |v, w, cx| {
            reveal(v, 3, cx);
            v.automate(Duration::ZERO, w, cx);
            assert!(v.streams.is_empty());
        });
        f.until(cx, idle);
        assert_eq!(agent.covered().len(), 2);
        assert!(!agent.listened().contains(&3));
        if case == "switch" {
            act(&f, cx, |v, w, cx| {
                v.click(A::AgentAudio("ephemeral".into()), w, cx)
            });
            f.until(cx, idle);
            let mut lane = attach_lane(&f, &agent);
            let editor = f.rt.spawn(async move {
                lane.isolate().await;
                let p = lane
                    .respond("turn/start", json!({"turn":{"id":"correction"}}))
                    .await;
                assert_eq!(lane_clips(&p), [3]);
                lane.finish("correction", "completed").await;
                assert!(lane.receive().await.is_none());
            });
            spin(&f);
            act(&f, cx, |v, w, cx| {
                assert!(v.drive_editor(w, cx), "staged clip still needs a review")
            });
            f.until(cx, idle);
            act(&f, cx, |v, w, cx| assert!(!v.drive_editor(w, cx)));
            assert!(
                agent
                    .replay_events()
                    .iter()
                    .any(|(_, e)| e["event"] == "accepted"
                        && e["task"] == "corrections"
                        && e["audio"] == json!([3]))
            );
            end(&f, cx, agent);
            f.rt.block_on(script).unwrap();
            f.rt.block_on(editor).unwrap();
            continue;
        }
        if case == "muted" {
            act(&f, cx, |v, w, cx| {
                let mut lines = (*v.lines).clone();
                lines[2] = format!("[00:09] {} · …", crate::live::MUTED);
                v.update_captions(lines.join("\n"), v.turns.clone(), cx);
                assert!(!v.collect_speech(w, cx));
                assert!(agent.collecting(|_| true).unwrap().is_empty());
            });
            end(&f, cx, agent);
            f.rt.block_on(script).unwrap();
            continue;
        }
        if case != "stop" {
            act(&f, cx, |v, w, cx| {
                match case {
                    "cloud" | "local" => {
                        if case == "local" {
                            v.click(A::Pause, w, cx);
                            assert!(v.paused);
                            v.meter["agent_speaking"] = json!(false);
                            v.automate(Duration::ZERO, w, cx);
                            assert!(v.streams.is_empty());
                            v.click(A::Pause, w, cx);
                            assert!(!v.paused);
                        }
                        // A single quiet packet between words keeps the batch
                        // open. Only 15 quiet packets after the new voice end it.
                        for i in 1..=17 {
                            packet(
                                v,
                                &mut captions,
                                40_000 + i * 50,
                                if i == 2 { 500 } else { 0 },
                            );
                            if i < 17 {
                                v.automate(Duration::ZERO, w, cx);
                                assert!(v.streams.is_empty(), "{case} packet {i}");
                            }
                        }
                    }
                    "expired" => {
                        v.meter["ms"] = json!(40_750);
                        v.meter["agent_speaking"] = json!(captions.agent_speaking(40_750));
                    }
                    "disconnected" => {
                        captions.connected[1] = false;
                        v.meter["agent_speaking"] = json!(captions.agent_speaking(40_000));
                    }
                    "priority" => v.session.hint_requested = true,
                    _ => {}
                }
                v.automate(Duration::ZERO, w, cx);
                assert!(v.streams.contains_key("memory"), "{case}");
            });
            f.until(cx, idle);
        }
        stop(&f, cx);
        assert_eq!(agent.covered().len(), 3);
        assert!(agent.listened().contains(&3));
        drop(agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn adaptive_previews_the_hint_before_board_and_coalesces_busy_arrivals(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (Recording { f, dir, context }, agent) =
        record_with_options(cx, AgentAudio::Single, true, true);
    capture(&dir);
    let mut server = attach(&f, &agent, context.path());
    let (go, wait) = tokio::sync::oneshot::channel::<()>();
    let script = f.rt.spawn(async move {
        server.persist().await;
        let p = server
            .respond("turn/start", json!({"turn":{"id":"a"}}))
            .await;
        assert_eq!(clips(&p), [1]);
        let hints = everything()["hint_ops"].take();
        server
            .item(
                "started",
                "a",
                json!({"type":"agentMessage","id":"early","phase":"final_answer"}),
            )
            .await;
        server
            .delta("a", "early", &format!("{{\"hint_ops\":{hints}"))
            .await;
        wait.await.unwrap();
        let mut reply: Value = serde_json::from_str(&live_update(false, json!([]))).unwrap();
        reply["hint_ops"] = hints;
        server.answer("a", &reply.to_string(), 100).await;
        let p = server
            .respond("turn/start", json!({"turn":{"id":"b"}}))
            .await;
        assert_eq!(clips(&p), [2, 3]);
        server
            .answer("b", &live_update(false, complete_note()), 200)
            .await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, w, cx| {
        reveal(v, 1, cx);
        v.session.hint_requested = true;
        v.request("memory", w, cx).unwrap();
    });
    f.until(cx, |v| v.hints.iter().any(|h| !h.hidden));
    act(&f, cx, |v, w, cx| {
        assert!(agent.running());
        for n in [2, 3] {
            reveal(v, n, cx);
            v.automate(Duration::ZERO, w, cx);
        }
    });
    go.send(()).unwrap();
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| v.automate(Duration::ZERO, w, cx));
    f.until(cx, idle);
    assert_eq!(agent.covered().len(), 3);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn changing_audio_mode_retries_pending_work_with_a_fresh_budget(cx: &mut gpui_kit::TestAppContext) {
    // Switch with an update still in flight, or with a pending retry.
    for (mode, misses) in [("off", 0), ("ephemeral", 0), ("off", 4), ("ephemeral", 5)] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Single);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let (blocked, ready) = tokio::sync::oneshot::channel();
        let (release, wait) = tokio::sync::oneshot::channel();
        let script = f.rt.spawn(async move {
            server.persist().await;
            if misses == 0 {
                let request = server.receive().await.unwrap();
                assert_eq!(request["method"], "turn/start");
                assert_eq!(clips(&request["params"]), [1, 2, 3]);
                blocked.send(()).unwrap();
                wait.await.unwrap();
                server
                    .send(
                        json!({"id":request["id"],"error":{"code":-32001,"message":"offline",
                    "data":{"codexErrorInfo":"serverOverloaded"}}}),
                    )
                    .await;
            }
            for _ in 0..misses {
                let p = server.refuse_update("serverOverloaded").await;
                assert_eq!(clips(&p), [1, 2, 3]);
            }
            for _ in 0..2 {
                let p = server.refuse_update("serverOverloaded").await;
                assert!(clips(&p).is_empty());
                assert!(message(&p).contains("40 trays"));
            }
            let p = server.speech("accepted", &[]).await;
            assert!(message(&p).contains("Ben brings the rice"));
            server.answer("accepted", &update(json!({})), 100).await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        update_now(&f, cx);
        if misses == 0 {
            f.rt.block_on(ready).unwrap();
            act(&f, cx, |v, w, cx| {
                assert!(v.streams.contains_key("memory"));
                v.click(A::AgentAudio(mode.into()), w, cx);
                assert_ne!(v.prefs.agent_audio, AgentAudio::Single);
            });
            release.send(()).unwrap();
        } else {
            f.until(cx, idle);
            for _ in 1..misses {
                act(&f, cx, |v, _, _| {
                    v.session.retry_analysis_at = Some(std::time::Instant::now())
                });
                silent_tick(&f, cx, 40_000, true);
                f.until(cx, idle);
            }
            act(&f, cx, |v, w, cx| {
                let at = v.session.retry_analysis_at.unwrap();
                v.click(A::AgentAudio("single".into()), w, cx);
                assert_eq!(v.session.retry_analysis_at, Some(at));
                assert_eq!(v.session.analysis_misses, misses);
                let live = v.session.drafts.agent.as_ref().unwrap();
                assert_eq!(live.retry_after_turn, (misses == 5).then_some(3));
            });
            f.until(cx, idle);
            act(&f, cx, |v, w, cx| {
                v.click(A::AgentAudio(mode.into()), w, cx)
            });
        }
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert_eq!(v.session.analysis_misses, 0);
            assert!(v.session.retry_analysis_at.unwrap() <= std::time::Instant::now());
            let live = v.session.drafts.agent.as_ref().unwrap();
            assert!(live.retry_after_turn.is_none());
        });
        let lane = (mode == "ephemeral").then(|| {
            let mut lane = attach_lane(&f, &agent);
            let script = f.rt.spawn(async move {
                lane.isolate().await;
                let p = lane
                    .respond("turn/start", json!({"turn":{"id":"edit"}}))
                    .await;
                assert_eq!(lane_clips(&p), [1, 2, 3]);
                lane.finish("edit", "completed").await;
                assert!(lane.receive().await.is_none());
            });
            act(&f, cx, |v, w, cx| assert!(v.drive_editor(w, cx)));
            f.until(cx, idle);
            script
        });
        for delay in [5, 10] {
            let before = std::time::Instant::now();
            silent_tick(&f, cx, 40_000, true);
            f.until(cx, idle);
            act(&f, cx, |v, _, cx| {
                assert_eq!(v.hint_status(cx), "Retrying");
                assert_eq!(v.session.analysis_misses, if delay == 5 { 1 } else { 2 });
                assert!(
                    v.session.retry_analysis_at.unwrap() >= before + Duration::from_secs(delay)
                );
                v.session.retry_analysis_at = Some(before);
            });
        }
        silent_tick(&f, cx, 40_000, true);
        f.until(cx, idle);
        assert_eq!(agent.covered(), [1, 2, 3].into());
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
        if let Some(lane) = lane {
            f.rt.block_on(lane).unwrap();
        }
    }
}

#[gpui_kit::test]
fn saved_thread_hears_only_speech_processed_as_audio(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    capture(&dir);
    let mut server = attach(&f, &agent, context.path());
    let mut lane = attach_lane(&f, &agent);
    let lane = f.rt.spawn(async move {
        lane.isolate().await;
        // Without the 2-lane mode the lane ends without a turn.
        assert!(lane.receive().await.is_none());
    });
    let steps = [
        // Mode, captions on screen, reported capability and clips.
        ("off", 1, "text", vec![]),
        ("single", 1, "attached", vec![]),
        ("single", 2, "attached", vec![2]),
        ("single", 2, "attached", vec![]),
        ("off", 3, "text", vec![]),
        ("single", 3, "attached", vec![]),
        ("ephemeral", 3, "separate", vec![]),
    ];
    let expected = steps.clone();
    let script = f.rt.spawn(async move {
        server.persist().await;
        for (i, (mode, _, audio, heard)) in expected.into_iter().enumerate() {
            let turn = format!("t{i}");
            let p = server
                .respond("turn/start", json!({"turn":{"id":turn}}))
                .await;
            assert_eq!(p["threadId"], "a");
            assert_eq!(capabilities(&p)["audio"], audio, "{i} {mode}");
            assert_eq!(clips(&p), heard, "{i} {mode}");
            server.answer(&turn, &update(json!({})), 100).await;
        }
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    for (mode, count, ..) in steps {
        act(&f, cx, |v, w, cx| {
            v.click(A::AgentAudio(mode.into()), w, cx);
            reveal(v, count, cx);
            // Keep the audio lane idle. This test follows the main thread.
            if let Some(editor) = v.session.drafts.agent.as_mut().unwrap().editor.as_mut() {
                editor.seen.extend([1, 2, 3]);
            }
            v.session.refresh_board = true;
            v.request("memory", w, cx).unwrap();
        });
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert!(v.message.is_empty(), "{}", v.message)
        });
    }
    end(&f, cx, agent);
    f.rt.block_on(async {
        script.await.unwrap();
        lane.await.unwrap();
    });
}

#[gpui_kit::test]
fn speech_reviewed_by_the_audio_lane_stays_out_of_a_replacement_thread(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
    capture(&dir);
    let mut server = attach(&f, &agent, context.path());
    let mut lane = attach_lane(&f, &agent);
    let lane = f.rt.spawn(async move {
        lane.isolate().await;
        let p = lane
            .respond("turn/start", json!({"turn":{"id":"e1"}}))
            .await;
        let batch: Value = serde_json::from_str(message(&p)).unwrap();
        assert_eq!(batch["audio_map"].as_array().unwrap().len(), 2);
        lane.finish("e1", "completed").await;
        assert!(lane.receive().await.is_none());
    });
    let script = f.rt.spawn(async move {
        server.persist().await;
        let p = server.begin("first").await;
        assert_eq!(capabilities(&p)["audio"], "attached");
        assert!(clips(&p).is_empty());
        server.answer("first", &update(json!({})), 100).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, w, cx| {
        reveal(v, 2, cx);
        assert!(v.drive_editor(w, cx));
    });
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        v.click(A::AgentAudio("single".into()), w, cx);
        v.request("memory", w, cx).unwrap();
    });
    f.until(cx, idle);
    let (client, stream) = duplex(1 << 20);
    let (reader, writer) = split(client);
    let mut server = peer(stream);
    let replaced = f.rt.spawn(async move {
        server.respond("config/read", json!({"config":{}})).await;
        let request = server.receive().await.unwrap();
        assert_eq!(request["method"], "thread/resume");
        server
            .send(json!({"id":request["id"],"error":{"code":-32600,
                "message":"no rollout found for thread id a"}}))
            .await;
        server.persist().await;
        for (turn, heard) in [("refresh", vec![]), ("speech", vec![3])] {
            let p = server
                .respond("turn/start", json!({"turn":{"id":turn}}))
                .await;
            assert_eq!(clips(&p), heard, "{turn}");
            server.answer(turn, &update(json!({})), 100).await;
        }
        assert!(server.receive().await.is_none());
    });
    f.rt.block_on(agent.attach(reader, writer, context.path()))
        .unwrap();
    for count in [2, 3] {
        act(&f, cx, |v, w, cx| {
            reveal(v, count, cx);
            v.session.refresh_board = true;
            v.request("memory", w, cx).unwrap();
        });
        f.until(cx, idle);
    }
    end(&f, cx, agent);
    f.rt.block_on(async {
        lane.await.unwrap();
        script.await.unwrap();
        replaced.await.unwrap();
    });
}

/// Turn IDs of the clips in a batch for the audio lane.
fn lane_clips(p: &Value) -> Vec<u64> {
    let batch: Value = serde_json::from_str(message(p)).unwrap();
    let map = batch["audio_map"].as_array().unwrap();
    map.iter().map(|m| m["turn_id"].as_u64().unwrap()).collect()
}

/// The lane loses its session, but not the record of what it reviewed.
#[gpui_kit::test]
fn speech_reviewed_before_the_audio_lane_failed_is_never_sent_again(
    cx: &mut gpui_kit::TestAppContext,
) {
    for single in [true, false] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let mut lane = attach_lane(&f, &agent);
        let failing = f.rt.spawn(async move {
            lane.isolate().await;
            let p = lane.respond("turn/start", json!({"turn":{"id":"e"}})).await;
            assert_eq!(lane_clips(&p), [1, 2]);
            lane.finish("e", "completed").await;
            let request = lane.receive().await.unwrap();
            assert_eq!(request["method"], "turn/start");
            assert_eq!(lane_clips(&request["params"]), [3]);
            lane.send(
                json!({"id":request["id"],"error":{"code":-32001,"message":"overloaded",
                "data":{"codexErrorInfo":"serverOverloaded"}}}),
            )
            .await;
        });
        let script = f.rt.spawn(async move {
            server.persist().await;
            if single {
                let p = server
                    .respond("turn/start", json!({"turn":{"id":"single"}}))
                    .await;
                assert_eq!(clips(&p), [3]);
                server.answer("single", &update(json!({})), 100).await;
            }
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        for n in [2, 3] {
            act(&f, cx, |v, w, cx| {
                reveal(v, n, cx);
                v.meter["ms"] = json!(n * 100_000);
                assert!(v.drive_editor(w, cx));
            });
            f.until(cx, idle);
        }
        f.rt.block_on(failing).unwrap();
        if single {
            act(&f, cx, |v, w, cx| {
                v.click(A::AgentAudio("single".into()), w, cx);
                v.request("memory", w, cx).unwrap();
            });
            f.until(cx, idle);
        } else {
            // The interface forgets the lane when the user leaves the mode.
            for mode in ["off", "ephemeral"] {
                act(&f, cx, |v, w, cx| {
                    v.click(A::AgentAudio(mode.into()), w, cx)
                });
                f.until(cx, idle);
            }
            let mut lane = attach_lane(&f, &agent);
            let again = f.rt.spawn(async move {
                lane.isolate().await;
                let p = lane.respond("turn/start", json!({"turn":{"id":"e"}})).await;
                assert_eq!(lane_clips(&p), [3]);
                lane.finish("e", "completed").await;
                assert!(lane.receive().await.is_none());
            });
            act(&f, cx, |v, w, cx| {
                v.meter["ms"] = json!(900_000);
                assert!(v.drive_editor(w, cx));
            });
            f.until(cx, idle);
            end(&f, cx, agent);
            f.rt.block_on(async {
                again.await.unwrap();
                script.await.unwrap();
            });
            continue;
        }
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

/// Captions around the new speech give the lane context, but no audio.
#[gpui_kit::test]
fn speech_processed_without_the_audio_lane_reaches_it_only_as_text(
    cx: &mut gpui_kit::TestAppContext,
) {
    for start in [AgentAudio::Off, AgentAudio::Single] {
        let (Recording { f, dir, context }, agent) = record(cx, start);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let script = f.rt.spawn(async move {
            server.persist().await;
            let p = server
                .respond("turn/start", json!({"turn":{"id":"first"}}))
                .await;
            let heard = if start == AgentAudio::Single {
                vec![1, 2]
            } else {
                vec![]
            };
            assert_eq!(clips(&p), heard);
            server.answer("first", &update(json!({})), 100).await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        act(&f, cx, |v, _, cx| reveal(v, 2, cx));
        update_now(&f, cx);
        f.until(cx, idle);
        let mut lane = attach_lane(&f, &agent);
        let listener = f.rt.spawn(async move {
            lane.isolate().await;
            let p = lane.respond("turn/start", json!({"turn":{"id":"e"}})).await;
            assert_eq!(lane_clips(&p), [3]);
            let batch: Value = serde_json::from_str(message(&p)).unwrap();
            let turns = batch["turns"].as_array().unwrap();
            let shown = turns.iter().map(|t| t["turn_id"].as_u64().unwrap());
            assert_eq!(shown.collect::<Vec<_>>(), [1, 2, 3]);
            lane.finish("e", "completed").await;
            assert!(lane.receive().await.is_none());
        });
        act(&f, cx, |v, w, cx| {
            v.click(A::AgentAudio("ephemeral".into()), w, cx)
        });
        f.until(cx, idle);
        act(&f, cx, |v, w, cx| {
            // Nothing new to hear yet.
            assert!(!v.drive_editor(w, cx));
            reveal(v, 3, cx);
            assert!(v.drive_editor(w, cx));
        });
        f.until(cx, idle);
        end(&f, cx, agent);
        f.rt.block_on(async {
            script.await.unwrap();
            listener.await.unwrap();
        });
    }
}

/// One request covers half a minute of speech. A long thread gives way to a new
/// one that hears only what comes next, and Stop waits for no batch to fill.
#[gpui_kit::test]
fn audio_lane_collects_batches_and_starts_over_before_its_thread_grows(
    cx: &mut gpui_kit::TestAppContext,
) {
    for (context, replaced) in [(59_000, false), (60_000, true)] {
        let (Recording { f, dir, .. }, agent) = record(cx, AgentAudio::Ephemeral);
        capture(&dir);
        let mut lane = attach_lane(&f, &agent);
        let (next, more) = tokio::sync::oneshot::channel::<Peer>();
        let script = f.rt.spawn(async move {
            lane.isolate().await;
            let p = lane.respond("turn/start", json!({"turn":{"id":"a"}})).await;
            assert_eq!(lane_clips(&p), [1, 2]);
            // A tool call takes two responses. Only the last one tells the size.
            let (one, both) = ([40_000, 0, 100], [40_000 + context - 200, 0, 300]);
            lane.usage("a", one, one).await;
            lane.usage("a", both, one).await;
            lane.finish("a", "completed").await;
            if replaced {
                assert!(lane.receive().await.is_none());
                lane = more.await.unwrap();
                lane.isolate().await;
            }
            let p = lane.respond("turn/start", json!({"turn":{"id":"b"}})).await;
            assert_eq!(lane_clips(&p), [3]);
            // The caption before it is context without a clip.
            let batch: Value = serde_json::from_str(message(&p)).unwrap();
            assert_eq!(batch["turns"].as_array().unwrap().len(), 3);
            lane.finish("b", "completed").await;
            assert!(lane.receive().await.is_none());
        });
        spin(&f);
        act(&f, cx, |v, w, cx| {
            reveal(v, 2, cx);
            for (ms, due) in [(9_000, false), (20_999, false), (21_000, true)] {
                v.meter["ms"] = json!(ms);
                assert_eq!(v.drive_editor(w, cx), due, "{ms}");
            }
        });
        f.until(cx, idle);
        if replaced {
            let _ = next.send(attach_lane(&f, &agent));
            spin(&f);
        }
        act(&f, cx, |v, w, cx| {
            reveal(v, 3, cx);
            v.meter["ms"] = json!(28_999);
            assert!(!v.drive_editor(w, cx));
            v.recording = false;
            v.session.finishing = true;
            assert!(v.drive_editor(w, cx), "Stop waited for a full batch");
        });
        f.until(cx, idle);
        act(&f, cx, |v, w, cx| {
            assert!(!v.drive_editor(w, cx));
            assert!(v.message.is_empty(), "{}", v.message);
            v.session.finishing = false;
        });
        assert_eq!(task(&dir, "corrections")["calls"], 2);
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

/// Text already covered these captions, so the single session will not hear
/// them. The audio lane sends its unfinished batch before it leaves.
#[gpui_kit::test]
fn audio_lane_finishes_its_batch_when_the_single_session_takes_over(
    cx: &mut gpui_kit::TestAppContext,
) {
    // A request can start with the switch, before the lane has noted what it owes.
    for (back, at_once) in [(false, false), (true, false), (false, true), (true, true)] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let script = f.rt.spawn(async move {
            server.persist().await;
            for (turn, heard) in [("text", vec![]), ("single", vec![3])] {
                let p = server
                    .respond("turn/start", json!({"turn":{"id":turn}}))
                    .await;
                assert_eq!(clips(&p), heard, "{turn}");
                server.answer(turn, &update(json!({})), 100).await;
            }
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        act(&f, cx, |v, w, cx| {
            reveal(v, 2, cx);
            v.meter["ms"] = json!(20_000);
            assert!(!v.drive_editor(w, cx));
        });
        update_now(&f, cx);
        f.until(cx, idle);
        act(&f, cx, |v, w, cx| {
            v.click(A::AgentAudio("single".into()), w, cx);
            reveal(v, 3, cx);
            if at_once {
                v.session.hint_due = None;
                v.session.urgent = false;
                v.request("memory", w, cx).unwrap();
                assert!(v.streams.contains_key("memory"));
            }
        });
        f.until(cx, idle);
        if !at_once {
            update_now(&f, cx);
            f.until(cx, idle);
        }
        if back {
            act(&f, cx, |v, w, cx| {
                // The user changes their mind, before or after the lane notes
                // what it owes.
                if !at_once {
                    v.sync_editor();
                }
                v.click(A::AgentAudio("ephemeral".into()), w, cx);
            });
            f.until(cx, idle);
        }
        let mut lane = attach_lane(&f, &agent);
        let listener = f.rt.spawn(async move {
            lane.isolate().await;
            let p = lane.respond("turn/start", json!({"turn":{"id":"e"}})).await;
            assert_eq!(lane_clips(&p), [1, 2]);
            // The meeting thread did not make this edit.
            let batch: Value = serde_json::from_str(message(&p)).unwrap();
            let reply = lane
                .call(
                    "e",
                    "transcript_patch",
                    json!({"base_rev":batch["transcript_rev"],"ops":[
                        {"op":"correct","turn_id":1,"heard":"salmn","likely":"salmon","reason":"clip","confidence":0.99}
                    ]}),
                )
                .await;
            assert_eq!(reply["status"], "ok", "{reply}");
            assert!(reply.get("captions").is_none(), "{reply}");
            lane.finish("e", "completed").await;
            assert!(lane.receive().await.is_none());
        });
        spin(&f);
        act(&f, cx, |v, w, cx| {
            if back {
                assert!(!v.drive_editor(w, cx));
                v.meter["ms"] = json!(30_000);
            }
            assert!(v.drive_editor(w, cx));
        });
        f.until(cx, idle);
        act(&f, cx, |v, w, cx| {
            v.meter["ms"] = json!(90_000);
            assert!(!v.drive_editor(w, cx));
            assert_eq!(v.audio_lane(), back);
        });
        end(&f, cx, agent);
        f.rt.block_on(async {
            script.await.unwrap();
            listener.await.unwrap();
        });
    }
}

/// The single session holds a clip that it has not answered yet. A switch back
/// sends the audio lane only what that session never hears.
#[gpui_kit::test]
fn audio_lane_leaves_the_clips_of_a_running_single_turn_alone(cx: &mut gpui_kit::TestAppContext) {
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum End {
        Answered,
        Skipped,
        Stopped,
    }
    for ending in [End::Answered, End::Skipped, End::Stopped] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let (go, wait) = tokio::sync::oneshot::channel::<()>();
        let script = f.rt.spawn(async move {
            server.persist().await;
            server.begin("text").await;
            server.answer("text", &update(json!({})), 100).await;
            let p = server
                .respond("turn/start", json!({"turn":{"id":"single"}}))
                .await;
            assert_eq!(clips(&p), [3]);
            server
                .item("started", "single", json!({"type":"commandExecution"}))
                .await;
            if ending == End::Skipped {
                server.respond("turn/interrupt", json!({})).await;
                server.finish("single", "interrupted").await;
            } else {
                wait.await.unwrap();
                server.answer("single", &update(json!({})), 100).await;
            }
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        act(&f, cx, |v, w, cx| {
            reveal(v, 2, cx);
            v.meter["ms"] = json!(20_000);
            assert!(!v.drive_editor(w, cx));
        });
        update_now(&f, cx);
        f.until(cx, idle);
        act(&f, cx, |v, w, cx| {
            v.click(A::AgentAudio("single".into()), w, cx);
            reveal(v, 3, cx);
        });
        update_now(&f, cx);
        f.until(cx, |v| {
            v.agent()
                .unwrap()
                .activity()
                .is_some_and(|(kind, _)| kind == crate::quality::Activity::Reading)
        });
        // The switch closed the first session of the lane. This is the next one.
        let mut lane = attach_lane(&f, &agent);
        let listener = f.rt.spawn(async move {
            lane.isolate().await;
            let mut heard = vec![];
            while let Some(request) = lane.receive().await {
                assert_eq!(request["method"], "turn/start");
                heard.push(lane_clips(&request["params"]));
                let id = format!("e{}", heard.len());
                lane.send(json!({"id":request["id"],"result":{"turn":{"id":id}}}))
                    .await;
                lane.finish(&id, "completed").await;
            }
            heard
        });
        spin(&f);
        let settled = |v: &Desktop| !v.editor().unwrap().running;
        act(&f, cx, |v, w, cx| {
            v.click(A::AgentAudio("ephemeral".into()), w, cx);
            v.meter["ms"] = json!(30_000);
            assert!(v.drive_editor(w, cx), "{ending:?}");
        });
        f.until(cx, settled);
        act(&f, cx, |v, w, cx| {
            assert!(v.agent().unwrap().running());
            v.meter["ms"] = json!(60_000);
            assert!(!v.drive_editor(w, cx), "{ending:?}");
            if ending == End::Stopped {
                // The turn may still fail, so Stop waits for it.
                v.recording = false;
                v.session.finishing = true;
                assert!(v.drive_editor(w, cx));
                assert!(settled(v));
            }
            if ending == End::Skipped {
                v.click(A::SkipTurn, w, cx);
            }
        });
        let _ = go.send(());
        f.until(cx, idle);
        act(&f, cx, |v, w, cx| {
            // Nothing has answered skipped speech, so the new mode hears it.
            assert_eq!(v.drive_editor(w, cx), ending == End::Skipped);
        });
        f.until(cx, idle);
        act(&f, cx, |v, w, cx| {
            v.meter["ms"] = json!(120_000);
            assert!(!v.drive_editor(w, cx));
            assert!(v.message.is_empty(), "{}", v.message);
            v.session.finishing = false;
        });
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
        let mut expected = vec![vec![1, 2]];
        if ending == End::Skipped {
            expected.push(vec![3]);
        }
        assert_eq!(f.rt.block_on(listener).unwrap(), expected, "{ending:?}");
    }
}

/// A text steer can answer a caption before the audio turn gets to review it.
#[gpui_kit::test]
fn captions_steered_into_a_turn_count_as_processed_only_with_its_update(
    cx: &mut gpui_kit::TestAppContext,
) {
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Steer {
        Answered,
        ClipUnanswered,
        ClipReviewed,
        Refused,
        Skipped,
        /// The reply does not follow the schema.
        Invalid,
        /// The reply is usable, but the meeting refuses its operation.
        Rejected,
    }
    for (start, steer, next, heard) in [
        // The clips that the next listener receives once caption 3 arrives.
        (AgentAudio::Off, Steer::Answered, "ephemeral", vec![3]),
        (
            AgentAudio::Single,
            Steer::ClipUnanswered,
            "ephemeral",
            vec![2, 3],
        ),
        (AgentAudio::Single, Steer::Answered, "ephemeral", vec![2, 3]),
        (
            AgentAudio::Single,
            Steer::ClipReviewed,
            "ephemeral",
            vec![3],
        ),
        (AgentAudio::Off, Steer::Refused, "ephemeral", vec![2, 3]),
        (AgentAudio::Single, Steer::Refused, "ephemeral", vec![2, 3]),
        (AgentAudio::Off, Steer::Skipped, "ephemeral", vec![1, 2, 3]),
        (AgentAudio::Off, Steer::Invalid, "ephemeral", vec![1, 2, 3]),
        (AgentAudio::Off, Steer::Rejected, "ephemeral", vec![3]),
        (AgentAudio::Off, Steer::Skipped, "single", vec![1, 2, 3]),
        (AgentAudio::Off, Steer::Invalid, "single", vec![1, 2, 3]),
        (AgentAudio::Off, Steer::Rejected, "single", vec![3]),
        // One thread never gets the same clip twice.
        (AgentAudio::Single, Steer::Skipped, "single", vec![2, 3]),
        (AgentAudio::Off, Steer::Answered, "single", vec![3]),
        (AgentAudio::Off, Steer::Refused, "single", vec![2, 3]),
        // The same thread still gets the clip of a caption it read as text.
        (AgentAudio::Single, Steer::Answered, "single", vec![2, 3]),
    ] {
        let case = format!("{start:?} {steer:?} {next}");
        let expected_pending = heard.contains(&2);
        let adaptive = matches!(steer, Steer::ClipUnanswered | Steer::ClipReviewed);
        let (Recording { f, dir, context }, agent) = record_with_options(cx, start, true, adaptive);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let (single, name, expected) = (next == "single", case.clone(), heard.clone());
        let script = f.rt.spawn(async move {
            server.persist().await;
            let p = server
                .respond("turn/start", json!({"turn":{"id":"first"}}))
                .await;
            let first = if start == AgentAudio::Single {
                vec![1]
            } else {
                vec![]
            };
            assert_eq!(clips(&p), first, "{name}");
            server
                .item("started", "first", json!({"type":"commandExecution"}))
                .await;
            let request = server.receive().await.unwrap();
            assert_eq!(request["method"], "turn/steer");
            let p = &request["params"];
            assert!(message(p).contains("[00:05]"), "{}", message(p));
            // Steering is text in every mode.
            assert_eq!(p["input"].as_array().unwrap().len(), 1);
            if steer == Steer::Refused {
                server
                    .send(json!({"id":request["id"],"error":{"code":-32600,
                        "message":"no active turn to steer"}}))
                    .await;
            } else {
                server
                    .send(json!({"id":request["id"],"result":{"turnId":"first"}}))
                    .await;
            }
            if steer == Steer::Skipped {
                server.respond("turn/interrupt", json!({})).await;
                server.usage("first", [100, 0, 10], [100, 0, 10]).await;
                server.finish("first", "interrupted").await;
            } else {
                let reply = match steer {
                    Steer::Invalid => "{}".into(),
                    Steer::Rejected => update(json!({"transcript_ops":[{"op":"correct",
                        "turn_id":99,"heard":"salmn","likely":"salmon","reason":"clip",
                        "confidence":0.99,"vocabulary":null}]})),
                    _ => update(json!({})),
                };
                let reply = if adaptive {
                    live_update(false, json!([]))
                } else {
                    reply
                };
                server.answer("first", &reply, 100).await;
            }
            if adaptive {
                let p = server
                    .respond("turn/start", json!({"turn":{"id":"clip"}}))
                    .await;
                assert_eq!(clips(&p), [2]);
                if steer == Steer::ClipUnanswered {
                    server.finish("clip", "completed").await;
                } else {
                    server
                        .answer("clip", &live_update(false, json!([])), 200)
                        .await;
                }
            }
            if single {
                let p = server
                    .respond("turn/start", json!({"turn":{"id":"next"}}))
                    .await;
                let late = matches!(steer, Steer::Skipped | Steer::Invalid);
                assert_eq!(message(&p).contains("### Still to cover"), late, "{name}");
                assert_eq!(clips(&p), expected, "{name}");
                server.answer("next", &update(json!({})), 200).await;
            }
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        act(&f, cx, |v, _, cx| reveal(v, 1, cx));
        update_now(&f, cx);
        f.until(cx, |v| {
            let activity = v.agent().unwrap().activity();
            activity.is_some_and(|(kind, _)| kind == crate::quality::Activity::Reading)
        });
        act(&f, cx, |v, w, cx| {
            reveal(v, 2, cx);
            v.session.hint_requested = true;
            v.preempt_agent(w, cx);
            assert!(v.session.drafts.agent.as_ref().unwrap().steering.is_some());
        });
        if steer == Steer::Skipped {
            f.until(cx, |v| {
                v.session.drafts.agent.as_ref().unwrap().steering.is_none()
            });
            assert!(agent.skip(false));
        }
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert!(v.message.is_empty(), "{case}: {}", v.message);
            let covered = match steer {
                Steer::Answered | Steer::Rejected | Steer::ClipUnanswered | Steer::ClipReviewed => {
                    vec![1, 2]
                }
                Steer::Refused => vec![1],
                Steer::Skipped | Steer::Invalid => vec![],
            };
            let known = v.session.drafts.covered.iter().copied();
            assert_eq!(known.collect::<Vec<_>>(), covered, "{case}");
        });
        if adaptive {
            update_now(&f, cx);
            f.until(cx, idle);
            assert_eq!(agent.listened().contains(&2), steer == Steer::ClipReviewed);
        }
        act(&f, cx, |v, w, cx| {
            v.click(A::AgentAudio(next.into()), w, cx);
        });
        f.until(cx, idle);
        let listener = (!single).then(|| {
            let mut lane = attach_lane(&f, &agent);
            let name = case.clone();
            f.rt.spawn(async move {
                lane.isolate().await;
                let p = lane.respond("turn/start", json!({"turn":{"id":"e"}})).await;
                assert_eq!(lane_clips(&p), heard, "{name}");
                lane.finish("e", "completed").await;
                assert!(lane.receive().await.is_none());
            })
        });
        act(&f, cx, |v, w, cx| {
            if !single {
                assert_eq!(v.audio_pending(&v.turns[1]), expected_pending, "{case}");
            }
            reveal(v, 3, cx);
            if !single {
                assert!(v.drive_editor(w, cx), "{case}");
            }
        });
        if single {
            update_now(&f, cx);
        }
        f.until(cx, idle);
        end(&f, cx, agent);
        f.rt.block_on(async {
            script.await.unwrap();
            if let Some(listener) = listener {
                listener.await.unwrap();
            }
        });
    }
}

/// The next batch brings only a few earlier captions along. Older ones that no
/// update answered still get their clips, even on a new thread.
#[gpui_kit::test]
fn unanswered_captions_get_their_clips_however_old_they_are(cx: &mut gpui_kit::TestAppContext) {
    for (start, skipped, replaced, muted, heard) in [
        (AgentAudio::Off, true, false, false, vec![1, 2, 3]),
        (AgentAudio::Off, true, true, false, vec![1, 2, 3]),
        (AgentAudio::Off, true, true, true, vec![1, 3]),
        // Text that an update answered is never sent as audio.
        (AgentAudio::Off, false, true, false, vec![]),
        // This thread already holds the clips.
        (AgentAudio::Single, true, false, false, vec![]),
        (AgentAudio::Single, true, true, false, vec![1, 2, 3]),
        // A new thread does not hear the whole meeting again.
        (AgentAudio::Single, false, true, false, vec![]),
    ] {
        let case = format!("{start:?} skipped:{skipped} replaced:{replaced} muted:{muted}");
        let (Recording { f, dir, context }, agent) = record(cx, start);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let (client, stream) = duplex(1 << 22);
        let (reader, writer) = split(client);
        let other = peer(stream);
        let name = case.clone();
        let script = f.rt.spawn(async move {
            let mut old = None;
            server.persist().await;
            for turn in ["one", "two"] {
                let p = server
                    .respond("turn/start", json!({"turn":{"id":turn}}))
                    .await;
                let first = turn == "one" && start == AgentAudio::Single;
                assert_eq!(clips(&p), if first { vec![1, 2, 3] } else { vec![] });
                if skipped {
                    server
                        .item("started", turn, json!({"type":"commandExecution"}))
                        .await;
                    server.respond("turn/interrupt", json!({})).await;
                    server.usage(turn, [100, 0, 10], [100, 0, 10]).await;
                    server.finish(turn, "interrupted").await;
                } else {
                    server.answer(turn, &update(json!({})), 100).await;
                }
            }
            if replaced {
                old = Some(std::mem::replace(&mut server, other));
                server.respond("config/read", json!({"config":{}})).await;
                let request = server.receive().await.unwrap();
                assert_eq!(request["method"], "thread/resume");
                server
                    .send(json!({"id":request["id"],"error":{"code":-32600,
                        "message":"no rollout found for thread id a"}}))
                    .await;
                server.persist().await;
            }
            for (turn, heard) in [("three", heard), ("four", vec![])] {
                let p = server
                    .respond("turn/start", json!({"turn":{"id":turn}}))
                    .await;
                assert_eq!(clips(&p), heard, "{name} {turn}");
                if !heard.is_empty() {
                    let late = message(&p).contains("### Still to cover");
                    assert_eq!(late, !replaced, "{name}");
                    let map = state(&p)["audio_map"].clone();
                    assert_eq!(map[0]["text"], "We ordered 40 trays of salmn");
                }
                server.answer(turn, &update(json!({})), 200).await;
            }
            assert!(server.receive().await.is_none());
            if let Some(mut old) = old {
                assert!(old.receive().await.is_none());
            }
        });
        spin(&f);
        let mut next = Some((reader, writer));
        for round in 0..4 {
            if round == 2
                && replaced
                && let Some((reader, writer)) = next.take()
            {
                f.rt.block_on(agent.attach(reader, writer, context.path()))
                    .unwrap();
            }
            act(&f, cx, |v, w, cx| {
                let count = [0, 16, 17, 18][round];
                let more = (0..count).map(|n| format!("\n[01:{n:02}] Ada · Item {n}"));
                let mut text = format!("{}{}", TALK.trim_end(), more.collect::<String>());
                let mut rows = TranscriptTurn::legacy(&text);
                rows[..3].clone_from_slice(&TranscriptTurn::legacy(TALK)[..3]);
                if muted {
                    let line = TALK.lines().nth(1).unwrap();
                    let words = line.split_once(" · ").unwrap().1;
                    let private = format!("[00:05] {} · {words}", crate::live::MUTED);
                    text = text.replacen(line, &private, 1);
                }
                v.update_captions(text, rows, cx);
                if round == 2 {
                    v.click(A::AgentAudio("single".into()), w, cx);
                }
            });
            update_now(&f, cx);
            if round < 2 && skipped {
                f.until(cx, |v| {
                    let activity = v.agent().unwrap().activity();
                    activity.is_some_and(|(kind, _)| kind == crate::quality::Activity::Reading)
                });
                assert!(agent.skip(false));
            }
            f.until(cx, idle);
            assert!(!agent.delayed(), "{case}");
        }
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

/// The switch can come while a batch runs. What it covers is no new speech.
#[gpui_kit::test]
fn audio_lane_enabled_during_a_batch_skips_what_the_batch_covers(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    capture(&dir);
    let mut server = attach(&f, &agent, context.path());
    let (go, wait) = tokio::sync::oneshot::channel::<()>();
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("text").await;
        wait.await.unwrap();
        server.answer("text", &update(json!({})), 100).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    update_now(&f, cx);
    act(&f, cx, |v, w, cx| {
        assert!(v.streams.contains_key("memory"));
        v.click(A::AgentAudio("ephemeral".into()), w, cx);
        assert!(!v.drive_editor(w, cx));
    });
    go.send(()).unwrap();
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        assert!(!v.drive_editor(w, cx));
        assert!(v.audio_lane());
        assert!(v.turns.iter().all(|t| !v.audio_pending(t)));
    });
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

/// An earlier recording had its review, whatever happens to the thread.
#[gpui_kit::test]
fn clips_of_earlier_recordings_are_never_sent(cx: &mut gpui_kit::TestAppContext) {
    for start in [AgentAudio::Single, AgentAudio::Off] {
        let (Recording { f, dir, context }, first) = record(cx, start);
        drop(first);
        capture(&dir);
        let mut agent = None;
        act(&f, cx, |v, w, cx| {
            // Two captions exist when the recording resumes.
            let rows = (*v.turns).clone();
            let earlier = TALK.lines().take(2).collect::<Vec<_>>().join("\n");
            v.update_captions(earlier, rows[..2].to_vec(), cx);
            v.start_agent(w, cx);
            v.update_captions(TALK.into(), rows, cx);
            agent = v.agent().cloned();
            v.click(A::AgentAudio("single".into()), w, cx);
        });
        let agent = agent.unwrap();
        let mut server = attach(&f, &agent, context.path());
        let script = f.rt.spawn(async move {
            server.persist().await;
            let p = server
                .respond("turn/start", json!({"turn":{"id":"first"}}))
                .await;
            assert_eq!(clips(&p), [3]);
            server.answer("first", &update(json!({})), 100).await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        update_now(&f, cx);
        f.until(cx, idle);
        // The thread is gone, so a new one takes over.
        let (client, stream) = duplex(1 << 20);
        let (reader, writer) = split(client);
        let mut server = peer(stream);
        let replaced = f.rt.spawn(async move {
            server.respond("config/read", json!({"config":{}})).await;
            let request = server.receive().await.unwrap();
            assert_eq!(request["method"], "thread/resume");
            server
                .send(json!({"id":request["id"],"error":{"code":-32600,
                    "message":"no rollout found for thread id a"}}))
                .await;
            server.persist().await;
            let p = server
                .respond("turn/start", json!({"turn":{"id":"second"}}))
                .await;
            assert_eq!(clips(&p), [3]);
            server.answer("second", &update(json!({})), 100).await;
            assert!(server.receive().await.is_none());
        });
        f.rt.block_on(agent.attach(reader, writer, context.path()))
            .unwrap();
        act(&f, cx, |v, w, cx| {
            v.session.refresh_board = true;
            v.request("memory", w, cx).unwrap();
        });
        f.until(cx, idle);
        end(&f, cx, agent);
        f.rt.block_on(async {
            script.await.unwrap();
            replaced.await.unwrap();
        });
    }
}

#[gpui_kit::test]
fn complete_draft_still_checks_unheard_clips_without_a_final_turn(
    cx: &mut gpui_kit::TestAppContext,
) {
    for drop_both in [true, false] {
        let (Recording { f, dir, context }, agent) =
            record_with_persistence(cx, AgentAudio::Single, false);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let (client, stream) = duplex(1 << 20);
        let script = f.rt.spawn(async move {
            server.temporary_or_resume(false).await;
            server.speech("text", &[]).await;
            server
                .answer("text", &update(json!({"note_ops":complete_note()})), 100)
                .await;
            if drop_both {
                let lost = server.receive().await.unwrap();
                assert_eq!(clips(&lost["params"]), [1, 2, 3]);
                server = peer(stream);
                server.temporary_or_resume(false).await;
                let retry = server.receive().await.unwrap();
                assert_eq!(clips(&retry["params"]), [1, 2, 3]);
            } else {
                server.speech("drain", &[1, 2, 3]).await;
                server.answer("drain", &update(json!({})), 200).await;
                assert!(server.receive().await.is_none());
            }
        });
        spin(&f);
        f.rt.block_on(agent.replace_on_reconnect(client));
        // The live feed is switching to the archive. Text is ready, clips are not.
        act(&f, cx, |v, _, _| {
            *v.backend.processing.lock().unwrap() = true
        });
        update_now(&f, cx);
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            *v.backend.processing.lock().unwrap() = false;
            assert!(v.session.drafts.ready.is_some(), "{}", v.message);
        });
        assert_eq!(agent.covered(), [1, 2, 3].into());
        assert!(agent.listened().is_empty());
        stop(&f, cx);
        f.rt.block_on(script).unwrap();
        assert_eq!(f.rt.block_on(agent.reconnections()), usize::from(drop_both));
        assert_eq!(agent.listened().len(), if drop_both { 0 } else { 3 });
        assert_eq!(agent.recovery_pending(), drop_both);
        let summary = std::fs::read_to_string(dir.join("summary.md")).unwrap();
        assert_eq!(summary.contains("analysis is incomplete"), drop_both);
        let (overview, details) = store::note_parts(&summary);
        let (tldr, note) = store::note_layers(overview);
        assert!(tldr.contains("40 trays.") && note.contains("Salmon ordered."));
        assert!(details.contains("00:01 · Ada"));
        assert!(
            !agent
                .replay_events()
                .iter()
                .any(|(_, e)| e["task"] == "final")
        );
    }
}

#[gpui_kit::test]
fn small_audio_backlog_after_final_compaction_or_two_disconnects_warns(
    cx: &mut gpui_kit::TestAppContext,
) {
    for (disconnect, compact) in [(true, false), (false, true), (false, false)] {
        let (Recording { f, dir, context }, agent) =
            record_with_persistence(cx, AgentAudio::Single, false);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let (one, after) = duplex(1 << 20);
        let (two, last) = duplex(1 << 20);
        let script = f.rt.spawn(async move {
            server.temporary_or_resume(false).await;
            server.speech("first", &[1]).await;
            server
                .answer("first", &update(json!({"note_ops":complete_note()})), 100)
                .await;
            if !disconnect {
                server.speech("miss", &[2, 3]).await;
                server.finish("miss", "completed").await;
            } else {
                for stream in [after, last] {
                    let lost = server.receive().await.unwrap();
                    assert_eq!(clips(&lost["params"]), [2, 3]);
                    server = peer(stream);
                    server.temporary_or_resume(false).await;
                }
            }
            let p = server.begin("final").await;
            if !disconnect {
                assert_eq!(state(&p)["review_clips"], json!([2, 3]));
            }
            if compact {
                server
                    .item(
                        "completed",
                        "final",
                        json!({"type":"contextCompaction","id":"c"}),
                    )
                    .await;
            }
            server
                .answer("final", &update(json!({"note_ops":complete_note()})), 200)
                .await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        f.rt.block_on(agent.replace_on_reconnect(one));
        f.rt.block_on(agent.replace_on_reconnect(two));
        act(&f, cx, |v, _, cx| reveal(v, 1, cx));
        update_now(&f, cx);
        f.until(cx, idle);
        act(&f, cx, |v, _, cx| reveal(v, 3, cx));
        if !disconnect {
            update_now(&f, cx);
            f.until(cx, idle);
        }
        stop(&f, cx);
        f.rt.block_on(script).unwrap();
        let incomplete = compact || disconnect;
        assert_eq!(
            agent.listened(),
            if incomplete {
                [1].into()
            } else {
                [1, 2, 3].into()
            }
        );
        assert_eq!(agent.recovery_pending(), incomplete);
        let summary = std::fs::read_to_string(dir.join("summary.md")).unwrap();
        assert_eq!(summary.contains("analysis is incomplete"), incomplete);
    }
}

#[gpui_kit::test]
fn refused_last_batch_after_stop_still_delivers_its_clip_once(cx: &mut gpui_kit::TestAppContext) {
    for refusals in [1, 2] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Single);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let script = f.rt.spawn(async move {
            server.persist().await;
            for _ in 0..refusals {
                let request = server.receive().await.unwrap();
                assert_eq!(request["method"], "turn/start");
                assert_eq!(clips(&request["params"]), [1, 2, 3]);
                server
                    .send(
                        json!({"id":request["id"],"error":{"code":-32001,"message":"overloaded",
                        "data":{"codexErrorInfo":"serverOverloaded"}}}),
                    )
                    .await;
            }
            if refusals == 1 {
                let p = server
                    .respond("turn/start", json!({"turn":{"id":"again"}}))
                    .await;
                assert_eq!(clips(&p), [1, 2, 3]);
                let mut reply = everything();
                reply["note_ops"] = complete_note();
                server.answer("again", &update(reply), 100).await;
            }
            if refusals == 2 {
                // One repeat is enough. The note is finished from text.
                let p = server.begin("final").await;
                assert!(message(&p).starts_with("### Recording stopped"));
                let reply = json!({"note_ops":complete_note()});
                server.answer("final", &update(reply), 200).await;
            }
            server.respond("thread/name/set", json!({})).await;
            server.handover().await;
            server.respond("thread/settings/update", json!({})).await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        act(&f, cx, |v, _, _| v.meter["revision"] = json!(1));
        drop(agent);
        stop(&f, cx);
        f.rt.block_on(script).unwrap();
        if refusals == 1 {
            let text = store::document(&dir).unwrap().transcript;
            assert!(text.contains("40 trays of salmon"), "{text}");
        }
    }
}

/// Codex can start a turn although its answer to the request gets lost.
#[gpui_kit::test]
fn clips_of_a_turn_that_started_late_are_not_repeated(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Single);
    capture(&dir);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        let request = server.receive().await.unwrap();
        assert_eq!(request["method"], "turn/start");
        assert_eq!(clips(&request["params"]), [1, 2, 3]);
        let notice = |method: &str, status: &str| {
            json!({"method":method,"params":{"threadId":"a","turn":{"id":"late","status":status}}})
        };
        server.send(notice("turn/started", "inProgress")).await;
        let p = server.respond("turn/interrupt", json!({})).await;
        assert_eq!(p["turnId"], "late");
        server.send(notice("turn/completed", "interrupted")).await;
        // The request itself never gets an answer.
        let p = server
            .respond("turn/start", json!({"turn":{"id":"next"}}))
            .await;
        assert_eq!(p["threadId"], "a");
        assert!(clips(&p).is_empty());
        server.answer("next", &update(json!({})), 100).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    f.rt.block_on(agent.limit_calls(Duration::from_secs(1)));
    act(&f, cx, |v, w, cx| v.request("memory", w, cx).unwrap());
    f.until(cx, idle);
    f.rt.block_on(agent.limit_calls(Duration::from_secs(30)));
    act(&f, cx, |v, w, cx| {
        v.session.refresh_board = true;
        v.request("memory", w, cx).unwrap();
    });
    f.until(cx, idle);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn clips_of_a_refused_turn_are_sent_again(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Single);
    capture(&dir);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        let request = server.receive().await.unwrap();
        assert_eq!(request["method"], "turn/start");
        assert_eq!(clips(&request["params"]), [1, 2, 3]);
        server
            .send(
                json!({"id":request["id"],"error":{"code":-32001,"message":"overloaded",
                "data":{"codexErrorInfo":"serverOverloaded"}}}),
            )
            .await;
        for (turn, heard) in [("retry", vec![1, 2, 3]), ("later", vec![])] {
            let p = server
                .respond("turn/start", json!({"turn":{"id":turn}}))
                .await;
            assert_eq!(clips(&p), heard, "{turn}");
            server.answer(turn, &update(json!({})), 100).await;
        }
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    for _ in 0..3 {
        act(&f, cx, |v, w, cx| {
            v.session.refresh_board = true;
            v.request("memory", w, cx).unwrap();
        });
        f.until(cx, idle);
    }
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn fallback_and_voice_model_validation_matches_the_pickers(cx: &mut gpui_kit::TestAppContext) {
    let f = Fixture::new(cx, false);
    act(&f, cx, |v, w, cx| {
        v.session.mode = Some(Mode::Device);
        v.prefs.account = "personal".into();
        v.accounts = json!({"cohere":true,"personal":["configured"]});
        v.set("speech", crate::cohere::ID, w, cx);
        v.set("final_model", "gpt-6.3-astra", w, cx);
        v.set("ask_model", "", w, cx);
        v.set("memory_model", "", w, cx);
        v.click(A::AstraNotes("agent".into()), w, cx);
        assert!(v.agent_mode(cx));
        assert_eq!(v.needs(cx), None);
        v.prefs.agent_persist = false;
        assert_eq!(v.needs(cx).as_deref(), Some(t("Choose analysis models.")));
        v.set("ask_model", "gpt-6.1-terra", w, cx);
        assert_eq!(v.needs(cx), None);
        v.prefs.voice_commands = true;
        assert_eq!(v.needs(cx).as_deref(), Some(t("Choose analysis models.")));
        v.ui.show(Page::Models);
    });
    f.run(cx, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find_all("Picker(\"memory_model\")").len(), 1);
        assert_eq!(w.find_all("Picker(\"ask_model\")").len(), 1);
        assert!(w.find_all("choose-CompactAt(\"\")").is_empty());
    });
}

#[gpui_kit::test]
fn permanent_followup_fault_uses_profile_and_keeps_link(cx: &mut gpui_kit::TestAppContext) {
    for fault in ["no rollout found for thread id a", "thread a is archived"] {
        let f = Fixture::new(cx, true);
        let cwd = tempfile::tempdir().unwrap();
        let link = store::CodexThread {
            id: "a".into(),
            cwd: cwd.path().into(),
            title: "Review".into(),
        };
        let mut listener = None;
        act(&f, cx, |v, w, cx| {
            v.session.mode = Some(Mode::Device);
            v.prefs.account = "personal".into();
            v.session.codex_thread = Some(link.clone());
            v.set("final_model", "gpt-6.3-astra", w, cx);
            v.set("ask_model", "other", w, cx);
            v.click(A::AstraNotes("agent".into()), w, cx);
            assert!(!v.uses_model("ask_model", cx));
            listener = v.question_listener(ID);
        });
        let (client, stream) = duplex(1 << 20);
        let (reader, writer) = split(client);
        let mut server = peer(stream);
        let script = f.rt.spawn(async move {
            server.respond("config/read", json!({"config":{}})).await;
            let request = server.receive().await.unwrap();
            assert_eq!(request["method"], "thread/resume");
            server
                .send(json!({"id":request["id"],"error":{"code":-32600,"message":fault}}))
                .await;
            assert!(server.receive().await.is_none());
        });
        let agent = listener.as_ref().unwrap().as_agent().unwrap();
        assert!(
            f.rt.block_on(agent.attach(reader, writer, cwd.path()))
                .is_err()
        );
        f.rt.block_on(script).unwrap();
        let mut request = crate::Request {
            mode: "ask".into(),
            after: true,
            model: "gpt-6.3-astra".into(),
            account: "personal".into(),
            question: "When?".into(),
            snapshot: TALK.into(),
            request_id: Some("same".into()),
            extra: crate::notes::Extra {
                listener,
                ..Default::default()
            },
            glossary: vec![],
            previous: String::new(),
            prompt: String::new(),
            reply_to: None,
            topic_id: None,
        };
        assert!(f.rt.block_on(super::use_question_fallback(
            &mut request,
            "other".into(),
            "auto".into()
        )));
        assert!(request.extra.listener.is_none());
        assert_eq!(request.model, "other");
        assert_eq!(request.request_id.as_deref(), Some("same"));
        act(&f, cx, |v, _, cx| {
            v.use_profile_questions(cx);
            assert_eq!(v.session.codex_thread.as_ref(), Some(&link));
            assert_eq!(v.question_model(cx), "other");
            assert!(v.question_listener(ID).is_none());
            assert!(v.uses_model("ask_model", cx));
        });
    }
}

#[gpui_kit::test]
fn live_answer_can_be_stopped_without_using_audio_drain_time(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("answer").await;
        let p = server.respond("turn/interrupt", json!({})).await;
        assert_eq!(p["turnId"], "answer");
        server.answer("answer", "Late reply.", 100).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, w, cx| {
        v.set("question", "When?", w, cx);
        v.click(A::Ask, w, cx);
    });
    f.until(cx, |_| agent.answering());
    assert!(
        !f.rt
            .block_on(agent.steer(json!({}), json!({}), String::new()))
    );
    let deadline = |v: &Desktop| {
        v.session
            .drafts
            .agent
            .as_ref()
            .unwrap()
            .editor
            .as_ref()
            .unwrap()
            .until
    };
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, _| {
            v.limit_editor();
            assert!(deadline(v).is_none());
            assert!(!v.prefs.metrics);
        });
        // One control stays reachable whichever panels are open.
        for metrics in [Some(false), Some(true), None] {
            for (no_transcript, no_hints, no_notes) in [
                (false, false, false),
                (false, true, false),
                (true, false, false),
                (true, true, false),
                (true, false, true),
                (false, true, true),
            ] {
                entity.update(cx, |v, cx| {
                    v.prefs.metrics = metrics.is_some();
                    v.ui.metrics_collapsed = metrics == Some(true);
                    v.ui.no_transcript = no_transcript;
                    v.ui.no_hints = no_hints;
                    v.ui.no_notes = no_notes;
                    cx.notify();
                });
                w.render_frame(cx);
                let stop = w.find("StopAnswer");
                assert_eq!(stop.label(), Some(t("Stop answer")));
                let home = match (metrics.is_some(), no_hints, no_notes) {
                    (true, ..) => "metrics-panel",
                    (_, true, true) => "live-transcript",
                    (_, true, _) => "live-notes",
                    _ => "live-hints",
                };
                let home = w.find(home).bounds();
                let stop = stop.bounds();
                assert!(stop.left() >= home.left() && stop.right() <= home.right());
                assert!(stop.top() >= home.top() && stop.bottom() <= home.bottom());
            }
        }
        w.click("StopAnswer", cx);
    });
    f.until(cx, idle);
    act(&f, cx, |v, _, _| {
        assert_eq!(v.message, "Answer stopped.");
        assert!(v.questions.last().unwrap().answer.is_none());
        untouched(v);
        v.limit_editor();
        assert!(
            deadline(v)
                .unwrap()
                .saturating_duration_since(std::time::Instant::now())
                > Duration::from_secs(40)
        );
    });
    assert_eq!(task(&dir, "ask")["input"], 100);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn self_anchored_last_detail_keeps_the_draft_current_at_stop(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) =
        record_with_persistence(cx, AgentAudio::Single, false);
    let (lines, rows) = backlog(&dir);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.temporary_or_resume(false).await;
        server
            .speech("first", &(1..=18).filter(|id| *id != 4).collect::<Vec<_>>())
            .await;
        server
            .answer("first", &update(json!({"note_ops":complete_note()})), 100)
            .await;
        let p = server.speech("last", &[19, 20, 21, 22, 23, 24]).await;
        assert_eq!(state(&p)["note_due"], true);
        let mut ops = complete_note();
        ops[0]["markdown"] = json!("All orders confirmed.");
        ops[1]["markdown"] = json!("Ada confirmed the orders.");
        ops[2]["after_section_id"] = json!("order");
        ops[2]["markdown"] = json!("00:11 · Ada confirmed order 24.");
        server
            .answer("last", &update(json!({"note_ops":ops})), 200)
            .await;
        assert!(
            server.receive().await.is_none(),
            "unexpected final reconciliation"
        );
    });
    spin(&f);
    for (count, ms) in [(18, 20_000), (24, 75_000)] {
        act(&f, cx, |v, _, cx| {
            v.update_captions(lines[..count].join("\n"), rows[..count].to_vec(), cx);
            v.meter["ms"] = json!(ms);
        });
        update_now(&f, cx);
        f.until(cx, idle);
    }
    act(&f, cx, |v, _, _| {
        let draft = v.session.drafts.ready.as_ref().unwrap();
        assert!(draft.speech.contains("Order 24"), "{}", draft.speech);
        assert_eq!(v.session.drafts.updated_ms, Some(75_000));
    });
    assert_eq!(agent.listened().len(), 23); // One of the 24 clips is private.
    stop(&f, cx);
    f.rt.block_on(script).unwrap();
    let summary = store::document(&dir).unwrap().summary;
    let (overview, details) = store::note_parts(&summary);
    let (tldr, note) = store::note_layers(overview);
    assert!(tldr.contains("All orders confirmed."));
    assert!(note.contains("Ada confirmed the orders."));
    assert!(details.contains("00:11 · Ada confirmed order 24."));
}

#[gpui_kit::test]
fn stop_repairs_an_incomplete_note_even_when_all_captions_are_covered(
    cx: &mut gpui_kit::TestAppContext,
) {
    for missing in ["note", "details"] {
        let (Recording { f, dir, context }, agent) =
            record_with_persistence(cx, AgentAudio::Off, false);
        let mut server = attach(&f, &agent, context.path());
        let script = f.rt.spawn(async move {
            server.respond("config/read", json!({"config":{}})).await;
            let req = server.receive().await.unwrap();
            let mut response = started(&req["params"]["cwd"]);
            response["thread"]["ephemeral"] = json!(true);
            server.send(json!({"id":req["id"],"result":response})).await;
            server
                .respond("mcpServerStatus/list", json!({"data":[],"nextCursor":null}))
                .await;
            server.begin("initial").await;
            let mut ops = complete_note();
            ops.as_array_mut()
                .unwrap()
                .retain(|op| op["layer"] != missing);
            server
                .answer("initial", &update(json!({"note_ops":ops})), 100)
                .await;
            let p = server.begin("repair").await;
            assert_eq!(state(&p)["captions"], json!([]));
            assert_eq!(message(&p).contains("missing Overview"), missing == "note");
            assert_eq!(
                message(&p).contains("missing Details"),
                missing == "details"
            );
            server
                .answer("repair", &update(json!({"note_ops":complete_note()})), 200)
                .await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        update_now(&f, cx);
        f.until(cx, idle);
        stop(&f, cx);
        f.rt.block_on(script).unwrap();
        let summary = store::document(&dir).unwrap().summary;
        let (overview, details) = store::note_parts(&summary);
        assert!(overview.contains("Salmon ordered.") && details.contains("00:01"));
    }
}

#[gpui_kit::test]
fn replacement_saved_agent_hears_the_clips_again_and_ignores_global_instructions(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Single);
    capture(&dir);
    let mut first = attach(&f, &agent, context.path());
    let initial = f.rt.spawn(async move {
        first.persist().await;
        let p = first
            .respond("turn/start", json!({"turn":{"id":"first"}}))
            .await;
        assert_eq!(clips(&p), [1, 2, 3]);
        first.answer("first", &update(json!({})), 100).await;
        assert!(first.receive().await.is_none());
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, idle);
    assert!(agent.has_folder_instructions(context.path()));
    let (client, stream) = duplex(1 << 20);
    let (reader, writer) = split(client);
    let mut server = peer(stream);
    let outside = context.path().parent().unwrap().join(".codex/AGENTS.md");
    let script=f.rt.spawn(async move {
        server.respond("config/read",json!({"config":{}})).await;
        let req=server.receive().await.unwrap();
        assert_eq!(req["method"],"thread/resume");
        server.send(json!({"id":req["id"],"error":{"code":-32600,"message":"no rollout found for thread id a"}})).await;
        server.respond("config/read",json!({"config":{}})).await;
        let req=server.receive().await.unwrap();
        assert_eq!(req["method"],"thread/start");
        let mut result=started(&req["params"]["cwd"]);
        result["instructionSources"]=json!([outside]);
        server.send(json!({"id":req["id"],"result":result})).await;
        server.respond("mcpServerStatus/list",json!({"data":[],"nextCursor":null})).await;
        server.respond("thread/name/set",json!({})).await;
        let p=server.respond("turn/start",json!({"turn":{"id":"second"}})).await;
        // The new thread does not hold what the lost one heard.
        assert_eq!(clips(&p), [1, 2, 3]);
        server.answer("second",&update(json!({})),100).await;
        assert!(server.receive().await.is_none());
    });
    f.rt.block_on(agent.attach(reader, writer, context.path()))
        .unwrap();
    assert!(!agent.has_folder_instructions(context.path()));
    act(&f, cx, |v, w, cx| {
        v.session.refresh_board = true;
        v.request("memory", w, cx).unwrap();
    });
    f.until(cx, idle);
    end(&f, cx, agent);
    f.rt.block_on(initial).unwrap();
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn live_agent_commands_edit_the_working_note_and_rerun_edited_words(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::desktop::talk::Destination;
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script=f.rt.spawn(async move {
        server.persist().await;
        let first=server.begin("note").await;
        server.answer("note",&update(json!({"note_ops":note("Initial working note")})),100).await;
        let p=server.begin("command").await;
        assert_eq!(p["outputSchema"],first["outputSchema"]);
        assert_eq!(message(&p),"### Private command\nReorganize the working note.");
        assert_eq!(state(&p)["note"]["tldr"],"Initial working note");
        server.answer("command",&update(json!({
            "note_ops":[
                {"op":"upsert_section","layer":"note","section_id":"order","heading":"Order","markdown":"#### Fish\nForty trays.","after_section_id":null},
                {"op":"upsert_section","layer":"note","section_id":"transport","heading":"Transport","markdown":"#### Delivery\nOn Friday.","after_section_id":"order"}
            ],
            "board_ops":[{"op":"create_topic","title":"Delivery","summary":null,"ref":null}],
            "hint_ops":[{"op":"show","kind":"suggest","text":"Confirm the delivery time","why":"Time is open","source_turn_ids":[1],
                "intent":"delivery","topic_id":null,"subject":"Delivery","requested":true,"request_turn_id":null,
                "qa":null,"importance":null,"merge_targets":null}],
            "answer":"Grouped by order and transport."
        })),200).await;
        let p=server.begin("edited").await;
        assert_eq!(p["outputSchema"],first["outputSchema"]);
        assert_eq!(message(&p),"### Private command\nHow many trays?");
        assert_eq!(state(&p)["note"]["sections"][1]["heading"],"Transport");
        server.answer("edited",&update(json!({"answer":"Forty trays."})),300).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        v.set("memory_model", "", w, cx);
        v.dispatch_voice(
            1000,
            Destination::Command,
            "Reorganize the working note.".into(),
            v.voice_target(cx),
            w,
            cx,
        )
        .unwrap();
    });
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        let result = &v.session.command_feedback.as_ref().unwrap().1;
        assert!(result.contains("Grouped by order"), "{result}");
        assert!(
            v.session
                .drafts
                .working()
                .unwrap()
                .contains("### Transport")
        );
        assert_eq!(v.topics.topics.len(), 1);
        assert_eq!(v.hints.len(), 1);
        assert_eq!(v.action_count(), 0);
        v.click(A::EditVoice(0), w, cx);
        v.set("question", "How many trays?", w, cx);
        v.click(A::VoiceCommand(0), w, cx);
    });
    f.until(cx, idle);
    f.run(cx, |v, w, cx| {
        let v = v.read(cx);
        assert!(v.questions.is_empty());
        assert_eq!(v.action_count(), 0);
        assert_eq!(
            v.session.command_feedback,
            Some(("How many trays?".into(), "Forty trays.".into()))
        );
        assert_eq!(v.session.voice_entries[1].text, "How many trays?");
        assert!(!w.find_all("command-result").is_empty());
    });
    assert_eq!(task(&dir, "voice")["plan_calls"], 2);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn agent_live_settings_and_qa_wait_for_a_safe_turn_boundary(cx: &mut gpui_kit::TestAppContext) {
    use crate::desktop::Flag;
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let (release, wait) = tokio::sync::oneshot::channel();
    let (release_web, wait_web) = tokio::sync::oneshot::channel();
    let script = f.rt.spawn(async move {
        let start = server.persist().await;
        assert_eq!(start.get("serviceTier"), Some(&Value::Null));
        server.begin("first").await;
        wait.await.unwrap();
        server.answer("first", &update(json!({})), 100).await;
        let p = server.respond("thread/settings/update", json!({})).await;
        assert_eq!(p, json!({"threadId":"a","serviceTier":"fast"}));
        server.send(json!({"method":"thread/settings/updated","params":{"threadId":"a","threadSettings":{"serviceTier":"priority"}}})).await;
        let p = server.begin("changing-search").await;
        assert_eq!(p["outputSchema"], agent_tools::update());
        wait_web.await.unwrap();
        server
            .answer("changing-search", &update(json!({})), 200)
            .await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, |_| agent.running());
    act(&f, cx, |v, w, cx| {
        v.prefs.automatic = true;
        v.session.qa_due = Some(0);
        v.session.urgent = true;
        v.preempt_agent(w, cx);
        assert!(v.session.drafts.agent.as_ref().unwrap().steering.is_none());
        v.click(A::Toggle(Flag::AgentFast), w, cx);
        v.click(A::AgentAudio("ephemeral".into()), w, cx);
        assert!(!v.audio_lane());
        assert!(v.prefs.agent_fast);
    });
    spin(&f);
    assert!(agent.running());
    release.send(()).unwrap();
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        assert!(!v.drive_editor(w, cx));
        assert!(v.audio_lane());
        say(v, LATER, 40000, cx);
        v.session.qa_due = None;
    });
    update_now(&f, cx);
    f.until(cx, |_| agent.running());
    act(&f, cx, |v, w, cx| {
        v.click(A::AgentAudio("single".into()), w, cx);
        v.click(A::AgentSearch("live".into()), w, cx);
        assert_eq!(v.prefs.agent_web_search, WebSearch::Live);
        assert_eq!(v.prefs.agent_audio, AgentAudio::Single);
    });
    spin(&f);
    assert!(agent.running());
    release_web.send(()).unwrap();
    f.until(cx, idle);
    f.rt.block_on(script).unwrap();
    assert_eq!(f.rt.block_on(agent.reconnections()), 1);
    // Scripted connections stop at launch. Supply the next transport.
    let mut resumed = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        resumed.respond("config/read", json!({"config":{}})).await;
        let req = resumed.receive().await.unwrap();
        assert_eq!(req["method"], "thread/resume");
        let p = &req["params"];
        assert_eq!(p["threadId"], "a");
        assert_eq!(p["config"]["web_search"], "live");
        assert_eq!(p["serviceTier"], "fast");
        assert_eq!(p["config"]["features.fast_mode"], true);
        let mut response = started(&p["cwd"]);
        response["serviceTier"] = json!("priority");
        resumed
            .send(json!({"id":req["id"],"result":response}))
            .await;
        resumed
            .respond("mcpServerStatus/list", json!({"data":[],"nextCursor":null}))
            .await;
        let p = resumed.begin("second").await;
        assert_eq!(
            capabilities(&p),
            json!({"web_search":"live","fast":true,"audio":"attached"})
        );
        assert_eq!(state(&p)["captions"], json!([[5, "00:45"]]));
        resumed.answer("second", &update(json!({})), 300).await;
        assert!(resumed.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, _, cx| say(v, "[00:45] Ada · Ready", 47000, cx));
    update_now(&f, cx);
    f.until(cx, idle);
    assert_eq!(task(&dir, "memory")["input"], 300);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn private_command_can_change_a_manual_status_and_undo_it(cx: &mut gpui_kit::TestAppContext) {
    use crate::desktop::talk::Destination;
    let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("setup").await;
        server.answer("setup", &update(json!({"board_ops":[
            {"op":"create_topic","title":"Order","summary":null,"ref":"a"},
            {"op":"open_question","topic_id":"a","text":"Who brings the rice?","intent":"delivery","turn_ids":[2],"known":null,"gaps":null,"ref":null}
        ]})),100).await;
        for (i, status) in ["covered","deferred","open","covered"].into_iter().enumerate() {
            let turn = format!("t{i}");
            let p = server.begin(&turn).await;
            assert_eq!(message(&p).starts_with("### Private command"),i<3);
            let topic = &state(&p)["topics"][0];
            server.answer(&turn,&update(json!({"board_ops":[
                {"op":"update_topic","topic_id":topic["topic_id"],"title":null,"status":status,"summary":null}
            ]})),200+i as u64*100).await;
        }
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| v.click(A::Later(0), w, cx));
    for (text, expected) in [
        ("Cover", "covered"),
        ("Defer", "deferred"),
        ("Reopen", "open"),
    ] {
        act(&f, cx, |v, w, cx| {
            v.dispatch_voice(
                3500,
                Destination::Command,
                format!("{text} Order"),
                v.voice_target(cx),
                w,
                cx,
            )
            .unwrap();
        });
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            let topic = &v.topics.topics[0];
            assert_eq!(json!(topic.status), expected);
            assert_eq!(topic.fields["manual"], true);
        });
    }
    act(&f, cx, |v, _, cx| say(v, LATER, 40_000, cx));
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        assert_eq!(json!(v.topics.topics[0].status), "open");
        assert_eq!(
            v.session.drafts.delta.as_ref().unwrap().engine.rejected["user_status"],
            1
        );
        v.click(A::UndoTopic, w, cx);
        assert_eq!(json!(v.topics.topics[0].status), "deferred");
    });
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn private_command_actions_run_once_and_topic_ask_cannot_mutate(cx: &mut gpui_kit::TestAppContext) {
    use crate::desktop::talk::Destination;
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script=f.rt.spawn(async move {
        server.persist().await;
        let p=server.begin("setup").await;
        let fields=json!({
            "board_ops":[
                {"op":"create_topic","title":"Order","summary":null,"ref":"a"},
                {"op":"create_topic","title":"Transport","summary":null,"ref":"b"},
                {"op":"open_question","topic_id":"a","text":"Who brings the rice?","intent":"delivery","turn_ids":[2],"known":null,"gaps":null,"ref":null},
                {"op":"merge_topics","target_topic_id":"a","source_topic_ids":["b"],"combined_title":null}
            ]
        });
        server.answer("setup",&update(fields),100).await;
        let private=server.begin("commands").await;
        assert_eq!(p["outputSchema"],private["outputSchema"]);
        let ops=json!([{"op":"undo_merge"},{"op":"dismiss_hints"},{"op":"add_personal_note","text":"My private note"},{"op":"add_task","text":"Book a van"}]);
        server.answer("commands",&update(json!({"command_ops":ops,"answer":"Ready."})),200).await;
        let ask=server.begin("ask").await;
        assert!(message(&ask).starts_with("### Private question"));
        assert_eq!(ask["outputSchema"],p["outputSchema"]);
        server.answer("ask",&update(json!({"command_ops":ops,"answer":"Unexpected."})),300).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        assert_eq!(v.topics.topics.len(), 1);
        assert_eq!(v.topics.topics[0].questions.len(), 1);
        let hint = crate::desktop::assistant::hint_from(
            &json!({"kind":"ask","text":"Check the delivery time","why":"Time is open"}),
        )
        .unwrap();
        v.hints.push(hint);
        assert!(v.hints.iter().any(|h| !h.hidden));
        v.dispatch_voice(
            3500,
            Destination::Command,
            "Undo the merge, clear hints, add a note and a task.".into(),
            v.voice_target(cx),
            w,
            cx,
        )
        .unwrap();
    });
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        let result = &v.session.command_feedback.as_ref().unwrap().1;
        assert_eq!(v.topics.topics.len(), 2, "{result}");
        assert!(v.hints.iter().all(|h| h.hidden), "{result}");
        assert_eq!(v.action_count(), 1, "{result}");
        assert!(v.get("manual", cx).ends_with("My private note"), "{result}");
        assert!(result.contains("Ready."));
        v.click(A::EditVoice(0), w, cx);
        assert_eq!(v.session.editing_command, Some(0));
        v.set("question", "", w, cx);
        let at = v
            .topics
            .topics
            .iter()
            .position(|t| !t.questions.is_empty())
            .unwrap();
        v.click(A::AskPrivately(at, 0), w, cx);
        assert!(v.session.editing_command.is_none());
        assert_eq!(v.get("question", cx), "Who brings the rice?");
        v.click(A::Ask, w, cx);
    });
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| {
        assert_eq!(v.action_count(), 1);
        assert_eq!(v.get("manual", cx).matches("My private note").count(), 1);
        assert_eq!(v.session.voice_entries.len(), 1);
    });
    assert_eq!(task(&dir, "voice")["plan_calls"], 1);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

/// One turn on the meeting's own thread hears the command and carries it out.
#[gpui_kit::test]
fn single_session_hears_a_spoken_command_and_runs_it_once(cx: &mut gpui_kit::TestAppContext) {
    use crate::desktop::talk::{Destination, Spoken};
    for persist in [true, false] {
        let (Recording { f, dir, context }, agent) =
            record_with_persistence(cx, AgentAudio::Single, persist);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let script = f.rt.spawn(async move {
            if persist {
                server.persist().await;
            } else {
                server.respond("config/read", json!({"config":{}})).await;
                let request = server.receive().await.unwrap();
                assert_eq!(request["params"]["ephemeral"], true);
                let mut response = started(&request["params"]["cwd"]);
                response["thread"]["ephemeral"] = json!(true);
                server
                    .send(json!({"id":request["id"],"result":response}))
                    .await;
                server
                    .respond("mcpServerStatus/list", json!({"data":[],"nextCursor":null}))
                    .await;
            }
            let p = server
                .respond("turn/start", json!({"turn":{"id":"spoken"}}))
                .await;
            assert_eq!(p["threadId"], "a");
            assert_eq!(p["outputSchema"], agent_tools::update());
            let text = message(&p);
            assert!(text.starts_with("### Private command\n"), "{text}");
            assert!(text.ends_with(r#""Add a tusk""#), "{text}");
            assert_eq!(p["input"].as_array().unwrap().len(), 2);
            let audio = p["input"][1]["url"].as_str().unwrap();
            assert!(audio.starts_with("data:audio/wav;base64,UklGR"));
            // The user's voice is no caption and no meeting audio.
            assert!(state(&p)["audio_map"].is_null());
            assert!(!text.contains("salmn"));
            server
                .answer(
                    "spoken",
                    &update(json!({"command_text":"Add a task to book a van",
                        "command_ops":[{"op":"add_task","text":"Book a van"}]})),
                    100,
                )
                .await;
            // Nothing recognized the words, but the clip has them.
            let p = server
                .respond("turn/start", json!({"turn":{"id":"unread"}}))
                .await;
            assert!(message(&p).ends_with(r#""""#), "{}", message(&p));
            assert_eq!(p["input"][1]["type"], "audio");
            let answer = json!({"command_text":"How many trays?","answer":"Forty."});
            server.answer("unread", &update(answer), 200).await;
            // Silence changes nothing, whatever the reply asks for and
            // whatever the recognizer made of the noise.
            for (turn, heard) in [("silent", json!(" ")), ("noise", json!(null))] {
                let p = server
                    .respond("turn/start", json!({"turn":{"id":turn}}))
                    .await;
                assert_eq!(p["input"][1]["type"], "audio");
                if turn == "noise" {
                    assert!(message(&p).ends_with(r#""Add a task""#));
                }
                let mut reply = everything();
                reply["command_text"] = heard;
                reply["command_ops"] = json!([{"op":"add_task","text":"Imagined"}]);
                server.stream_cards(turn, &reply).await;
                server.answer(turn, &update(reply), 300).await;
            }
            // An edited command is text on the same thread.
            let p = server.begin("edited").await;
            assert_eq!(message(&p), "### Private command\nBook a truck");
            server
                .answer("edited", &update(json!({"answer":"Done."})), 400)
                .await;
            // Meeting speech still arrives with its own clips.
            let p = server
                .respond("turn/start", json!({"turn":{"id":"meeting"}}))
                .await;
            assert_eq!(clips(&p), [1, 2, 3]);
            server.answer("meeting", &update(json!({})), 500).await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        let mut speak = |words: &str, sample: i16| {
            act(&f, cx, |v, w, cx| {
                let spoken = Spoken::new(words.into(), Some(vec![sample; 24_000]));
                let target = v.voice_target(cx);
                v.dispatch_spoken(4_000, Destination::Command, spoken, target, w, cx)
                    .unwrap();
                // Nothing can run the same command again meanwhile.
                let target = v.voice_target(cx);
                assert!(v.interpret_turn("Again".into(), target, w, cx).is_err());
            });
            f.until(cx, idle);
            let mut seen = None;
            act(&f, cx, |v, _, _| {
                let entries = v.session.voice_entries.iter();
                seen = Some((
                    entries.map(|e| (e.ms, e.text.clone())).collect::<Vec<_>>(),
                    v.session.command_feedback.clone().unwrap(),
                    v.action_count(),
                ));
            });
            seen.unwrap()
        };
        let heard = (4_000, "Add a task to book a van".to_owned());
        let (entries, feedback, tasks) = speak("Add a tusk", 500);
        assert_eq!(entries, std::slice::from_ref(&heard));
        assert_eq!(feedback.0, heard.1);
        assert_eq!(tasks, 1);
        let (entries, feedback, _) = speak("", 500);
        let asked = (4_000, "How many trays?".to_owned());
        assert_eq!(entries, [heard.clone(), asked.clone()]);
        assert_eq!(feedback, (asked.1.clone(), "Forty.".into()));
        let (entries, feedback, tasks) = speak("", 0);
        assert_eq!(entries, [heard.clone(), asked.clone()]);
        assert!(feedback.1.starts_with("Nothing heard"), "{}", feedback.1);
        assert_eq!(tasks, 1);
        // The recognized words stay in the history for an edit.
        let (entries, feedback, tasks) = speak("Add a task", 0);
        assert_eq!(entries, [heard, asked, (4_000, "Add a task".into())]);
        assert_eq!(feedback.0, "Add a task");
        assert!(feedback.1.starts_with("Nothing heard"), "{}", feedback.1);
        assert_eq!(tasks, 1);
        act(&f, cx, |v, w, cx| {
            untouched(v);
            assert!(v.hints.is_empty());
            v.click(A::EditVoice(0), w, cx);
            assert_eq!(v.get("question", cx), "Add a task to book a van");
            v.set("question", "Book a truck", w, cx);
            v.click(A::VoiceCommand(0), w, cx);
        });
        f.until(cx, idle);
        update_now(&f, cx);
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert!(v.message.is_empty(), "{}", v.message);
            assert!(!v.audio_lane());
            assert!(!v.transcript.contains("van") && !v.transcript.contains("truck"));
        });
        // No other session took part.
        assert_eq!(task(&dir, "voice")["plan_calls"], 5);
        let costs = json!(crate::costs::Report::load(&dir).unwrap());
        assert_eq!(costs["tasks"].as_array().unwrap().len(), 2, "{costs}");
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn spoken_commands_follow_the_audio_mode(cx: &mut gpui_kit::TestAppContext) {
    use crate::desktop::talk::{Destination, Spoken};
    let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        // begin() accepts text only.
        let p = server.begin("text").await;
        assert_eq!(
            message(&p),
            "### Private command
Clear hints"
        );
        let reply = json!({"command_text":"Invented","answer":"Done."});
        server.answer("text", &update(reply), 100).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, _, _| {
        for (mode, listener) in [
            (AgentAudio::Off, None),
            (AgentAudio::Ephemeral, Some(AgentAudio::Ephemeral)),
            (AgentAudio::Single, Some(AgentAudio::Single)),
        ] {
            v.prefs.agent_audio = mode;
            assert_eq!(v.command_listener(Destination::Command), listener);
            assert_eq!(v.command_listener(Destination::Question), None);
            assert_eq!(v.command_listener(Destination::Note), None);
        }
        v.prefs.agent_audio = AgentAudio::Off;
    });
    // The user left one session after speaking, so the clip goes nowhere.
    for (words, feedback) in [
        ("Clear hints", ("Clear hints", "Done.")),
        ("", ("", "Nothing heard. Hold and try again.")),
    ] {
        act(&f, cx, |v, w, cx| {
            let spoken = Spoken::new(words.into(), Some(vec![500; 24_000]));
            let target = v.voice_target(cx);
            v.dispatch_spoken(4_000, Destination::Command, spoken, target, w, cx)
                .unwrap();
        });
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            let (text, result) = v.session.command_feedback.as_ref().unwrap();
            assert_eq!((text.as_str(), result.as_str()), feedback);
            assert_eq!(v.session.voice_entries.len(), 1);
        });
    }
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn enabling_audio_during_recording_retains_noncontiguous_pending_turns(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (Recording { f, .. }, agent) = record(cx, AgentAudio::Off);
    act(&f, cx, |v, w, cx| {
        v.session.drafts.covered.extend([1, 3]);
        v.click(A::AgentAudio("ephemeral".into()), w, cx);
    });
    f.until(cx, idle);
    act(&f, cx, |v, _, _| {
        assert!(v.audio_lane());
        assert!(!v.audio_pending(&v.turns[0]));
        assert!(v.audio_pending(&v.turns[1]));
        assert!(!v.audio_pending(&v.turns[2]));
    });
    end(&f, cx, agent);
}

#[gpui_kit::test]
fn fast_mode_uses_confirmed_tiers_and_recovers_from_a_dead_transport(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::desktop::Flag;
    for case in ["ignored", "refused", "disconnected", "downgrade"] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
        if matches!(case, "ignored" | "downgrade") {
            agent.configure(crate::quality::AgentOptions {
                fast: true,
                audio: AgentAudio::Off,
                web_search: WebSearch::Disabled,
            });
        }
        let mut server = attach(&f, &agent, context.path());
        let script=f.rt.spawn(async move {
            if case=="downgrade" {
                server.respond("config/read",json!({"config":{}})).await;
                let req=server.receive().await.unwrap();
                let mut response=started(&req["params"]["cwd"]);
                response["serviceTier"]=json!("fast");
                server.send(json!({"id":req["id"],"result":response})).await;
                server.respond("mcpServerStatus/list",json!({"data":[],"nextCursor":null})).await;
                server.respond("thread/name/set",json!({})).await;
            }else{
                let p=server.persist().await;
                assert_eq!(p["config"]["features.fast_mode"],true);
                assert_eq!(p["serviceTier"]=="fast",case=="ignored");
            }
            if case!="ignored" {
                let req=server.receive().await.unwrap();
                assert_eq!(req["method"],"thread/settings/update");
                if case=="disconnected"{return;}
                server.send(json!({"id":req["id"],"error":{"code":-32600,"message":"tier unavailable"}})).await;
            }
            let p=server.begin("board").await;
            let settings:Value=serde_json::from_str(p["additionalContext"]["minuta_settings"]["value"].as_str().unwrap()).unwrap();
            assert_eq!(settings["capabilities"]["fast"],case=="downgrade");
            server.answer("board",&update(json!({})),100).await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        f.until(cx, |_| agent.thread().is_some());
        if case != "ignored" {
            act(&f, cx, |v, w, cx| {
                v.click(A::Toggle(Flag::AgentFast), w, cx)
            });
            f.until(cx, idle);
            act(&f, cx, |v, _, _| assert!(!v.message.is_empty(), "{case}"));
        } else {
            act(&f, cx, |v, _, _| {
                assert!(
                    v.session
                        .drafts
                        .listener
                        .as_ref()
                        .unwrap()
                        .notice()
                        .is_some()
                )
            });
        }
        if case == "disconnected" {
            f.run(cx, |v, _, cx| {
                assert!(
                    f.rt.block_on(agent.open(&v.read(cx).backend, &dir, ID))
                        .is_err()
                )
            });
            assert_eq!(f.rt.block_on(agent.reconnections()), 1);
        } else {
            assert_eq!(agent.fast_mode(), case == "downgrade");
            update_now(&f, cx);
            f.until(cx, idle);
        }
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn refused_steer_keeps_the_streamed_card(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let (release, wait) = tokio::sync::oneshot::channel::<()>();
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("t1").await;
        let mut fields = everything();
        fields["transcript_ops"] = json!([]);
        server.stream_cards("t1", &fields).await;
        let p = server.receive().await.unwrap();
        assert_eq!(p["method"], "turn/steer");
        server
            .send(json!({"id":p["id"],"error":{"code":-32600,"message":"no active turn to steer"}}))
            .await;
        wait.await.unwrap();
        server.answer("t1", &update(fields), 100).await;
        while server.receive().await.is_some() {}
    });
    spin(&f);
    act(&f, cx, |v, w, cx| {
        v.session.hint_requested = true;
        v.request("memory", w, cx).unwrap();
    });
    f.until(cx, |v| v.hints.iter().any(|h| !h.hidden));
    act(&f, cx, |v, w, cx| {
        v.session.hint_requested = true;
        v.preempt_agent(w, cx);
        assert!(v.session.drafts.agent.as_ref().unwrap().steering.is_some());
    });
    f.until(cx, |v| {
        v.session.drafts.agent.as_ref().unwrap().steering.is_none()
    });
    act(&f, cx, |v, _, _| {
        assert!(!v.hints[0].hidden);
        assert!(v.session.hint_requested);
    });
    release.send(()).unwrap();
    f.until(cx, idle);
    act(&f, cx, |v, _, _| {
        assert_eq!(v.hints.len(), 1);
        assert!(!v.hints[0].hidden && v.hints[0].record.is_some());
    });
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn explicit_refresh_retry_still_reviews_the_note(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("t0").await;
        server
            .answer("t0", &update(json!({"note_ops":complete_note()})), 100)
            .await;
        let p = server.begin("t1").await;
        assert_eq!(state(&p)["note_due"], true);
        server.answer("t1", "not json", 200).await;
        let p = server.begin("t2").await;
        let due = state(&p)["note_due"].clone();
        server.answer("t2", &update(json!({})), 300).await;
        while server.receive().await.is_some() {}
        due
    });
    spin(&f);
    act(&f, cx, |v, w, cx| {
        v.prefs.auto_notes = true;
        v.set("manual", "", w, cx);
        v.session.observed_note = Some(String::new());
    });
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        say(v, LATER, 30_000, cx);
        v.session.hint_due = None;
        v.session.urgent = false;
        v.click(A::Summary, w, cx);
    });
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        assert!(v.session.retry_analysis_at.is_some(), "{}", v.message);
        v.session.retry_analysis_at = Some(std::time::Instant::now());
        v.session.hint_due = None;
        v.session.urgent = false;
        v.session.listening_due = 0;
        v.automate(Duration::ZERO, w, cx);
        assert!(v.streams.contains_key("memory"));
    });
    f.until(cx, idle);
    end(&f, cx, agent);
    assert_eq!(
        f.rt.block_on(script).unwrap(),
        json!(true),
        "note_due on the retry"
    );
}

#[gpui_kit::test]
fn streamed_card_survives_parallel_correction_but_not_manual_edits(
    cx: &mut gpui_kit::TestAppContext,
) {
    for manual in [false, true] {
        let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Ephemeral);
        let mut server = attach(&f, &agent, context.path());
        let (release, wait) = tokio::sync::oneshot::channel();
        let script = f.rt.spawn(async move {
            server.persist().await;
            server.begin("t1").await;
            let fields = card("Can they deliver 40 trays?", json!([1]));
            server.stream_cards("t1", &fields).await;
            wait.await.unwrap();
            server.answer("t1", &update(fields), 100).await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        update_hint(&f, cx);
        f.until(cx, |v| v.hints.iter().any(|h| !h.hidden));
        act(&f, cx, |v, _, cx| {
            assert!(v.hints[0].record.is_none());
            if manual {
                let mut rows = (*v.turns).clone();
                rows[0].manual_edit = Some("We ordered trout".into());
                let text = v
                    .transcript
                    .replace("We ordered 40 trays of salmn", "We ordered trout");
                v.update_captions(text, rows, cx);
            } else {
                hear_salmon(v, cx);
            }
        });
        release.send(()).unwrap();
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert_eq!(v.hints.len(), 1);
            assert_eq!(v.hints[0].hidden, manual);
            assert_eq!(v.hints[0].record.is_none(), manual);
            assert!(
                v.transcript
                    .contains(if manual { "trout" } else { "salmon" })
            );
        });
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

async fn begin_deferred_review(server: &mut Peer) {
    server.persist().await;
    server.begin("first").await;
    server
        .answer("first", &update(json!({"note_ops":complete_note()})), 100)
        .await;
    let p = server.begin("board").await;
    assert_eq!(state(&p)["note_due"], false);
    server.answer("board", &update(json!({})), 200).await;
    let p = server.begin("review").await;
    assert_eq!(state(&p)["note_due"], true);
    assert_eq!(state(&p)["captions"], json!([]));
    assert!(message(&p).contains("Working note review"));
}

fn defer_note(f: &Fixture, cx: &mut gpui_kit::TestAppContext) {
    spin(f);
    act(f, cx, |v, _, _| v.meter["ms"] = json!(20_000));
    update_now(f, cx);
    f.until(cx, idle);
    act(f, cx, |v, _, cx| {
        v.prefs.metrics = true;
        say(v, LATER, 30_000, cx);
    });
    update_now(f, cx);
    f.until(cx, idle);
}

fn silent_tick(f: &Fixture, cx: &mut gpui_kit::TestAppContext, ms: u64, expected: bool) {
    act(f, cx, |v, w, cx| {
        v.meter["ms"] = json!(ms);
        v.session.hint_due = None;
        v.session.urgent = false;
        v.automate(Duration::ZERO, w, cx);
        assert_eq!(v.streams.contains_key("memory"), expected, "at {ms}");
    });
}

impl Peer {
    async fn refuse_update(&mut self, code: &str) -> Value {
        let mut request = self.receive().await.unwrap();
        assert_eq!(request["method"], "turn/start");
        self.send(
            json!({"id":request["id"],"error":{"code":-32001,"message":"offline",
            "data":{"codexErrorInfo":code}}}),
        )
        .await;
        request["params"].take()
    }
}

#[gpui_kit::test]
fn quiet_review_outage_waits_for_new_speech_unless_permanent(cx: &mut gpui_kit::TestAppContext) {
    for permanent in [false, true] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Single);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let script = f.rt.spawn(async move {
            server.persist().await;
            server.speech("first", &[1]).await;
            server
                .answer("first", &update(json!({"note_ops":complete_note()})), 100)
                .await;
            let p = server.speech("board", &[2]).await;
            assert_eq!(state(&p)["note_due"], false);
            server.answer("board", &update(json!({})), 200).await;
            for attempt in 1..=3 {
                let p = server
                    .refuse_update(if permanent && attempt == 3 {
                        "usageLimitExceeded"
                    } else {
                        "serverOverloaded"
                    })
                    .await;
                assert_eq!(state(&p)["note_due"], true);
                assert_eq!(state(&p)["captions"], json!([]));
                assert!(clips(&p).is_empty());
            }
            if !permanent {
                let p = server.speech("new", &[3]).await;
                assert_eq!(state(&p)["note_due"], true);
                assert!(message(&p).contains("Ben brings the rice"));
                server
                    .answer("new", &update(json!({"note_ops":complete_note()})), 300)
                    .await;
            }
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        for count in 1..=2 {
            act(&f, cx, |v, _, cx| {
                reveal(v, count, cx);
                v.meter["ms"] = json!(10_000 + count * 10_000);
            });
            update_now(&f, cx);
            f.until(cx, idle);
        }
        for attempt in 1..=3 {
            if attempt > 1 {
                act(&f, cx, |v, _, _| {
                    v.session.retry_analysis_at = Some(std::time::Instant::now())
                });
            }
            silent_tick(&f, cx, 70_000, true);
            f.until(cx, idle);
        }
        act(&f, cx, |v, _, cx| {
            assert_eq!(
                v.hint_status(cx),
                if permanent { "Failed" } else { "Retrying" }
            );
            assert_eq!(v.session.failed.contains(&"memory"), permanent);
            assert_eq!(v.session.retry_analysis_at.is_none(), permanent);
            if !permanent {
                v.session.retry_analysis_at = Some(std::time::Instant::now());
            }
        });
        silent_tick(&f, cx, 600_000, false);
        act(&f, cx, |v, _, cx| reveal(v, 3, cx));
        silent_tick(&f, cx, 610_000, !permanent);
        f.until(cx, idle);
        assert_eq!(agent.listened().contains(&3), !permanent);
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn deferred_note_catches_up_once_during_silence(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        begin_deferred_review(&mut server).await;
        server
            .answer(
                "review",
                &update(json!({"note_ops":note("The van arrives at noon.")})),
                300,
            )
            .await;
        assert!(server.receive().await.is_none());
    });
    f.resize(cx, 1450., 1080.);
    defer_note(&f, cx);
    f.run(cx, |_, w, cx| {
        w.render_frame(cx);
        assert!(
            w.find("astra-live-progress")
                .label()
                .unwrap()
                .contains("Update pending")
        );
    });
    for ms in [69_999, 70_000, 71_000, 120_000, 600_000] {
        silent_tick(&f, cx, ms, ms == 70_000);
        f.until(cx, idle);
    }
    act(&f, cx, |v, _, _| {
        assert_eq!(v.session.drafts.updated_ms, Some(70_000));
        let draft = v.session.drafts.ready.as_ref().unwrap();
        assert!(draft.text.contains("The van arrives at noon."));
        assert!(draft.speech.contains("The van arrives at noon"));
    });
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn unanswered_board_turn_keeps_its_review_deadline(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("first").await;
        server
            .answer("first", &update(json!({"note_ops":complete_note()})), 100)
            .await;
        for turn in ["board", "review", "retry"] {
            let p = server.begin(turn).await;
            assert_eq!(state(&p)["note_due"], turn != "board");
            if turn != "board" {
                assert!(message(&p).contains("### Still to cover"));
                assert!(message(&p).contains("The van arrives at noon"));
            }
            // No final message produces the same outcome as a settled timeout.
            server.finish(turn, "completed").await;
        }
        assert!(server.receive().await.is_none());
    });
    defer_note(&f, cx);
    for ms in [69_999, 70_000, 119_999, 120_000, 170_000, 600_000] {
        silent_tick(&f, cx, ms, matches!(ms, 70_000 | 120_000));
        f.until(cx, idle);
    }
    act(&f, cx, |v, _, _| {
        assert_eq!(v.session.drafts.updated_ms, Some(20_000));
        assert!(v.session.retry_analysis_at.is_none());
    });
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn refused_immediate_note_retries_once(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("first").await;
        server
            .answer("first", &update(json!({"note_ops":complete_note()})), 100)
            .await;
        for turn in ["due", "retry"] {
            let p = server.begin(turn).await;
            assert_eq!(state(&p)["note_due"], true);
            assert_eq!(message(&p).contains("Working note review"), turn == "retry");
            let missing = json!({"op":"remove_section","layer":"note","section_id":"missing"});
            server
                .answer(turn, &update(json!({"note_ops":[missing]})), 200)
                .await;
        }
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, _, _| v.meter["ms"] = json!(20_000));
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| say(v, LATER, 80_000, cx));
    update_now(&f, cx);
    f.until(cx, idle);
    for ms in [129_999, 130_000, 180_000, 600_000] {
        silent_tick(&f, cx, ms, ms == 130_000);
        f.until(cx, idle);
    }
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn refused_deferred_note_gets_one_more_review(cx: &mut gpui_kit::TestAppContext) {
    for case in ["retry", "pause", "partial", "speech", "skip", "stop"] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
        let mut server = attach(&f, &agent, context.path());
        let (release, wait) = tokio::sync::oneshot::channel();
        let script = f.rt.spawn(async move {
            begin_deferred_review(&mut server).await;
            wait.await.unwrap();
            let missing = json!({"op":"remove_section","layer":"note","section_id":"missing"});
            let mut ops = json!([missing]);
            if case == "partial" {
                ops.as_array_mut()
                    .unwrap()
                    .push(note("Accepted part.")[0].clone());
            }
            server
                .answer("review", &update(json!({"note_ops":ops})), 300)
                .await;
            let p = server.begin("next").await;
            assert_eq!(state(&p)["note_due"], true);
            assert!(state(&p)["last_results"]["note_ops"][0]["code"].is_string());
            assert_eq!(message(&p).contains("Recording stopped"), case == "stop");
            assert_eq!(
                message(&p).contains("Working note review"),
                !matches!(case, "stop" | "speech")
            );
            if case == "skip" {
                server
                    .item("started", "next", json!({"type":"commandExecution"}))
                    .await;
                server.respond("turn/interrupt", json!({})).await;
                server.finish("next", "interrupted").await;
            } else {
                let ops = if case == "partial" {
                    json!([missing])
                } else {
                    note("Delivery confirmed.")
                };
                server
                    .answer("next", &update(json!({"note_ops":ops})), 400)
                    .await;
            }
            if case == "stop" {
                server.respond("thread/name/set", json!({})).await;
                server.handover().await;
                server.respond("thread/settings/update", json!({})).await;
            }
            assert!(server.receive().await.is_none());
        });
        defer_note(&f, cx);
        silent_tick(&f, cx, 70_000, true);
        if case == "pause" {
            act(&f, cx, |v, _, _| v.paused = true);
        }
        release.send(()).unwrap();
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert_eq!(v.session.drafts.updated_ms, Some(20_000));
            assert!(v.session.retry_analysis_at.is_none());
            assert_eq!(
                v.session.drafts.delta.as_ref().unwrap().review_at,
                Some(120_000)
            );
        });
        let events = agent.replay_events();
        let review = events
            .iter()
            .rev()
            .find(|(_, e)| e["event"] == "accepted")
            .unwrap();
        assert_eq!(
            review.1["note_status"],
            if case == "partial" {
                "partial"
            } else {
                "rejected"
            }
        );
        silent_tick(&f, cx, 71_000, false);
        if case == "stop" {
            stop(&f, cx);
            let summary = store::document(&dir).unwrap().summary;
            let (overview, details) = store::note_parts(&summary);
            let (tldr, body) = store::note_layers(overview);
            assert!(tldr.contains("Delivery confirmed."));
            assert!(body.contains("Salmon ordered.") && details.contains("00:01"));
        } else {
            if case == "speech" {
                act(&f, cx, |v, _, cx| {
                    say(v, "[01:20] Ada · Delivery confirmed", 80_000, cx)
                });
                update_now(&f, cx);
            } else {
                silent_tick(&f, cx, 119_999, false);
                if case == "pause" {
                    silent_tick(&f, cx, 120_000, false);
                    act(&f, cx, |v, _, _| v.paused = false);
                }
                silent_tick(&f, cx, 120_000, true);
            }
            if case == "skip" {
                f.until(cx, |v| {
                    v.agent()
                        .unwrap()
                        .activity()
                        .is_some_and(|(kind, _)| kind == crate::quality::Activity::Reading)
                });
                act(&f, cx, |v, w, cx| v.click(A::SkipTurn, w, cx));
            }
            f.until(cx, idle);
            for ms in [120_000, 170_000, 600_000] {
                silent_tick(&f, cx, ms, false);
            }
            act(&f, cx, |v, _, _| {
                let (at, text) = match case {
                    "partial" => (20_000, "Accepted part."),
                    "skip" => (20_000, "40 trays."),
                    "speech" => (80_000, "Delivery confirmed."),
                    _ => (120_000, "Delivery confirmed."),
                };
                assert_eq!(v.session.drafts.updated_ms, Some(at), "{case}");
                assert!(
                    v.session.drafts.ready.as_ref().unwrap().text.contains(text),
                    "{case}"
                );
            });
        }
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn private_command_undo_restores_all_topic_statuses(cx: &mut gpui_kit::TestAppContext) {
    use crate::desktop::talk::Destination;
    let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script=f.rt.spawn(async move {
        server.persist().await;
        server.begin("setup").await;
        let create=|title:&str|json!({"op":"create_topic","title":title,"ref":null,"summary":null});
        server.answer("setup",&update(json!({"board_ops":[create("Order"),create("Delivery")]})),100).await;
        let p=server.begin("close").await;
        let topics=&state(&p)["topics"];
        let set=|i:usize,status:&str|json!({"op":"update_topic","topic_id":topics[i]["topic_id"],"title":null,"status":status,"summary":null});
        // Touch the first topic twice to verify undo reaches its original state.
        let ops=json!([set(0,"open"),set(1,"covered"),set(0,"covered")]);
        server.answer("close",&update(json!({"board_ops":ops})),200).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        v.click(A::Later(0), w, cx);
        v.dispatch_voice(
            3500,
            Destination::Command,
            "Cover Order and Delivery".into(),
            v.voice_target(cx),
            w,
            cx,
        )
        .unwrap();
    });
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        assert_eq!(v.topics.topics.len(), 2);
        assert!(
            v.topics
                .topics
                .iter()
                .all(|t| json!(t.status) == "covered" && t.fields["manual"] == true)
        );
        v.topics.topics.swap(0, 1);
        v.topics.topics[0].title = "Updated delivery".into();
        v.click(A::UndoTopic, w, cx);
        assert_eq!(v.topics.topics[0].title, "Updated delivery");
        assert_eq!(json!(v.topics.topics[0].status), "open");
        assert!(!v.topics.topics[0].fields.contains_key("manual"));
        assert_eq!(json!(v.topics.topics[1].status), "deferred");
        assert_eq!(v.topics.topics[1].fields["manual"], true);
        assert!(v.session.undo_topic.is_none());
    });
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn skipped_preview_does_not_schedule_a_review_before_the_next_audio_batch(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    capture(&dir);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("first").await;
        server
            .answer("first", &update(json!({"note_ops":complete_note()})), 100)
            .await;
        let p = server.begin("skip").await;
        assert_eq!(state(&p)["note_due"], false);
        server.stream_cards("skip", &everything()).await;
        server.respond("turn/interrupt", json!({})).await;
        server.finish("skip", "interrupted").await;
        let p = server
            .respond("turn/start", json!({"turn":{"id":"recover"}}))
            .await;
        assert_eq!(clips(&p), [2, 3]);
        assert!(message(&p).contains("### Still to cover"));
        assert_eq!(state(&p)["note_due"], true);
        server.answer("recover", &update(everything()), 300).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, _, cx| {
        v.meter["ms"] = json!(20_000);
        reveal(v, 1, cx);
    });
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| reveal(v, 2, cx));
    update_hint(&f, cx);
    f.until(cx, |v| v.hints.iter().any(|h| !h.hidden));
    act(&f, cx, |v, w, cx| v.click(A::SkipTurn, w, cx));
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        assert!(v.hints.iter().all(|h| h.hidden && h.record.is_none()));
        assert!(v.topics.topics.is_empty());
        v.meter["ms"] = json!(71_000);
        v.session.hint_due = None;
        v.session.urgent = false;
        v.automate(Duration::ZERO, w, cx);
        assert!(
            !v.streams.contains_key("memory"),
            "Skip must wait for new work"
        );
        v.click(A::AgentAudio("single".into()), w, cx);
    });
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| reveal(v, 3, cx));
    update_hint(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, _, _| {
        let visible = v.hints.iter().filter(|h| !h.hidden).collect::<Vec<_>>();
        assert_eq!(visible.len(), 1);
        assert!(visible[0].record.is_some());
    });
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

fn card(text: &str, sources: Value) -> Value {
    let mut fields = everything();
    fields["transcript_ops"] = json!([]);
    fields["note_ops"] = json!([]);
    fields["hint_ops"][0]["text"] = json!(text);
    fields["hint_ops"][0]["source_turn_ids"] = sources;
    fields
}

fn visible(v: &Desktop) -> Vec<&str> {
    v.hints
        .iter()
        .filter(|h| !h.hidden)
        .map(|h| h.text.as_str())
        .collect()
}

#[gpui_kit::test]
fn a_card_waits_for_the_next_turn_only_when_its_own_source_was_corrected(
    cx: &mut gpui_kit::TestAppContext,
) {
    // sources, card streamed before the edit, card survives the edit
    for (sources, streamed, kept) in [
        (json!([1]), false, false), // the reply was already being written
        (json!([1]), true, false),  // the preview was on screen before the edit
        (json!([2]), false, true),  // an unrelated correction costs nothing
        (json!([2]), true, true),
        (json!([]), false, true), // no caption behind the card
    ] {
        let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Ephemeral);
        let mut server = attach(&f, &agent, context.path());
        let (release, wait) = tokio::sync::oneshot::channel();
        let (started, ready) = tokio::sync::oneshot::channel();
        let text = if kept {
            "Confirm the rice delivery"
        } else {
            "Can they deliver 40 trays?"
        };
        let first = card(text, sources);
        let script = f.rt.spawn(async move {
            server.persist().await;
            let p = server.begin("t1").await;
            assert!(message(&p).contains("40 trays"));
            if streamed {
                server.stream_cards("t1", &first).await;
            }
            started.send(()).unwrap();
            wait.await.unwrap();
            server.answer("t1", &update(first), 100).await;
            if kept {
                assert!(server.receive().await.is_none());
                return;
            }
            // The correction starts the next turn without new speech.
            let p = server.begin("t2").await;
            assert!(message(&p).starts_with("### Corrected captions"));
            assert!(message(&p).contains("14 trays"));
            let result = &state(&p)["last_results"]["hint_ops"][0];
            assert_eq!(result["code"], "source_changed", "{result}");
            assert_eq!(state(&p)["guidance"]["live_hints"], true);
            server
                .answer(
                    "t2",
                    &update(card("Can they deliver 14 trays?", json!([1]))),
                    200,
                )
                .await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        update_hint(&f, cx);
        if streamed {
            f.until(cx, |v| !visible(v).is_empty());
        } else {
            f.rt.block_on(ready).unwrap();
        }
        act(&f, cx, |v, _, cx| {
            correct_caption(v, cx, 1, "40", "14", false);
            assert_eq!(!visible(v).is_empty(), streamed && kept);
        });
        release.send(()).unwrap();
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            let want: &[&str] = if kept { &[text] } else { &[] };
            assert_eq!(visible(v), want);
            // Other work in the reply is unaffected.
            assert_eq!(v.topics.topics.len(), 1);
        });
        if !kept {
            act(&f, cx, |v, w, cx| {
                v.automate(Duration::ZERO, w, cx);
                assert!(v.streams.contains_key("memory"));
            });
            f.until(cx, idle);
            act(&f, cx, |v, _, _| {
                assert_eq!(visible(v), ["Can they deliver 14 trays?"])
            });
        }
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn correction_retires_an_accepted_card_and_blocks_late_previews(cx: &mut gpui_kit::TestAppContext) {
    for case in ["plain", "reading", "pin"] {
        let (Recording { f, context, dir }, agent) = record(cx, AgentAudio::Ephemeral);
        let mut server = attach(&f, &agent, context.path());
        let (release, wait) = tokio::sync::oneshot::channel();
        let (finish, done) = tokio::sync::oneshot::channel();
        let script = f.rt.spawn(async move {
            server.persist().await;
            let p = server.begin("date").await;
            assert!(message(&p).contains("20 March"));
            let mut first = card("Confirm the delivery date", json!([4]));
            first["hint_ops"][0]["why"] = json!("Due on 20 March");
            server.answer("date", &update(first.clone()), 100).await;
            let p = server.begin("late").await;
            assert!(!message(&p).contains("20 March"));
            wait.await.unwrap();
            let mut late = card("Can they deliver by 20 March?", json!([4, 5]));
            late["board_ops"] = json!([]);
            late["hint_ops"][0]["intent"] = json!("deadline");
            let mut other = card("Ask who brings the rice", json!([2]))["hint_ops"][0].take();
            other["intent"] = json!("rice");
            late["hint_ops"].as_array_mut().unwrap().push(other);
            server.stream_cards("late", &late).await;
            done.await.unwrap();
            server.answer("late", &update(late), 200).await;
            if case != "pin" {
                let p = server.begin("repair").await;
                assert!(message(&p).contains("12 March"));
                assert_eq!(
                    state(&p)["last_results"]["hint_ops"][0]["code"],
                    "source_changed"
                );
                first["hint_ops"][0]["why"] = json!("Due on 12 March");
                first["board_ops"] = json!([]);
                server.answer("repair", &update(first), 300).await;
            }
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        act(&f, cx, |v, _, cx| {
            v.prefs.automatic = true;
            say(v, "[00:14] Ada · Due on 20 March", 40_000, cx)
        });
        update_hint(&f, cx);
        f.until(cx, idle);
        act(&f, cx, |v, _, cx| {
            assert_eq!(visible(v), ["Confirm the delivery date"]);
            if case == "pin" {
                v.change_hint(0, true, cx).unwrap();
            }
            say(v, "[00:20] Ben · Who can deliver?", 41_000, cx);
        });
        act(&f, cx, |v, w, cx| {
            v.request_with("memory", None, true, w, cx).unwrap()
        });
        f.until(cx, |_| agent.running());
        act(&f, cx, |v, _, cx| {
            v.hover = case == "reading";
            correct_caption(v, cx, 4, "20", "12", false);
            assert_eq!(visible(v).len(), usize::from(case != "plain"));
            v.hover = false;
            v.reveal_queued_hints(cx);
            assert_eq!(visible(v).len(), usize::from(case == "pin"));
        });
        release.send(()).unwrap();
        // The unrelated preview proves that the streamed prefix was processed.
        if case == "pin" {
            f.until(cx, |v| visible(v).contains(&"Ask who brings the rice"));
            act(&f, cx, |v, _, _| assert_eq!(visible(v).len(), 2));
        }
        finish.send(()).unwrap();
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert!(!visible(v).contains(&"Can they deliver by 20 March?"));
            assert!(visible(v).contains(&"Ask who brings the rice"));
            assert_eq!(v.hints[0].hidden, case != "pin");
        });
        if case != "pin" {
            assert_eq!(
                store::topics(&dir).unwrap().memory["history"][0]["state"],
                "source_changed"
            );
            act(&f, cx, |v, w, cx| {
                assert_eq!(v.session.hint_due, Some(v.ms()));
                v.automate(Duration::ZERO, w, cx);
                assert!(v.streams.contains_key("memory"));
            });
            f.until(cx, idle);
            act(&f, cx, |v, _, _| {
                assert!(
                    v.hints
                        .iter()
                        .any(|h| !h.hidden && h.why == "Due on 12 March")
                )
            });
        }
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn correction_waits_for_a_saved_edit_and_the_reader(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, context, dir }, agent) = record(cx, AgentAudio::Ephemeral);
    let mut server = attach(&f, &agent, context.path());
    let (release, wait) = tokio::sync::oneshot::channel();
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("count").await;
        let fields = card("Enough space for 40 trays?", json!([1]));
        server.stream_cards("count", &fields).await;
        wait.await.unwrap();
        server.answer("count", &update(fields), 100).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    update_hint(&f, cx);
    f.until(cx, |v| !visible(v).is_empty());
    act(&f, cx, |v, _, cx| {
        let blocker = dir.join("turns.tmp");
        std::fs::create_dir(&blocker).unwrap();
        let call = crate::quality::ToolCall {
            thread_id: "lane".into(),
            turn_id: "edit".into(),
            call_id: "change".into(),
            namespace: None,
            tool: "transcript_patch".into(),
            arguments: json!({"base_rev":v.transcript_revision().unwrap(),"ops":[
                {"op":"correct","turn_id":1,"heard":"salmn","likely":"salmon","reason":"clip","confidence":0.99,"spelling_only":true},
                {"op":"correct","turn_id":1,"heard":"40","likely":"14","reason":"clip","confidence":0.99}
            ]}),
            supported_result_format: None,
        };
        let failed = v.editor_call(&call, cx);
        assert_eq!(failed["code"], "save_failed", "{failed}");
        assert_eq!(v.transcript, TALK);
        assert!(!v.hints[0].hidden && !v.hints[0].retiring);
        std::fs::remove_dir(blocker).unwrap();
        v.hover = true;
        let receipt = v.editor_call(&call, cx);
        assert_eq!(receipt["status"], "ok", "{receipt}");
        assert_eq!(v.editor_call(&call, cx), receipt);
        assert!(v.transcript.contains("14 trays of salmon"));
        assert!(!v.hints[0].hidden && v.hints[0].retiring);
    });
    release.send(()).unwrap();
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| {
        assert_eq!(visible(v), ["Enough space for 40 trays?"]);
        assert!(v.hints[0].record.is_none());
        v.hover = false;
        v.reveal_queued_hints(cx);
        assert!(visible(v).is_empty());
    });
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}
