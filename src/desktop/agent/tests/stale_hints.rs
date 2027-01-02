//! Hint cards whose cited captions the audio editor corrects.
use super::*;
use crate::{
    desktop::{hint_key, opportunities},
    quality::ToolCall,
};
use tokio::sync::oneshot;

const DATE: &str = "[00:14] Ben · The launch is on 20 March";
const STALE: &str = "Ask whether 20 March suits the client";
const FRESH: &str = "Ask whether 12 March suits the client";
const OTHER: &str = "Mention the rice";

fn card(text: &str, sources: Value, requested: bool) -> Value {
    json!({"op":"show","kind":"suggest","text":text,"why":"It is open","intent":hint_key(text),
        "source_turn_ids":sources,"topic_id":null,"subject":text,"requested":requested,
        "request_turn_id":null,"qa":null,"importance":null,"merge_targets":null})
}

/// One card about the date in caption 4 and one about caption 2.
fn cards(requested: bool) -> Value {
    json!({"board_ops":[],
        "hint_ops":[card(STALE, json!([4]), requested), card(OTHER, json!([2]), false)]})
}

/// A change by the audio lane next to the agent.
fn edit(v: &mut Desktop, id: &str, op: Value, cx: &mut gpui_kit::Context<Desktop>) {
    let rev = v.transcript_revision().unwrap();
    let reply = v.editor_call(
        &ToolCall {
            thread_id: "lane".into(),
            turn_id: "e".into(),
            call_id: id.into(),
            namespace: None,
            tool: "transcript_patch".into(),
            arguments: json!({"base_rev":rev,"ops":[op]}),
            supported_result_format: None,
        },
        cx,
    );
    assert_eq!(reply["results"][0]["status"], "ok", "{reply}");
}

fn correct(turn: u64, heard: &str, likely: &str) -> Value {
    json!({"op":"correct","turn_id":turn,"heard":heard,"likely":likely,"reason":"clip","confidence":0.99})
}

fn fix_date(v: &mut Desktop, cx: &mut gpui_kit::Context<Desktop>) {
    edit(v, "date", correct(4, "20", "12"), cx);
    assert!(v.transcript.contains("12 March"));
}

fn shown(v: &Desktop) -> Vec<&str> {
    let visible = v.hints.iter().filter(|h| !h.hidden);
    visible.map(|h| h.text.as_str()).collect()
}

fn stage(v: &Desktop, text: &str) -> Value {
    let rows = opportunities::history(&v.topics);
    rows.iter().find(|r| r["text"] == text).unwrap()["state"].clone()
}

fn start(f: &Fixture, cx: &mut gpui_kit::TestAppContext) {
    spin(f);
    act(f, cx, |v, _, cx| {
        v.prefs.automatic = true;
        v.prefs.listen = true;
        say(v, DATE, 40_000, cx);
    });
}

/// Ask for an update with hints, as the timer or the button does.
fn ask(f: &Fixture, cx: &mut gpui_kit::TestAppContext, requested: bool) {
    act(f, cx, |v, w, cx| {
        v.meter["ms"] = json!(80_000);
        v.session.listening_due = 0;
        v.session.hint_requested = requested;
        v.session.hint_due = (!requested).then_some(0);
        v.automate(Duration::ZERO, w, cx);
        assert!(v.streams.contains_key("memory"));
    });
}

/// One tick without new speech. Returns whether it asks for a hint.
fn silence(f: &Fixture, cx: &mut gpui_kit::TestAppContext) -> bool {
    let mut asks = false;
    act(f, cx, |v, w, cx| {
        assert_eq!(v.turns.len(), 4);
        v.meter["ms"] = json!(v.ms() + 20_000);
        v.automate(Duration::ZERO, w, cx);
        asks = v.streams.contains_key("memory") && v.session.hint_run.is_some();
    });
    asks
}

/// A recording whose first update has shown both cards. The script returns
/// the later turns that were asked for a hint.
fn with_cards(
    cx: &mut gpui_kit::TestAppContext,
    first: Value,
) -> (Recording, Agent, tokio::task::JoinHandle<Vec<Value>>) {
    with_requested_cards(cx, first, false)
}

