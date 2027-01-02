use super::*;

/// Accept the title, the closing message and the settings of a saved thread.
async fn hand_over(server: &mut Peer) {
    server.respond("thread/name/set", json!({})).await;
    server.handover().await;
    server.respond("thread/settings/update", json!({})).await;
    assert!(server.receive().await.is_none());
}

/// Answer with a thread of 210,000 tokens, from a response or a compaction.
async fn grow(server: &mut Peer, turn: &str, text: &str, compacted: bool) {
    let item = json!({"type":"agentMessage","phase":"final_answer","text":text});
    server.item("completed", turn, item).await;
    if compacted {
        server.usage(turn, [200, 0, 10], [200, 0, 10]).await;
        let item = json!({"type":"contextCompaction","id":"c"});
        server.item("completed", turn, item).await;
        let count = |input: u64, output: u64, total: u64| {
            json!({"totalTokens":total,"inputTokens":input,"cachedInputTokens":0,
                "outputTokens":output,"reasoningOutputTokens":0})
        };
        let usage = json!({"total":count(200, 10, 210),"last":count(0, 0, 210_000)});
        server
            .send(json!({"method":"thread/tokenUsage/updated","params":{
                "threadId":server.thread,"turnId":turn,"tokenUsage":usage}}))
            .await;
    } else {
        server.usage(turn, [210_100, 0, 20], [210_000, 0, 10]).await;
    }
    server.finish(turn, "completed").await;
}

fn saved_thread(dir: &Path) -> Option<String> {
    store::read(dir).unwrap().codex_thread_id
}

/// Consecutive timeouts after each live update since the last call.
fn streaks(agent: &Agent) -> Vec<u64> {
    let events = agent.replay_events();
    let live = events.iter().filter(|(_, e)| e["event"] == "live_outcome");
    live.map(|(_, e)| e["details"]["timeout_streak"].as_u64().unwrap())
        .collect()
}

fn spare() -> (tokio::io::DuplexStream, Peer) {
    let (client, stream) = duplex(1 << 20);
    (client, peer(stream))
}

