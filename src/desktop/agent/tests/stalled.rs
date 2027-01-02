use super::*;

/// Accept the title, the closing message and the settings of a saved thread.
async fn hand_over(server: &mut Peer) {
    server.respond("thread/name/set", json!({})).await;
    server.handover().await;
    server.respond("thread/settings/update", json!({})).await;
    assert!(server.receive().await.is_none());
}

fn saved_thread(dir: &Path) -> Option<String> {
    store::read(dir).unwrap().codex_thread_id
}

fn spare() -> (tokio::io::DuplexStream, Peer) {
    let (client, stream) = duplex(1 << 20);
    (client, peer(stream))
}

#[gpui_kit::test]
fn failed_recovery_pauses_updates_and_stop_finishes_from_text(cx: &mut gpui_kit::TestAppContext) {
    for answered in [true, false] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Single);
        capture(&dir);
        let mut old = attach(&f, &agent, context.path());
        let ((recovery, mut next), (fallback, mut last)) = (spare(), spare());
        (next.thread, last.thread) = ("b", "c");
        let script = f.rt.spawn(async move {
            old.persist().await;
            old.speech("first", &[1]).await;
            old.answer("first", &update(json!({"note_ops":complete_note()})), 100)
                .await;
            for (i, (turn, clip)) in [("stall1", 2), ("stall2", 3)].into_iter().enumerate() {
                let p = old.respond("turn/start", json!({"turn":{"id":turn}})).await;
                assert!(clips(&p).contains(&clip), "{turn}");
                let item = json!({"type":"contextCompaction","id":turn});
                old.item("completed", turn, item).await;
                old.miss_deadline(turn, 200 + 100 * i as u64).await;
            }
            assert!(old.receive().await.is_none());

            next.persist().await;
            let p = next.speech("recovery", &[2, 3]).await;
            assert!(message(&p).contains("Meeting background"));
            assert!(message(&p).contains("40 trays of salmn"));
            assert!(message(&p).contains("Who brings the rice?"));
            assert_eq!(state(&p)["note"]["tldr"], "40 trays.");
            next.miss_deadline("recovery", 100).await;
            // No later probe reaches this thread, and neither does Stop.
            assert!(next.receive().await.is_none());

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
        assert!(agent.exhausted());
        assert_eq!(agent.automatic_update(), (true, false));
        assert_eq!(saved_thread(&dir).as_deref(), Some("b"));
        act(&f, cx, |v, w, cx| {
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
fn refresh_resumes_paused_updates(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) =
        record_with_persistence(cx, AgentAudio::Single, false);
    capture(&dir);
    let mut old = attach(&f, &agent, context.path());
    let (client, mut next) = spare();
    let script = f.rt.spawn(async move {
        old.temporary_or_resume(false).await;
        old.speech("stall1", &[1]).await;
        old.miss_deadline("stall1", 100).await;
        old.speech("stall2", &[2]).await;
        old.miss_deadline("stall2", 200).await;
        assert!(old.receive().await.is_none());
        next.temporary_or_resume(false).await;
        next.speech("recovery", &[1, 2]).await;
        next.miss_deadline("recovery", 100).await;
        let p = next.speech("refresh", &[3]).await;
        assert_eq!(state(&p)["review_clips"], json!([1, 2]));
        next.answer("refresh", &update(json!({"note_ops":complete_note()})), 200)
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
    act(&f, cx, |v, w, cx| v.automate(Duration::ZERO, w, cx));
    f.until(cx, idle);
    assert!(agent.exhausted());
    act(&f, cx, |v, w, cx| {
        reveal(v, 3, cx);
        v.automate(Duration::ZERO, w, cx);
        assert!(v.streams.is_empty());
        v.click(A::Summary, w, cx);
    });
    f.until(cx, idle);
    assert!(!agent.exhausted() && !agent.delayed());
    assert_eq!(agent.automatic_update(), (false, false));
    assert_eq!(agent.listened(), [1, 2, 3].into());
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn saved_thread_renews_before_long_context_pricing(cx: &mut gpui_kit::TestAppContext) {
    for audio in [AgentAudio::Off, AgentAudio::Single] {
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
            // The thread grew by more than the budget, for example by files.
            server.answer("second", &update(json!({})), 210_000).await;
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
            old.answer("live", &ops, if oversized { 210_000 } else { 200 })
                .await;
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
            assert_eq!(state(&p)["note"]["tldr"], "40 trays.");
            next.answer("final", &update(json!({"note_ops":complete_note()})), 100)
                .await;
            hand_over(&mut next).await;
        });
        spin(&f);
        f.rt.block_on(agent.replace_on_reconnect(client));
        for count in [2, 3] {
            act(&f, cx, |v, _, cx| reveal(v, count, cx));
            update_now(&f, cx);
            f.until(cx, idle);
        }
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