fn with_requested_cards(
    cx: &mut gpui_kit::TestAppContext,
    mut first: Value,
    requested: bool,
) -> (Recording, Agent, tokio::task::JoinHandle<Vec<Value>>) {
    let (recording, agent) = record(cx, AgentAudio::Off);
    let f = &recording.f;
    let mut server = attach(f, &agent, recording.context.path());
    first["note_ops"] = complete_note();
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("t0").await;
        server.answer("t0", &update(first), 100).await;
        let mut turns = vec![];
        let mut count = 1;
        // A correction also starts ordinary updates, which show no hints.
        while let Some(mut request) = server.receive().await {
            assert_eq!(request["method"], "turn/start");
            let id = format!("t{count}");
            server
                .send(json!({"id":request["id"],"result":{"turn":{"id":id}}}))
                .await;
            server
                .send(json!({"method":"turn/started","params":{"threadId":"a","turn":{"id":id}}}))
                .await;
            let p = request["params"].take();
            let asks = state(&p)["guidance"]["live_hints"] == true;
            let hints = if asks {
                json!([card(FRESH, json!([4]), false)])
            } else {
                json!([])
            };
            count += 1;
            server
                .answer(&id, &update(json!({"hint_ops":hints})), count * 100)
                .await;
            if asks {
                turns.push(p);
            }
        }
        turns
    });
    start(f, cx);
    ask(f, cx, requested);
    f.until(cx, idle);
    act(f, cx, |v, _, _| assert_eq!(shown(v), [STALE, OTHER]));
    (recording, agent, script)
}

#[gpui_kit::test]
fn a_correction_in_flight_blocks_the_stale_preview_and_card(cx: &mut gpui_kit::TestAppContext) {
    for requested in [false, true] {
        let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
        let mut server = attach(&f, &agent, context.path());
        let (corrected, wait) = oneshot::channel();
        let (release, previewed) = oneshot::channel();
        let script = f.rt.spawn(async move {
            server.persist().await;
            let p = server.begin("live").await;
            assert!(message(&p).contains("20 March"));
            wait.await.unwrap();
            let mut fields = cards(requested);
            server.stream_cards("live", &fields).await;
            previewed.await.unwrap();
            fields["note_ops"] = complete_note();
            server.answer("live", &update(fields), 100).await;
            // Nobody speaks. The correction alone earns another chance.
            let p = server.begin("again").await;
            assert!(message(&p).contains("### Corrected captions"), "{p}");
            assert!(message(&p).contains("12 March"));
            let s = state(&p);
            assert_eq!(s["guidance"]["live_hints"], true);
            assert_eq!(s["guidance"]["requested"] == true, requested);
            let results = &s["last_results"]["hint_ops"];
            assert_eq!(results[0]["code"], "source_changed", "{s}");
            assert_eq!(results[1]["status"], "ok");
            let hints = json!([card(FRESH, json!([4]), requested)]);
            server
                .answer("again", &update(json!({"hint_ops":hints})), 200)
                .await;
            assert!(server.receive().await.is_none());
        });
        start(&f, cx);
        ask(&f, cx, requested);
        f.until(cx, |_| agent.running());
        act(&f, cx, |v, _, cx| fix_date(v, cx));
        corrected.send(()).unwrap();
        f.until(cx, |v| !shown(v).is_empty());
        act(&f, cx, |v, _, _| {
            assert!(v.streams.contains_key("memory"));
            assert_eq!(shown(v), [OTHER]);
        });
        release.send(()).unwrap();
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert_eq!(shown(v), [OTHER]);
            assert_eq!(opportunities::history(&v.topics).len(), 1);
        });
        assert!(silence(&f, cx));
        f.until(cx, idle);
        act(&f, cx, |v, _, _| assert_eq!(shown(v), [OTHER, FRESH]));
        assert!(!silence(&f, cx), "one correction asks once");
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn a_correction_withdraws_the_shown_card_and_asks_again(cx: &mut gpui_kit::TestAppContext) {
    for (requested, automatic) in [(false, true), (true, true), (true, false), (false, false)] {
        let (Recording { f, dir, .. }, agent, script) =
            with_requested_cards(cx, cards(requested), requested);
        act(&f, cx, |v, _, cx| {
            v.prefs.automatic = automatic;
            fix_date(v, cx);
            assert_eq!(shown(v), [OTHER]);
            assert_eq!(stage(v, STALE), "withdrawn");
            assert_eq!(stage(v, OTHER), "live");
        });
        let saved = std::fs::read_to_string(dir.join("topics.json")).unwrap();
        assert!(saved.contains("withdrawn"));
        // On demand nobody asked for an automatic card, so none replaces it.
        let again = requested || automatic;
        assert_eq!(silence(&f, cx), again, "{requested} {automatic}");
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            let expected: &[&str] = if again { &[OTHER, FRESH] } else { &[OTHER] };
            assert_eq!(shown(v), expected);
        });
        assert!(!silence(&f, cx), "one correction asks once");
        f.until(cx, idle);
        end(&f, cx, agent);
        let turns = f.rt.block_on(script).unwrap();
        assert_eq!(turns.len(), usize::from(again));
        if let Some(p) = turns.first() {
            assert!(message(p).contains("12 March"));
            assert_eq!(state(p)["guidance"]["requested"] == true, !automatic);
        }
    }
}