#[gpui_kit::test]
fn failed_recovery_pauses_updates_and_stop_finishes_from_text(cx: &mut gpui_kit::TestAppContext) {
    for (audio, failure, answered) in [
        (AgentAudio::Single, "timeout", true),
        (AgentAudio::Single, "timeout", false),
        (AgentAudio::Single, "invalid", false),
        (AgentAudio::Single, "refused", true),
        (AgentAudio::Single, "lost", false),
        (AgentAudio::Off, "timeout", false),
        (AgentAudio::Off, "invalid", true),
        (AgentAudio::Ephemeral, "timeout", false),
        (AgentAudio::Ephemeral, "lost", true),
    ] {
        let single = audio == AgentAudio::Single;
        let (Recording { f, dir, context }, agent) = record(cx, audio);
        if audio != AgentAudio::Ephemeral {
            // The separate audio lane has nothing to send without a recording.
            capture(&dir);
        }
        let mut old = attach(&f, &agent, context.path());
        let ((recovery, mut next), (fallback, mut last)) = (spare(), spare());
        (next.thread, last.thread) = ("b", "c");
        let script = f.rt.spawn(async move {
            old.persist().await;
            old.speech("first", if single { &[1] } else { &[] }).await;
            old.answer("first", &update(json!({"note_ops":complete_note()})), 100)
                .await;
            for (i, (turn, clip)) in [("stall1", 2), ("stall2", 3)].into_iter().enumerate() {
                let p = old.respond("turn/start", json!({"turn":{"id":turn}})).await;
                assert_eq!(clips(&p).contains(&clip), single, "{turn}");
                let item = json!({"type":"contextCompaction","id":turn});
                old.item("completed", turn, item).await;
                old.miss_deadline(turn, 200 + 100 * i as u64).await;
            }
            assert!(old.receive().await.is_none());

            next.persist().await;
            let request = next.receive().await.unwrap();
            assert_eq!(request["method"], "turn/start");
            let p = &request["params"];
            assert_eq!(p["threadId"], "b");
            assert_eq!(clips(p), if single { vec![2, 3] } else { vec![] });
            assert!(message(p).contains("Meeting background"));
            assert!(message(p).contains("40 trays of salmn"));
            assert!(message(p).contains("Who brings the rice?"));
            assert_eq!(state(p)["note"]["tldr"], "40 trays.");
            if failure == "refused" {
                let error = json!({"code":-32001,"message":"offline",
                    "data":{"codexErrorInfo":"serverOverloaded"}});
                next.send(json!({"id":request["id"],"error":error})).await;
            } else if failure != "lost" {
                let turn = json!({"turn":{"id":"recovery"}});
                next.send(json!({"id":request["id"],"result":turn})).await;
                if failure == "timeout" {
                    next.miss_deadline("recovery", 100).await;
                } else {
                    next.answer("recovery", "{}", 100).await;
                }
            }
            // No later probe reaches this thread, and neither does Stop.
            if failure == "lost" {
                drop(next);
            } else {
                assert!(next.receive().await.is_none());
            }

            last.persist().await;
            let p = last.begin("final").await;
            assert!(message(&p).starts_with("### Recording stopped"));
            assert!(message(&p).contains("We ordered 40 trays of salmon"));
            assert!(message(&p).contains("The van arrives at noon"));
            assert!(state(&p)["review_clips"].is_null());
            assert_eq!(
                state(&p)["note"]["sections"][0]["markdown"],
                "Salmon ordered."
            );
            if answered {
                let ops = json!([{"op":"set_tldr","markdown":"40 trays. The van comes at noon."}]);
                last.answer("final", &update(json!({"note_ops":ops})), 100)
                    .await;
            } else {
                // One full limit on a new thread is enough.
                last.outlast("final", 100, 91).await;
            }
            hand_over(&mut last).await;
        });
        spin(&f);
        f.rt.block_on(agent.replace_on_reconnect(recovery));
        f.rt.block_on(agent.replace_on_reconnect(fallback));
        for count in 1..=3 {
            act(&f, cx, |v, _, cx| reveal(v, count, cx));
            update_now(&f, cx);
            f.until(cx, idle);
        }
        assert_eq!(agent.automatic_update(), (false, true));
        act(&f, cx, |v, w, cx| v.automate(Duration::ZERO, w, cx));
        f.until(cx, idle);
        assert!(agent.exhausted(), "{failure}");
        assert_eq!(agent.automatic_update(), (true, false));
        let streaks = streaks(&agent);
        assert_eq!(streaks[..3], [0, 1, 2]);
        assert_eq!(streaks.contains(&3), failure == "timeout", "{failure}");
        assert_eq!(saved_thread(&dir).as_deref(), Some("b"));
        act(&f, cx, |v, w, cx| {
            assert!(v.session.retry_analysis_at.is_none());
            assert!(v.hint_status(cx).starts_with("Live updates paused"));
            // New speech doesn't restart the attempts either.
            say(v, LATER, 60_000, cx);
            for _ in 0..4 {
                v.automate(Duration::ZERO, w, cx);
                assert!(v.streams.is_empty());
            }
            // A correction invalidates the draft, but not the accepted note.
            let mut rows = (*v.turns).clone();
            let words = "We ordered 40 trays of salmon";
            rows[0] = TranscriptTurn::new(1, words);
            let text = v.transcript.replace("salmn", "salmon");
            store::recover_transcript(&dir, &text).unwrap();
            store::save_turns(&dir, &rows).unwrap();
            v.update_captions(text, rows, cx);
        });
        stop(&f, cx);
        f.rt.block_on(script).unwrap();
        assert_eq!(f.rt.block_on(agent.reconnections()), 2);
        assert_eq!(saved_thread(&dir).as_deref(), Some("c"));

        let summary = store::document(&dir).unwrap().summary;
        let (overview, details) = store::note_parts(&summary);
        let (tldr, note) = store::note_layers(overview);
        assert!(tldr.starts_with("## TL;DR\n\n40 trays."), "{summary}");
        assert!(note.starts_with("### Order") && note.contains("Salmon ordered."));
        assert!(details.contains("00:01 · Ada confirmed the quantity."));
        assert!(!summary.contains("Too late") && !summary.contains("Astra Live"));
        if answered {
            assert!(tldr.contains("The van comes at noon."));
            assert!(!summary.contains("interrupted"), "{summary}");
            continue;
        }
        assert!(tldr.contains("Astra Agent interrupted."), "{summary}");
        let (_, rest) = details.split_once("### Remaining transcript").unwrap();
        for line in [
            "Who brings the rice?",
            "Ben brings the rice on Friday",
            "The van arrives at noon",
        ] {
            assert!(rest.contains(line), "{line}: {summary}");
        }
        // The note already covers this caption.
        assert!(!summary.contains("We ordered 40 trays"), "{summary}");
    }
}

