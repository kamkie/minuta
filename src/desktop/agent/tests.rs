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

const TALK: &str = "[00:01] Ada · We ordered 40 trays of salmn\n\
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
    let mut all = json!({"summary_line":"Noted.","board_ops":[],"note_ops":[],"hint_ops":[]});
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

struct Recording {
    f: Fixture,
    dir: PathBuf,
    context: tempfile::TempDir,
}

/// A recording in agent mode with TALK on screen and no connection yet.
fn record(cx: &mut gpui_kit::TestAppContext, audio: AgentAudio) -> (Recording, Agent) {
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
            v.session.mode = Some(Mode::Device);
            v.set("final_model", "gpt-6.3-astra", w, cx);
            v.click(A::AstraNotes("agent".into()), w, cx);
            assert!(v.agent_mode(cx));
            v.check_agent().unwrap();
            let rows = (*v.turns).clone();
            v.update_captions(String::new(), vec![], cx);
            v.recording = true;
            v.begin_session();
            v.start_agent(w, cx);
            v.meter["ms"] = json!(20_000);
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
        assert!(p.get("outputSchema").is_none());
        server.answer("t0", "I will apply the rubric.", 100).await;

        let p = server.begin("t1").await;
        assert_eq!(p["effort"], "low");
        assert_eq!(p["outputSchema"], agent_tools::update(true));
        let text = message(&p);
        assert!(text.contains("### Live transcript 00:01–00:09\n[00:01] Ada · We ordered"), "{text}");
        // People read this message in Codex Desktop. IDs stay in the context.
        assert!(!text.contains("turn_id") && !text.contains("_rev"), "{text}");
        let s = state(&p);
        assert_eq!(s["captions"], json!([[1, "00:01"], [2, "00:05"], [3, "00:09"]]));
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
            "hint_ops":[{"op":"show","kind":"suggest","text":"Confirm the delivery time","why":"It is open",
                "intent":"delivery","topic_id":"new-1","subject":null,"requested":null,"request_turn_id":null,
                "qa":null,"importance":null,"merge_targets":null}],
            "note_ops":[
                {"op":"set_title","title":"Party plan"},
                {"op":"set_tldr","markdown":"The salmon is ordered."},
                {"op":"upsert_section","section_id":"order","heading":"Order","markdown":"- 40 trays of salmon","after_section_id":null}
            ],
            "transcript_ops":[{"op":"correct","turn_id":1,"heard":"salmn","likely":"salmon",
                "reason":"glossary","confidence":0.99,"vocabulary":null}]
        }));
        server.answer("t1", &reply, 200).await;

        let p = server.begin("t2").await;
        assert_eq!(message(&p), "### Live transcript 00:14–00:14\n[00:14] Ben · The van arrives at noon\n");
        let s = state(&p);
        assert_eq!(s["topics"][0]["title"], "Party food");
        assert_eq!(s["note"]["sections"][0]["section_id"], "order");
        // New IDs and rejections come back with the next batch.
        let results = s["last_results"]["board_ops"].as_array().unwrap();
        assert_eq!(results[0]["topic_id"], s["topics"][0]["topic_id"]);
        assert!(results[1]["entry_id"].is_string());
        assert_eq!(results[4]["code"], "unknown_topic");
        server.answer("t2", &update(json!({"transcript_ops":[]})), 300).await;

        // The note was already current, so Stop goes straight to the handover.
        let p = server.respond("thread/name/set", json!({})).await;
        assert_eq!(p["name"], "Minuta · Review");
        let p = server.begin("t3").await;
        assert!(p.get("outputSchema").is_none());
        assert_eq!(p["additionalContext"], json!({}));
        let text = message(&p);
        assert!(text.starts_with("### Meeting finished"));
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
        server.answer("t3", "The salmon is ordered.", 400).await;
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
    assert!(note.contains("40 trays of salmon"));
    // Three live turns are live analysis. The closing one belongs to the note.
    let costs = json!(crate::costs::Report::load(&dir).unwrap());
    let input = |mode: &str| {
        let tasks = costs["tasks"].as_array().unwrap();
        tasks.iter().find(|t| t["mode"] == mode).unwrap()["input"].clone()
    };
    assert_eq!((input("memory"), input("final")), (json!(300), json!(100)));
}

#[gpui_kit::test]
fn agent_urgent_request_steers_the_running_turn(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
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
        let hint = json!([{"op":"show","kind":"suggest","text":"Ask for the van's number","why":"Noon is close",
            "intent":"van","topic_id":null,"subject":"Delivery","requested":true,"request_turn_id":null,
            "qa":null,"importance":null,"merge_targets":null}]);
        server.answer("t1", &update(json!({"hint_ops":hint})), 100).await;

        // The next urgent request finds no turn it could join.
        let p = server.begin("t2").await;
        // The answered request covered the caption it brought.
        assert!(message(&p).starts_with("### Live transcript 00:20–00:20"), "{}", message(&p));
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
        // Its captions are already part of the thread.
        assert!(!message(&p).contains("40 trays"), "{}", message(&p));
        let note = json!([{"op":"set_tldr","markdown":"The salmon is ordered."}]);
        server
            .answer("t2", &update(json!({"note_ops":note})), 200)
            .await;
        server.respond("thread/name/set", json!({})).await;
        server.begin("t3").await;
        // A failed closing message still leaves a usable thread.
        server.finish("t3", "failed").await;
        loop {
            let request = server.receive().await.unwrap();
            assert_ne!(request["method"], "thread/delete");
            if request["method"] == "thread/settings/update" {
                assert_eq!(request["params"]["approvalPolicy"], "on-request");
            }
            server.send(json!({"id":request["id"],"result":{}})).await;
            if request["method"] == "thread/settings/update" {
                break;
            }
        }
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
        assert!(v.session.drafts.ready.is_none());
        assert_eq!(v.last_analysis, v.transcript);
    });
    stop(&f, cx);
    f.rt.block_on(script).unwrap();
    let note = std::fs::read_to_string(dir.join("summary.md")).unwrap();
    assert!(note.contains("The salmon is ordered."));
}

/// Audio and an archive for TALK, as the recorder leaves them after Stop.
fn capture(dir: &Path) {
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
            !p["developerInstructions"]
                .as_str()
                .unwrap()
                .contains("transcript_ops")
        );
        let p = server.begin("t1").await;
        // The other session owns the captions.
        assert_eq!(p["outputSchema"], agent_tools::update(false));
        assert!(p["outputSchema"]["properties"]["transcript_ops"].is_null());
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
    let schema = agent_tools::update(true);
    strict(&schema);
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
            assert!(sources.starts_with(t("Instructions")) && sources.ends_with("/AGENTS.md"));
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
            "Live audio corrections",
            "The thread stays in Codex history on this PC (~/.codex) and in Codex Desktop. Deleting the meeting in Minuta leaves it there.",
            "Astra cannot edit files during the meeting. On Windows this mode doesn't limit reading to the chosen folder and doesn't block network access by commands.",
            "Astra sends search queries based on the meeting to the web.",
            "Uses the ChatGPT plan signed in to Codex. Unavailable in private meetings.",
            "Open in Codex",
            "Skip this update",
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
    // The choices are fixed while a meeting is recorded.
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