#[gpui_kit::test]
fn a_correction_that_was_taken_back_leaves_the_card_in_flight(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let (corrected, wait) = oneshot::channel();
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("live").await;
        wait.await.unwrap();
        server.answer("live", &update(cards(false)), 100).await;
        assert!(server.receive().await.is_none());
    });
    start(&f, cx);
    ask(&f, cx, false);
    f.until(cx, |_| agent.running());
    act(&f, cx, |v, _, cx| {
        fix_date(v, cx);
        edit(v, "back", correct(4, "12", "20"), cx);
        assert!(v.transcript.contains("20 March"));
    });
    corrected.send(()).unwrap();
    f.until(cx, idle);
    act(&f, cx, |v, _, _| assert_eq!(shown(v), [STALE, OTHER]));
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn a_steered_caption_counts_with_the_wording_that_was_sent(cx: &mut gpui_kit::TestAppContext) {
    for back in [true, false] {
        let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
        let mut server = attach(&f, &agent, context.path());
        let (corrected, wait) = oneshot::channel();
        let script = f.rt.spawn(async move {
            server.persist().await;
            let p = server.begin("live").await;
            assert!(!message(&p).contains("20 March"));
            let steer = server.receive().await.unwrap();
            assert_eq!(steer["method"], "turn/steer");
            assert!(message(&steer["params"]).contains("20 March"));
            server
                .send(json!({"id":steer["id"],"result":{"turnId":"live"}}))
                .await;
            wait.await.unwrap();
            server.answer("live", &update(cards(true)), 100).await;
            while server.receive().await.is_some() {}
        });
        spin(&f);
        act(&f, cx, |v, w, cx| {
            v.session.hint_due = None;
            v.request("memory", w, cx).unwrap();
        });
        f.until(cx, |_| agent.running());
        act(&f, cx, |v, w, cx| {
            say(v, DATE, 40_000, cx);
            v.session.hint_requested = true;
            v.preempt_agent(w, cx);
            assert!(v.session.drafts.agent.as_ref().unwrap().steering.is_some());
        });
        f.until(cx, |v| {
            v.session.drafts.agent.as_ref().unwrap().steering.is_none()
        });
        act(&f, cx, |v, _, cx| {
            fix_date(v, cx);
            if back {
                edit(v, "back", correct(4, "12", "20"), cx);
            }
        });
        corrected.send(()).unwrap();
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            let expected: &[&str] = if back { &[STALE, OTHER] } else { &[OTHER] };
            assert_eq!(shown(v), expected);
        });
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn a_private_command_counts_with_the_wording_that_was_sent(cx: &mut gpui_kit::TestAppContext) {
    for back in [true, false] {
        let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
        let mut server = attach(&f, &agent, context.path());
        let script =
            f.rt.spawn(async move { while server.receive().await.is_some() {} });
        // The calls a command makes before and after its turn. Only the audio
        // lane corrects captions meanwhile.
        start(&f, cx);
        act(&f, cx, |v, _, cx| {
            v.session.voice_pending = true;
            let call = |tool: &str, arguments: Value| ToolCall {
                thread_id: "a".into(),
                turn_id: "command".into(),
                call_id: tool.into(),
                namespace: None,
                tool: tool.into(),
                arguments,
                supported_result_format: None,
            };
            let state = v.command_call(&call("command_state", json!({})), cx);
            fix_date(v, cx);
            if back {
                edit(v, "back", correct(4, "12", "20"), cx);
            }
            let show = json!({"base_rev":state["state"]["hint_rev"],
                "ops":[card(STALE, json!([4]), true)]});
            let reply = v.command_call(&call("hint", show), cx);
            let result = &reply["results"][0];
            if back {
                assert_eq!(result["status"], "ok", "{reply}");
                assert_eq!(shown(v), [STALE]);
            } else {
                assert_eq!(result["code"], "source_changed", "{reply}");
                assert!(shown(v).is_empty());
            }
            v.session.voice_pending = false;
        });
        end(&f, cx, agent);
        script.abort();
    }
}