#[gpui_kit::test]
fn explicit_resume_starts_over_on_another_thread(cx: &mut gpui_kit::TestAppContext) {
    for action in ["refresh", "hint", "option"] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Single);
        capture(&dir);
        let mut old = attach(&f, &agent, context.path());
        let ((recovery, mut next), (resumed, mut last)) = (spare(), spare());
        (next.thread, last.thread) = ("b", "c");
        let script = f.rt.spawn(async move {
            old.persist().await;
            old.speech("stall1", &[1]).await;
            old.miss_deadline("stall1", 100).await;
            old.speech("stall2", &[2]).await;
            old.miss_deadline("stall2", 200).await;
            assert!(old.receive().await.is_none());
            next.persist().await;
            next.speech("recovery", &[1, 2]).await;
            next.miss_deadline("recovery", 100).await;
            assert!(next.receive().await.is_none());
            last.persist().await;
            let p = last.speech("again", &[1, 2]).await;
            assert!(message(&p).contains("Who brings the rice?"));
            last.miss_deadline("again", 100).await;
            last.speech("new", &[3]).await;
            last.answer("new", &update(json!({"note_ops":complete_note()})), 200)
                .await;
            assert!(last.receive().await.is_none());
        });
        spin(&f);
        f.rt.block_on(agent.replace_on_reconnect(recovery));
        f.rt.block_on(agent.replace_on_reconnect(resumed));
        for count in 1..=2 {
            act(&f, cx, |v, _, cx| reveal(v, count, cx));
            update_now(&f, cx);
            f.until(cx, idle);
        }
        act(&f, cx, |v, w, cx| v.automate(Duration::ZERO, w, cx));
        f.until(cx, idle);
        assert!(agent.exhausted());
        act(&f, cx, |v, w, cx| {
            v.automate(Duration::ZERO, w, cx);
            assert!(v.streams.is_empty(), "{action}");
            match action {
                "refresh" => v.click(A::Summary, w, cx),
                "hint" => v.click(A::Hint, w, cx),
                _ => v.click(A::AgentSearch("live".into()), w, cx),
            }
        });
        f.until(cx, idle);
        if action == "option" {
            act(&f, cx, |v, w, cx| {
                v.automate(Duration::ZERO, w, cx);
                assert!(v.streams.contains_key("memory"));
            });
            f.until(cx, idle);
        }
        // This attempt failed as well, but counts as the first of a new run.
        assert!(!agent.exhausted() && !agent.delayed(), "{action}");
        assert_eq!(streaks(&agent), [1, 2, 3, 1], "{action}");
        assert_eq!(saved_thread(&dir).as_deref(), Some("c"));
        act(&f, cx, |v, _, cx| {
            v.session.hint_requested = false;
            v.session.retry_analysis_at = None;
            reveal(v, 3, cx);
        });
        update_now(&f, cx);
        f.until(cx, idle);
        assert_eq!(agent.listened(), [1, 2, 3].into(), "{action}");
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn failed_stop_keeps_the_note_of_an_earlier_recording(cx: &mut gpui_kit::TestAppContext) {
    // Older meetings don't say how far their note goes.
    for through in [Some(3), None, Some(2)] {
        let (Recording { f, dir, context }, first) = record(cx, AgentAudio::Off);
        let saved = crate::notes::interrupted(
            &format!(
                "## TL;DR\n\n40 trays.\n\n{}\n\n### Order\n\nSalmon ordered.\n\n{}\n\n### Evidence\n\n00:01 · Ada confirmed the quantity.",
                store::NOTE_MARKER,
                store::DETAIL_MARKER
            ),
            "",
            "Astra Agent",
            "Codex timed out.",
            "[00:05] Ben · Who brings the rice?",
        );
        std::fs::write(dir.join("summary.md"), &saved).unwrap();
        let mut meeting = store::read(&dir).unwrap();
        meeting.note_through = through;
        store::save(&dir, &meeting).unwrap();
        drop(first);
        let mut agent = None;
        act(&f, cx, |v, w, cx| {
            v.begin_session();
            v.start_agent(w, cx);
            agent = v.agent().cloned();
        });
        let agent = agent.unwrap();
        let mut old = attach(&f, &agent, context.path());
        let (client, mut next) = spare();
        next.thread = "b";
        let script = f.rt.spawn(async move {
            old.persist().await;
            old.begin("live").await;
            old.answer("live", &update(json!({})), 100).await;
            old.begin("slow").await;
            old.outlast("slow", 200, 91).await;
            assert!(old.receive().await.is_none());
            next.persist().await;
            next.begin("final").await;
            next.outlast("final", 100, 91).await;
            hand_over(&mut next).await;
        });
        spin(&f);
        f.rt.block_on(agent.replace_on_reconnect(client));
        act(&f, cx, |v, _, cx| {
            v.last_analysis.clear();
            say(v, LATER, 60_000, cx);
        });
        update_now(&f, cx);
        f.until(cx, idle);
        assert!(agent.covered().contains(&4));
        stop(&f, cx);
        f.rt.block_on(script).unwrap();
        let summary = store::document(&dir).unwrap().summary;
        let (overview, details) = store::note_parts(&summary);
        let (tldr, note) = store::note_layers(overview);
        assert!(tldr.starts_with("## TL;DR\n\n40 trays."), "{summary}");
        assert_eq!(tldr.matches("Astra Agent interrupted.").count(), 1);
        assert_eq!(note, "### Order\n\nSalmon ordered.");
        assert!(details.contains("00:01 · Ada confirmed the quantity."));
        let (before, rest) = details.rsplit_once("### Remaining transcript").unwrap();
        // The first note had already listed this caption as missing.
        assert!(before.contains("Who brings the rice?"));
        assert!(rest.contains("The van arrives at noon") && !rest.contains("salmn"));
        assert_eq!(
            rest.contains("Ben brings the rice on Friday"),
            through == Some(2)
        );
        assert_eq!(store::read(&dir).unwrap().note_through, Some(4));
    }
}

