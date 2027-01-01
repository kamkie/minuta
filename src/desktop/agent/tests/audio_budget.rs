use super::*;

// Each synthetic caption has two seconds of mono PCM and one WAV header.
const CLIP: usize = 96_044;

#[gpui_kit::test]
fn voice_renewal_timeout_keeps_the_scheduled_process_restart(cx: &mut gpui_kit::TestAppContext) {
    use crate::desktop::talk::{Destination, Spoken};
    let (Recording { f, dir, context }, agent) =
        record_with_persistence(cx, AgentAudio::Single, false);
    capture(&dir);
    agent.set_audio_budget(2 * CLIP);
    let mut server = attach(&f, &agent, context.path());
    let (client, stream) = duplex(1 << 20);
    let mut next = peer(stream);
    let script = f.rt.spawn(async move {
        server.temporary_or_resume(false).await;
        server.speech("first", &[1]).await;
        server.miss_deadline("first", 100).await;
        server.speech("second", &[2]).await;
        server.miss_deadline("second", 200).await;
        server.renew(false).await;
        let p = server
            .respond("turn/start", json!({"turn":{"id":"voice"}}))
            .await;
        assert_eq!(p["threadId"], "b");
        assert_eq!(p["input"][1]["type"], "audio");
        assert!(message(&p).contains("Recheck the folder instructions"));
        tokio::time::pause();
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(46)).await;
        tokio::time::resume();
        let p = server.respond("turn/interrupt", json!({})).await;
        assert_eq!(p["turnId"], "voice");
        server.complete_on_b("voice", None).await;
        assert!(server.receive().await.is_none());
        next.temporary_or_resume(false).await;
        let retry = next.speech("retry", &[1, 2]).await;
        assert!(!message(&retry).contains("Private command"));
        next.answer("retry", &update(json!({"note_ops":complete_note()})), 100)
            .await;
        assert!(next.receive().await.is_none());
    });
    spin(&f);
    f.rt.block_on(agent.replace_on_reconnect(client));
    for count in 1..=2 {
        act(&f, cx, |v, _, cx| reveal(v, count, cx));
        update_now(&f, cx);
        f.until(cx, idle);
    }
    assert!(agent.delayed());
    act(&f, cx, |v, w, cx| {
        let target = v.voice_target(cx);
        v.dispatch_spoken(
            4_000,
            Destination::Command,
            Spoken::new("How many?".into(), Some(vec![500; 24_000])),
            target,
            w,
            cx,
        )
        .unwrap();
    });
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| v.automate(Duration::ZERO, w, cx));
    f.until(cx, idle);
    assert_eq!(f.rt.block_on(agent.reconnections()), 1);
    assert_eq!(agent.listened(), [1, 2].into());
    assert!(!agent.delayed());
    assert!(
        agent
            .replay_events()
            .iter()
            .any(|(_, e)| e["event"] == "rotated"
                && e["task"] == "voice"
                && e["audio_bytes"] == 2 * CLIP
                && e["next_bytes"] == 48_044)
    );
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn injected_speech_and_voice_share_the_batch_budget(cx: &mut gpui_kit::TestAppContext) {
    use crate::desktop::talk::{Destination, Spoken};
    let (Recording { f, dir, context }, agent) =
        record_with_options(cx, AgentAudio::Single, false, true);
    capture(&dir);
    // Neither the command nor the injected clip alone would force renewal.
    agent.set_audio_budget(310_000);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.temporary_or_resume(false).await;
        server.speech("first", &[1]).await;
        server
            .answer("first", &live_update(true, complete_note()), 100)
            .await;
        let injection = server.respond("thread/inject_items", json!({})).await;
        assert_eq!(injection["threadId"], "a");
        let p = server
            .respond("turn/start", json!({"turn":{"id":"voice"}}))
            .await;
        assert_eq!(p["input"][1]["type"], "audio");
        server
            .answer(
                "voice",
                &update(json!({"command_text":"How many?","answer":"Forty."})),
                200,
            )
            .await;
        let p = server.speech("review", &[]).await;
        assert_eq!(state(&p)["review_clips"], json!([2]));
        server
            .answer("review", &live_update(false, json!([])), 300)
            .await;
        server.renew(false).await;
        let p = server.speech("third", &[3]).await;
        assert_eq!(p["threadId"], "b");
        assert!(message(&p).contains("Meeting background"));
        server
            .complete_on_b("third", Some(live_update(false, json!([]))))
            .await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, _, cx| reveal(v, 1, cx));
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        reveal(v, 2, cx);
        f.rt.block_on(agent.stage(&v.backend, &dir, ID, json!({"turn_id":2})));
        let target = v.voice_target(cx);
        v.dispatch_spoken(
            4_000,
            Destination::Command,
            Spoken::new("How many?".into(), Some(vec![500; 24_000])),
            target,
            w,
            cx,
        )
        .unwrap();
    });
    f.until(cx, idle);
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| reveal(v, 3, cx));
    update_now(&f, cx);
    f.until(cx, idle);
    assert_eq!(agent.listened(), [1, 2, 3].into());
    assert!(
        agent
            .replay_events()
            .iter()
            .any(|(_, e)| e["event"] == "rotated" && e["audio_bytes"] == 2 * CLIP + 48_044)
    );
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn failed_renewal_uses_normal_backoff_and_keeps_the_queue(cx: &mut gpui_kit::TestAppContext) {
    for failure in [
        "unsubscribe",
        "start",
        "overloaded",
        "unauthorized",
        "verification",
    ] {
        let (Recording { f, dir, context }, agent) =
            record_with_persistence(cx, AgentAudio::Single, false);
        capture(&dir);
        agent.set_audio_budget(CLIP);
        let mut server = attach(&f, &agent, context.path());
        let (client, stream) = duplex(1 << 20);
        let mut next = peer(stream);
        let script = f.rt.spawn(async move {
            server.temporary_or_resume(false).await;
            server.speech("first", &[1]).await;
            server
                .answer("first", &update(json!({"note_ops":complete_note()})), 100)
                .await;
            if failure == "unsubscribe" {
                server.reject_unsubscribe().await;
            } else {
                server.respond("thread/unsubscribe", json!({})).await;
                server.respond("config/read", json!({"config":{}})).await;
                let req = server.receive().await.unwrap();
                assert_eq!(req["method"], "thread/start");
                if failure == "verification" {
                    // A saved thread is never an acceptable temporary successor.
                    server
                        .send(json!({"id":req["id"],"result":started(&req["params"]["cwd"])}))
                        .await;
                    server.respond("thread/unsubscribe", json!({})).await;
                } else {
                    let mut error = json!({"code":-32603,"message":"internal"});
                    if failure == "overloaded" {
                        error["data"] = json!({"codexErrorInfo":"serverOverloaded"});
                    } else if failure == "unauthorized" {
                        error["data"] = json!({"codexErrorInfo":"unauthorized"});
                    }
                    server.send(json!({"id":req["id"],"error":error})).await;
                }
            }
            assert!(server.receive().await.is_none());
            if failure == "unauthorized" {
                return;
            }
            next.temporary_or_resume(false).await;
            let p = next.speech("retry", &[2]).await;
            assert!(message(&p).contains("Meeting background"));
            next.answer("retry", &update(json!({})), 100).await;
            assert!(next.receive().await.is_none());
        });
        spin(&f);
        f.rt.block_on(agent.replace_on_reconnect(client));
        for count in 1..=2 {
            act(&f, cx, |v, _, cx| reveal(v, count, cx));
            update_now(&f, cx);
            f.until(cx, idle);
        }
        assert_eq!(agent.listened(), [1].into());
        if failure == "unauthorized" {
            act(&f, cx, |v, _, _| {
                assert!(v.session.failed.contains(&"memory"));
                assert!(v.session.retry_analysis_at.is_none());
            });
            assert_eq!(f.rt.block_on(agent.reconnections()), 0);
            end(&f, cx, agent);
            f.rt.block_on(script).unwrap();
            continue;
        }
        act(&f, cx, |v, w, cx| {
            assert!(v.session.retry_analysis_at.unwrap() > std::time::Instant::now());
            v.automate(Duration::ZERO, w, cx);
            assert!(v.streams.is_empty());
            v.session.retry_analysis_at = Some(std::time::Instant::now());
            v.automate(Duration::ZERO, w, cx);
            assert!(v.streams.contains_key("memory"));
        });
        f.until(cx, idle);
        assert_eq!(agent.listened(), [1, 2].into());
        assert_eq!(f.rt.block_on(agent.reconnections()), 1);
        assert!(
            !agent
                .replay_events()
                .iter()
                .any(|(_, e)| e["event"] == "rotated")
        );
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

impl Peer {
    async fn reject_unsubscribe(&mut self) {
        let req = self.receive().await.unwrap();
        assert_eq!(req["method"], "thread/unsubscribe");
        self.send(json!({"id":req["id"],"error":{"code":-32603,"message":"internal"}}))
            .await;
    }

    async fn renew(&mut self, editor: bool) {
        let p = self.respond("thread/unsubscribe", json!({})).await;
        assert_eq!(p["threadId"], "a");
        self.successor(editor).await;
    }

    async fn successor(&mut self, editor: bool) {
        if editor {
            self.respond(
                "account/read",
                json!({"account":{"type":"chatgpt","email":"a@example.com"}}),
            )
            .await;
        } else {
            self.respond("config/read", json!({"config":{}})).await;
        }
        let req = self.receive().await.unwrap();
        assert_eq!(req["method"], "thread/start");
        assert_eq!(req["params"]["ephemeral"], true);
        let mut response = started(&req["params"]["cwd"]);
        response["thread"] = json!({"id":"b","ephemeral":true});
        if editor {
            response["isolatedDynamicTools"] = json!(true);
            response["instructionSources"] = json!([]);
            assert!(req["params"]["dynamicTools"].is_array());
        }
        self.send(json!({"id":req["id"],"result":response})).await;
        if !editor {
            self.respond("mcpServerStatus/list", json!({"data":[],"nextCursor":null}))
                .await;
        }
    }

    async fn complete_on_b(&mut self, turn: &str, reply: Option<String>) {
        if let Some(text) = reply {
            self.send(
                json!({"method":"item/completed","params":{"threadId":"b","turnId":turn,
                "item":{"type":"agentMessage","phase":"final_answer","text":text}}}),
            )
            .await;
        }
        self.send(json!({"method":"turn/completed","params":{"threadId":"b",
            "turn":{"id":turn,"status":"completed","error":null}}}))
            .await;
    }
}

#[gpui_kit::test]
fn renews_only_for_new_audio_and_reseeds_at_stop(cx: &mut gpui_kit::TestAppContext) {
    for action in [
        "normal",
        "timeout",
        "refused",
        "saved",
        "stop",
        "during",
        "after",
        "request",
        "direct",
        "note",
        "no_folder",
    ] {
        let saved = action == "saved";
        let (Recording { f, dir, context }, agent) =
            record_with_context(cx, AgentAudio::Single, saved, false, action != "no_folder");
        capture(&dir);
        // Priority defers a one-byte crossing, up to the hard limit.
        let defer = matches!(action, "request" | "direct" | "note");
        agent.set_audio_budget(if action == "normal" {
            3 * CLIP - 1
        } else {
            2 * CLIP - usize::from(defer)
        });
        let mut server = attach(&f, &agent, context.path());
        let stopping = matches!(action, "stop" | "during" | "after");
        let (released, boundary) = tokio::sync::oneshot::channel();
        let (resume, wait) = tokio::sync::oneshot::channel();
        let script = f.rt.spawn(async move {
            if saved {
                server.persist().await;
            } else {
                server.temporary_or_resume(false).await;
            }
            server.speech("first", &[1]).await;
            server
                .answer("first", &update(json!({"note_ops":complete_note()})), 100)
                .await;
            if action == "refused" {
                let req = server.receive().await.unwrap();
                assert_eq!(req["method"], "turn/start");
                assert_eq!(clips(&req["params"]), [2]);
                server
                    .send(
                        json!({"id":req["id"],"error":{"code":-32001,"message":"offline",
                    "data":{"codexErrorInfo":"serverOverloaded"}}}),
                    )
                    .await;
            }
            // Exactly at the budget, even after a refused start.
            let second = server.speech("second", &[2]).await;
            match action {
                "request" => assert_eq!(state(&second)["guidance"]["requested"], true),
                "direct" => assert_eq!(state(&second)["guidance"]["direct"], true),
                "note" => assert_eq!(state(&second)["note_due"], true),
                _ => {}
            }
            if action == "timeout" {
                server.miss_deadline("second", 200).await;
            } else {
                server.answer("second", &update(json!({})), 200).await;
            }
            if action == "during" {
                server.respond("thread/unsubscribe", json!({})).await;
                released.send(()).unwrap();
                wait.await.unwrap();
                server.successor(false).await;
            } else if !saved {
                server.renew(false).await;
            }
            let ids: &[u64] = if action == "timeout" { &[2, 3] } else { &[3] };
            let p = server.speech("last", ids).await;
            assert_eq!(p["threadId"], if saved { "a" } else { "b" });
            assert!(state(&p)["review_clips"].is_null());
            assert_eq!(message(&p).contains("Meeting background"), !saved);
            assert_eq!(
                message(&p).contains("Recheck the folder instructions"),
                !saved && action != "no_folder"
            );
            assert_eq!(message(&p).contains("40 trays of salmn"), !saved);
            if !saved {
                assert_eq!(state(&p)["note"]["tldr"], "40 trays.");
            }
            let reply = update(json!({"note_ops":complete_note(),"transcript_ops":[{
                "op":"correct","turn_id":3,"heard":"Friday","likely":"Monday",
                "reason":"audio","confidence":0.99,"vocabulary":null}]}));
            if saved {
                server.answer("last", &reply, 300).await;
            } else {
                server.complete_on_b("last", Some(reply)).await;
            }
            if stopping && let Some(req) = server.receive().await {
                assert_eq!(req["method"], "turn/start");
                assert!(clips(&req["params"]).is_empty());
                server
                    .send(json!({"id":req["id"],"result":{"turn":{"id":"final"}}}))
                    .await;
                server
                    .complete_on_b("final", Some(update(json!({"note_ops":complete_note()}))))
                    .await;
            }
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        for count in 1..=3 {
            act(&f, cx, |v, _, cx| reveal(v, count, cx));
            if action == "stop" && count == 3 {
                stop(&f, cx);
                break;
            }
            if defer && count == 2 {
                act(&f, cx, |v, w, cx| {
                    v.session.hint_requested = action == "request";
                    v.session.urgent = action == "direct";
                    if action == "note" {
                        v.meter["ms"] = json!(100_000);
                    }
                    v.request_with("memory", None, action == "direct", w, cx)
                        .unwrap();
                });
            } else {
                update_now(&f, cx);
            }
            if action == "during" && count == 3 {
                f.until(cx, |_| !boundary.is_empty());
                f.rt.block_on(boundary).unwrap();
                act(&f, cx, |v, _, _| {
                    v.recording = false;
                    v.end_after = true;
                    v.session.finishing = true;
                });
                resume.send(()).unwrap();
                f.finish(cx);
                break;
            }
            f.until(cx, idle);
            if action == "after" && count == 3 {
                stop(&f, cx);
            }
            if action == "refused" && count == 2 {
                act(&f, cx, |v, _, _| v.session.refresh_board = true);
                update_now(&f, cx);
                f.until(cx, idle);
            }
        }
        assert_eq!(agent.listened(), [1, 2, 3].into(), "{action}");
        assert_eq!(f.rt.block_on(agent.reconnections()), 0);
        assert_eq!(
            agent.thread().map(|(t, _)| t.id),
            saved.then(|| "a".to_string())
        );
        let events = agent.replay_events();
        let rotations = events
            .iter()
            .filter(|(_, e)| e["event"] == "rotated")
            .collect::<Vec<_>>();
        assert_eq!(rotations.len(), usize::from(!saved));
        if !saved {
            let event = &rotations[0].1;
            assert_eq!(
                event["reason"],
                if action == "normal" {
                    "audio_budget"
                } else {
                    "audio_hard_limit"
                }
            );
            assert_eq!(event["audio_bytes"], 2 * CLIP);
            assert_eq!(event["next_bytes"], CLIP);
            assert_eq!(event["previous_thread"], "a");
            assert_eq!(event["thread"], "b");
        }
        if stopping {
            let doc = store::document(&dir).unwrap();
            assert!(doc.transcript.contains("Monday"), "{}", doc.transcript);
            let (overview, details) = store::note_parts(&doc.summary);
            let (intro, note) = store::note_layers(overview);
            assert!(intro.contains("40 trays.") && note.contains("Salmon ordered."));
            assert!(details.contains("00:01 · Ada"));
        }
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn editor_renews_below_its_token_limit(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, .. }, agent) = record(cx, AgentAudio::Ephemeral);
    capture(&dir);
    agent.set_audio_budget(2 * CLIP);
    let mut lane = attach_lane(&f, &agent);
    let script = f.rt.spawn(async move {
        lane.isolate().await;
        let p = lane
            .respond("turn/start", json!({"turn":{"id":"one"}}))
            .await;
        assert_eq!(lane_clips(&p), [1, 2]);
        lane.finish("one", "completed").await;
        lane.renew(true).await;
        let p = lane
            .respond("turn/start", json!({"turn":{"id":"two"}}))
            .await;
        assert_eq!(p["threadId"], "b");
        assert_eq!(lane_clips(&p), [3]);
        lane.complete_on_b("two", None).await;
        assert!(lane.receive().await.is_none());
    });
    spin(&f);
    for count in [2, 3] {
        act(&f, cx, |v, w, cx| {
            reveal(v, count, cx);
            v.meter["ms"] = json!(count * 40_000);
            assert!(v.drive_editor(w, cx));
        });
        f.until(cx, idle);
    }
    act(&f, cx, |v, w, cx| assert!(!v.drive_editor(w, cx)));
    assert!(
        agent
            .replay_events()
            .iter()
            .any(|(_, e)| e["event"] == "rotated" && e["task"] == "corrections")
    );
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn failed_editor_renewal_retries_only_the_new_clip(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, .. }, agent) = record(cx, AgentAudio::Ephemeral);
    capture(&dir);
    agent.set_audio_budget(CLIP);
    let mut lane = attach_lane(&f, &agent);
    let first = f.rt.spawn(async move {
        lane.isolate().await;
        let p = lane
            .respond("turn/start", json!({"turn":{"id":"first"}}))
            .await;
        assert_eq!(lane_clips(&p), [1]);
        lane.finish("first", "completed").await;
        lane.reject_unsubscribe().await;
        assert!(lane.receive().await.is_none());
    });
    spin(&f);
    for count in 1..=2 {
        act(&f, cx, |v, w, cx| {
            reveal(v, count, cx);
            v.meter["ms"] = json!(count * 40_000);
            assert!(v.drive_editor(w, cx));
        });
        f.until(cx, idle);
    }
    let mut next = attach_lane(&f, &agent);
    let second = f.rt.spawn(async move {
        next.isolate().await;
        let p = next
            .respond("turn/start", json!({"turn":{"id":"retry"}}))
            .await;
        assert_eq!(lane_clips(&p), [2]);
        next.finish("retry", "completed").await;
        assert!(next.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, w, cx| {
        assert!(!v.drive_editor(w, cx));
        v.meter["ms"] = json!(95_000);
        assert!(v.drive_editor(w, cx));
    });
    f.until(cx, idle);
    assert_eq!(
        agent
            .replay_events()
            .iter()
            .filter(|(_, e)| e["event"] == "accepted")
            .count(),
        2
    );
    end(&f, cx, agent);
    f.rt.block_on(first).unwrap();
    f.rt.block_on(second).unwrap();
}

#[gpui_kit::test]
fn failed_renewal_at_stop_drains_more_than_eight_pending_clips(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) =
        record_with_persistence(cx, AgentAudio::Single, false);
    let (lines, rows) = backlog(&dir);
    agent.set_audio_budget(370_000);
    let mut server = attach(&f, &agent, context.path());
    let (client, stream) = duplex(1 << 20);
    let mut next = peer(stream);
    let script = f.rt.spawn(async move {
        server.temporary_or_resume(false).await;
        server.speech("first", &[1, 2, 3, 5, 6, 7, 8, 9, 10]).await;
        server
            .answer("first", &update(json!({"note_ops":complete_note()})), 100)
            .await;
        server.reject_unsubscribe().await;
        assert!(server.receive().await.is_none());
        next.temporary_or_resume(false).await;
        let p = next
            .speech("retry", &[11, 12, 13, 14, 15, 16, 17, 18])
            .await;
        assert!(message(&p).contains("Meeting background"));
        assert!(message(&p).contains("Recheck the folder instructions"));
        assert_eq!(state(&p)["note"]["tldr"], "40 trays.");
        next.answer("retry", &update(json!({})), 100).await;
        let p = next.speech("last", &[19, 20, 21, 22, 23, 24]).await;
        assert!(!message(&p).contains("Meeting background"));
        assert!(!message(&p).contains("Recheck the folder instructions"));
        next.answer("last", &update(json!({"note_ops":complete_note()})), 200)
            .await;
        if let Some(req) = next.receive().await {
            assert_eq!(req["method"], "turn/start");
            assert!(message(&req["params"]).contains("Recording stopped"));
            next.send(json!({"id":req["id"],"result":{"turn":{"id":"final"}}}))
                .await;
            next.answer("final", &update(json!({"note_ops":complete_note()})), 300)
                .await;
        }
    });
    spin(&f);
    f.rt.block_on(agent.replace_on_reconnect(client));
    act(&f, cx, |v, _, cx| {
        v.update_captions(lines[..10].join("\n"), rows[..10].to_vec(), cx)
    });
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| {
        v.update_captions(lines.join("\n"), rows, cx)
    });
    stop(&f, cx);
    f.rt.block_on(script).unwrap();
    assert_eq!(agent.listened(), (1..=24).filter(|id| *id != 4).collect());
    assert_eq!(f.rt.block_on(agent.reconnections()), 1);
    let doc = store::document(&dir).unwrap();
    let (overview, details) = store::note_parts(&doc.summary);
    let (intro, note) = store::note_layers(overview);
    assert!(intro.contains("40 trays.") && note.contains("Salmon ordered."));
    assert!(details.contains("00:01 · Ada"));
}