#[gpui_kit::test]
fn a_correction_taken_back_after_a_join_leaves_the_card_in_flight(
    cx: &mut gpui_kit::TestAppContext,
) {
    for back in [true, false] {
        let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
        let mut server = attach(&f, &agent, context.path());
        let (corrected, wait) = oneshot::channel();
        let script = f.rt.spawn(async move {
            server.persist().await;
            server.begin("live").await;
            wait.await.unwrap();
            server.answer("live", &update(cards(false)), 100).await;
            while server.receive().await.is_some() {}
        });
        spin(&f);
        act(&f, cx, |v, _, cx| {
            v.prefs.automatic = true;
            v.prefs.listen = true;
            // Only captions of one speaker can be joined.
            say(v, &DATE.replace("Ben", "Ada"), 40_000, cx);
            let mut rows = (*v.turns).clone();
            for (i, r) in rows.iter_mut().enumerate() {
                let start = i as u64 * 1000;
                r.audio_file = "audio.wav".into();
                r.span = Some(crate::store::TurnSpan {
                    start,
                    end: start + 800,
                    source: 1,
                });
            }
            store::save_turns(&store::folder(&v.backend.root, ID).unwrap(), &rows).unwrap();
            let text = v.transcript.clone();
            v.update_captions(text, rows, cx);
        });
        ask(&f, cx, false);
        f.until(cx, |_| agent.running());
        act(&f, cx, |v, _, cx| {
            let rows = (*v.turns).clone();
            let (a, b) = (rows[2].visible(), rows[3].visible());
            let joined = json!([{"turn_id":3,"text":format!("{a} {b}")}]);
            edit(
                v,
                "join",
                json!({"op":"resegment","turn_ids":[3, 4],"rows":joined}),
                cx,
            );
            assert!(v.turns[3].visible().is_empty());
            edit(v, "date", correct(3, "20", "12"), cx);
            if back {
                edit(v, "back", correct(3, "12", "20"), cx);
            }
        });
        corrected.send(()).unwrap();
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            let expected: &[&str] = if back { &[STALE, OTHER] } else { &[OTHER] };
            assert_eq!(shown(v), expected);
        });
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn on_demand_a_pinned_preview_already_answers_the_request(cx: &mut gpui_kit::TestAppContext) {
    for pin in [true, false] {
        let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
        let mut server = attach(&f, &agent, context.path());
        let (corrected, wait) = oneshot::channel();
        let script = f.rt.spawn(async move {
            server.persist().await;
            server.begin("live").await;
            let mut fields = cards(true);
            server.stream_cards("live", &fields).await;
            wait.await.unwrap();
            fields["note_ops"] = complete_note();
            server.answer("live", &update(fields), 100).await;
            while server.receive().await.is_some() {}
        });
        start(&f, cx);
        act(&f, cx, |v, _, _| v.prefs.automatic = false);
        ask(&f, cx, true);
        f.until(cx, |v| shown(v).len() == 2);
        act(&f, cx, |v, _, cx| {
            if pin {
                let i = v.hints.iter().position(|h| h.text == STALE).unwrap();
                v.change_hint(i, true, cx).unwrap();
            }
            edit(v, "rice", correct(2, "rice", "pasta"), cx);
        });
        corrected.send(()).unwrap();
        f.until(cx, idle);
        act(&f, cx, |v, _, _| assert_eq!(shown(v), [STALE]));
        assert!(!silence(&f, cx), "the request has its card");
        end(&f, cx, agent);
        script.abort();
    }
}