#[gpui_kit::test]
fn saved_thread_renews_before_long_context_pricing(cx: &mut gpui_kit::TestAppContext) {
    // A compaction reports the size of the thread without any billed tokens.
    for (audio, compacted) in [
        (AgentAudio::Off, false),
        (AgentAudio::Off, true),
        (AgentAudio::Single, false),
        (AgentAudio::Single, true),
    ] {
        let (Recording { f, dir, context }, agent) = record(cx, audio);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let clip = move |id: u64| {
            if audio == AgentAudio::Single {
                vec![id]
            } else {
                vec![]
            }
        };
        let script = f.rt.spawn(async move {
            server.persist().await;
            server.speech("first", &clip(1)).await;
            server
                .answer("first", &update(json!({"note_ops":complete_note()})), 100)
                .await;
            server.speech("second", &clip(2)).await;
            grow(&mut server, "second", &update(json!({})), compacted).await;
            server.respond("thread/unsubscribe", json!({})).await;
            server.thread = "b";
            server.persist().await;
            let p = server.speech("third", &clip(3)).await;
            assert!(message(&p).contains("Meeting background"));
            assert!(message(&p).contains("40 trays of salmn"));
            assert!(message(&p).contains("Ben brings the rice on Friday"));
            assert_eq!(state(&p)["note"]["tldr"], "40 trays.");
            assert_eq!(state(&p)["captions"], json!([[3, "00:09"]]));
            server.answer("third", &update(json!({})), 30_000).await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        for count in 1..=3 {
            act(&f, cx, |v, _, cx| reveal(v, count, cx));
            update_now(&f, cx);
            f.until(cx, idle);
        }
        assert_eq!(agent.covered(), [1, 2, 3].into());
        assert_eq!(saved_thread(&dir).as_deref(), Some("b"));
        assert_eq!(agent.thread().unwrap().0.id, "b");
        let events = agent.replay_events();
        let rotated = events
            .iter()
            .filter(|(_, e)| e["event"] == "rotated")
            .map(|(_, e)| &e["reason"])
            .collect::<Vec<_>>();
        assert_eq!(rotated, ["context_budget"]);
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn resumed_thread_keeps_its_audio_count(cx: &mut gpui_kit::TestAppContext) {
    const CLIP: usize = 96_044;
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Single);
    capture(&dir);
    agent.set_audio_budget(CLIP);
    let mut old = attach(&f, &agent, context.path());
    let (client, mut next) = spare();
    let script = f.rt.spawn(async move {
        old.persist().await;
        old.speech("first", &[1]).await;
        old.answer("first", &update(json!({"note_ops":complete_note()})), 100)
            .await;
        assert!(old.receive().await.is_none());
        next.temporary_or_resume(true).await;
        // The transport is new, but the thread still holds the first clip.
        next.respond("thread/unsubscribe", json!({})).await;
        next.thread = "b";
        next.persist().await;
        next.speech("second", &[2]).await;
        next.answer("second", &update(json!({})), 100).await;
        assert!(next.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, _, cx| reveal(v, 1, cx));
    update_now(&f, cx);
    f.until(cx, idle);
    f.rt.block_on(agent.replace_on_reconnect(client));
    act(&f, cx, |v, w, cx| {
        v.click(A::AgentSearch("live".into()), w, cx)
    });
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| reveal(v, 2, cx));
    update_now(&f, cx);
    f.until(cx, idle);
    assert_eq!(agent.listened(), [1, 2].into());
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn stop_leaves_an_oversized_or_silent_thread(cx: &mut gpui_kit::TestAppContext) {
    for oversized in [true, false] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
        let mut old = attach(&f, &agent, context.path());
        let (client, mut next) = spare();
        next.thread = "b";
        let script = f.rt.spawn(async move {
            old.persist().await;
            old.begin("first").await;
            old.answer("first", &update(json!({})), 100).await;
            old.begin("live").await;
            // The details are still missing, so Stop needs a final update.
            let ops = update(json!({"note_ops":note("40 trays.")}));
            if oversized {
                grow(&mut old, "live", &ops, true).await;
            } else {
                old.answer("live", &ops, 200).await;
            }
            if !oversized {
                let p = old.begin("slow").await;
                assert!(!message(&p).contains("Meeting background"));
                old.outlast("slow", 300, 91).await;
            }
            assert!(old.receive().await.is_none());
            next.persist().await;
            let p = next.begin("final").await;
            assert!(message(&p).starts_with("### Recording stopped"));
            assert!(message(&p).contains("40 trays of salmn"));
            assert!(message(&p).contains("Ben brings the rice on Friday"));
            assert_eq!(state(&p)["note"]["tldr"], "40 trays.");
            next.answer("final", &update(json!({"note_ops":complete_note()})), 100)
                .await;
            hand_over(&mut next).await;
        });
        spin(&f);
        f.rt.block_on(agent.replace_on_reconnect(client));
        for count in if oversized { [1, 2] } else { [2, 3] } {
            act(&f, cx, |v, _, cx| reveal(v, count, cx));
            update_now(&f, cx);
            f.until(cx, idle);
        }
        // A caption that is still waiting doesn't bring Stop back to a thread
        // that is too long.
        act(&f, cx, |v, _, cx| reveal(v, 3, cx));
        stop(&f, cx);
        f.rt.block_on(script).unwrap();
        assert_eq!(saved_thread(&dir).as_deref(), Some("b"));
        let summary = store::document(&dir).unwrap().summary;
        let (overview, details) = store::note_parts(&summary);
        let (tldr, note) = store::note_layers(overview);
        assert!(tldr.contains("40 trays.") && note.contains("Salmon ordered."));
        assert!(details.contains("00:01 · Ada") && !summary.contains("interrupted"));
    }
}