#[gpui_kit::test]
fn on_demand_an_automatic_sibling_of_a_requested_card_is_not_replaced(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (Recording { f, .. }, agent, script) = with_requested_cards(cx, cards(true), true);
    act(&f, cx, |v, _, cx| {
        v.prefs.automatic = false;
        edit(v, "rice", correct(2, "rice", "pasta"), cx);
        assert_eq!(shown(v), [STALE]);
        assert_eq!(stage(v, OTHER), "withdrawn");
    });
    assert!(!silence(&f, cx), "nobody asked for the automatic card");
    f.until(cx, idle);
    // The card next to it was requested.
    act(&f, cx, |v, _, cx| fix_date(v, cx));
    assert!(silence(&f, cx));
    f.until(cx, idle);
    end(&f, cx, agent);
    assert_eq!(f.rt.block_on(script).unwrap().len(), 1);
}

#[gpui_kit::test]
fn a_stale_pinned_card_is_still_stale_after_the_meeting_is_reopened(
    cx: &mut gpui_kit::TestAppContext,
) {
    for resume in [true, false] {
        let (Recording { f, .. }, agent, script) = with_cards(cx, cards(false));
        act(&f, cx, |v, _, cx| {
            v.change_hint(0, true, cx).unwrap();
            fix_date(v, cx);
            assert_eq!(shown(v), [STALE, OTHER]);
            // Stop, then read the meeting from disk again.
            v.recording = false;
            v.session.drafts.delta = None;
        });
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
        act(&f, cx, |v, w, cx| {
            v.hints.clear();
            v.click(A::Open(ID.into()), w, cx);
        });
        f.until(cx, |v| v.pending == 0 && !v.hints.is_empty());
        act(&f, cx, |v, w, cx| {
            assert_eq!(shown(v), [STALE]);
            if resume {
                v.recording = true;
                v.begin_session();
                v.session.drafts.delta = Some(Default::default());
            }
            v.automate(Duration::ZERO, w, cx);
            assert_eq!(shown(v), [STALE]);
            let pinned = v.hints.iter().position(|h| h.pinned).unwrap();
            v.change_hint(pinned, true, cx).unwrap();
            v.automate(Duration::ZERO, w, cx);
            assert!(shown(v).is_empty());
            assert_eq!(stage(v, STALE), "withdrawn");
        });
    }
}

#[gpui_kit::test]
fn corrections_that_leave_the_evidence_alone_keep_every_card(cx: &mut gpui_kit::TestAppContext) {
    for case in ["spelling", "same reply", "another caption"] {
        let mut first = cards(false);
        if case == "same reply" {
            let mut op = correct(4, "20", "12");
            op["vocabulary"] = Value::Null;
            first["transcript_ops"] = json!([op]);
        }
        let (Recording { f, .. }, agent, script) = with_cards(cx, first);
        act(&f, cx, |v, _, cx| match case {
            "spelling" => {
                let mut op = correct(4, "launch", "Launch-day");
                op["spelling_only"] = json!(true);
                edit(v, "spelling", op, cx);
            }
            "same reply" => assert!(v.transcript.contains("12 March")),
            _ => edit(v, "other", correct(1, "40", "14"), cx),
        });
        assert!(!silence(&f, cx), "{case}");
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert_eq!(shown(v), [STALE, OTHER], "{case}");
        });
        end(&f, cx, agent);
        assert!(f.rt.block_on(script).unwrap().is_empty());
    }
}

#[gpui_kit::test]
fn a_card_next_to_an_answer_from_a_corrected_caption_uses_the_new_wording(
    cx: &mut gpui_kit::TestAppContext,
) {
    // The answer quotes the correction, so that is applied before the card.
    let mut first = cards(false);
    first["board_ops"] = json!([
        {"op":"create_topic","title":"Launch","summary":null,"ref":"launch"},
        {"op":"open_question","topic_id":"launch","text":"When is the launch?","intent":"launch-date",
            "turn_ids":[2],"known":null,"gaps":null,"ref":"when"},
        {"op":"update_question","question_id":"when","state":"answered","known":null,"gaps":null,
            "answer":"12 March","answer_turn_id":4,"answer_quote":"on 12 March","speaker_independent":null}
    ]);
    let mut op = correct(4, "20", "12");
    op["vocabulary"] = Value::Null;
    first["transcript_ops"] = json!([op]);
    let (Recording { f, .. }, agent, script) = with_cards(cx, first);
    act(&f, cx, |v, _, _| {
        assert!(v.transcript.contains("12 March"));
        assert_eq!(v.topics.topics[0].questions[0].known, "12 March");
    });
    assert!(!silence(&f, cx), "Astra knows its own correction");
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| {
        assert_eq!(shown(v), [STALE, OTHER]);
        edit(v, "again", correct(4, "12", "13"), cx);
        assert_eq!(shown(v), [OTHER]);
        assert_eq!(stage(v, STALE), "withdrawn");
    });
    assert!(silence(&f, cx));
    f.until(cx, idle);
    end(&f, cx, agent);
    assert_eq!(f.rt.block_on(script).unwrap().len(), 1);
}

#[gpui_kit::test]
fn a_stale_card_stays_while_it_is_read_or_pinned(cx: &mut gpui_kit::TestAppContext) {
    for pinned in [false, true] {
        let (Recording { f, .. }, agent, script) = with_cards(cx, cards(false));
        act(&f, cx, |v, _, cx| {
            if pinned {
                v.change_hint(0, true, cx).unwrap();
            } else {
                v.hover = true;
            }
            fix_date(v, cx);
        });
        assert!(!silence(&f, cx));
        f.until(cx, idle);
        act(&f, cx, |v, _, cx| {
            assert_eq!(shown(v), [STALE, OTHER]);
            assert_eq!(stage(v, STALE), "live");
            if pinned {
                v.change_hint(0, true, cx).unwrap();
            } else {
                v.hover = false;
            }
        });
        assert!(silence(&f, cx));
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert_eq!(shown(v), [OTHER, FRESH]);
            assert_eq!(stage(v, STALE), "withdrawn");
        });
        end(&f, cx, agent);
        assert_eq!(f.rt.block_on(script).unwrap().len(), 1);
    }
}

#[gpui_kit::test]
fn a_stale_preview_outlasts_its_update_only_while_it_is_read(cx: &mut gpui_kit::TestAppContext) {
    for (requested, pin) in [(false, false), (false, true), (true, false), (true, true)] {
        let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Off);
        let mut server = attach(&f, &agent, context.path());
        let (release, wait) = oneshot::channel();
        let script = f.rt.spawn(async move {
            server.persist().await;
            server.begin("live").await;
            let mut fields = cards(requested);
            fields["hint_ops"].as_array_mut().unwrap().pop();
            server.stream_cards("live", &fields).await;
            wait.await.unwrap();
            fields["note_ops"] = complete_note();
            server.answer("live", &update(fields), 100).await;
            let mut asked = vec![];
            let mut count = 1;
            while let Some(mut request) = server.receive().await {
                let p = request["params"].take();
                let guidance = state(&p)["guidance"].take();
                if guidance["live_hints"] == true {
                    asked.push(guidance["requested"] == true);
                }
                let id = format!("t{count}");
                count += 1;
                server
                    .send(json!({"id":request["id"],"result":{"turn":{"id":id}}}))
                    .await;
                server.answer(&id, &update(json!({})), count * 100).await;
            }
            // One follow-up, which still answers the same request.
            assert_eq!(asked, [requested]);
        });
        start(&f, cx);
        ask(&f, cx, requested);
        f.until(cx, |v| !shown(v).is_empty());
        act(&f, cx, |v, _, cx| {
            v.hover = true;
            fix_date(v, cx);
            assert_eq!(shown(v), [STALE]);
        });
        release.send(()).unwrap();
        f.until(cx, idle);
        for _ in 0..2 {
            assert!(!silence(&f, cx), "the user is still reading");
            f.until(cx, idle);
        }
        act(&f, cx, |v, _, cx| {
            assert_eq!(shown(v), [STALE]);
            if pin {
                v.change_hint(0, true, cx).unwrap();
                assert_eq!(stage(v, STALE), "live");
            }
            v.hover = false;
        });
        assert!(silence(&f, cx));
        f.until(cx, idle);
        assert!(!silence(&f, cx), "one correction asks once");
        f.until(cx, idle);
        act(&f, cx, |v, _, cx| {
            assert_eq!(shown(v).is_empty(), !pin);
            if pin {
                v.change_hint(0, true, cx).unwrap();
            }
        });
        // Letting go of the pinned card asks for nothing new either.
        assert!(!silence(&f, cx), "one correction asks once");
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert!(shown(v).is_empty());
            if pin {
                assert_eq!(stage(v, STALE), "withdrawn");
            }
        });
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}
