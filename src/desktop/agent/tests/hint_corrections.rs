use super::*;

fn no_repeat(f: &Fixture, cx: &mut gpui_kit::TestAppContext) {
    act(f, cx, |v, w, cx| {
        assert!(!v.session.hint_requested);
        assert!(v.session.hint_due.is_none());
        v.automate(Duration::ZERO, w, cx);
        assert!(!v.streams.contains_key("memory"));
    });
}

#[gpui_kit::test]
fn joined_hint_source_retries_once_only_if_previously_sent(cx: &mut gpui_kit::TestAppContext) {
    for case in ["final", "preview", "repeat", "private", "unknown", "unsent"] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
        let mut server = attach(&f, &agent, context.path());
        let (release, wait) = tokio::sync::oneshot::channel();
        let retry = matches!(case, "final" | "preview" | "repeat");
        let script = f.rt.spawn(async move {
            server.persist().await;
            let turn = server.begin("date").await;
            assert!(message(&turn).contains("on 20 March"));
            let sources = match case {
                "private" => json!([4, 6]),
                "unknown" => json!([4, 99]),
                "unsent" => json!([6]),
                _ => json!([5]),
            };
            let first = card("Can they deliver by 20 March?", sources);
            if case == "preview" {
                server.stream_cards("date", &first).await;
            }
            wait.await.unwrap();
            server.answer("date", &update(first), 100).await;
            if retry {
                let next = server.begin("repair").await;
                assert!(message(&next).contains("Delivery is due on 20 March"));
                assert_eq!(
                    state(&next)["last_results"]["hint_ops"][0]["code"],
                    "source_changed"
                );
                assert_eq!(state(&next)["guidance"]["requested"], true);
                let id = if case == "repeat" { 5 } else { 4 };
                server
                    .answer(
                        "repair",
                        &update(card("Confirm the delivery date", json!([id]))),
                        200,
                    )
                    .await;
            }
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        act(&f, cx, |v, _, cx| {
            v.prefs.automatic = true;
            say(v, "[00:14] Ada · Delivery is due", 40_000, cx);
            say(v, "[00:16] Ada · on 20 March", 40_000, cx);
            if case == "private" {
                say(v, "[00:18] Ada · A private aside", 40_000, cx);
            }
            let mut rows = (*v.turns).clone();
            for (i, row) in rows.iter_mut().enumerate() {
                let start = i as u64 * 2000;
                row.audio_file = "audio.flac".into();
                row.span = Some(store::TurnSpan {
                    start,
                    end: start + 1500,
                    source: 1,
                });
                row.private_audio = row.turn_id == 6;
            }
            store::save_turns(&dir, &rows).unwrap();
            v.update_captions(v.transcript.clone(), rows, cx);
        });
        update_hint(&f, cx);
        f.until(cx, |v| {
            agent.running() && (case != "preview" || !visible(v).is_empty())
        });
        act(&f, cx, |v, _, cx| {
            if case == "unsent" {
                say(v, "[00:18] Ada · A later remark", 40_000, cx);
                v.session.hint_due = None;
            }
            let rev = v.transcript_revision().unwrap();
            let reply = v.editor_call(&crate::quality::ToolCall {
                thread_id: "lane".into(), turn_id: "join".into(), call_id: "join".into(), namespace: None,
                tool: "transcript_patch".into(),
                arguments: json!({"base_rev":rev,"ops":[{"op":"resegment","turn_ids":[4,5],"rows":[{"turn_id":4,"text":"Delivery is due on 20 March"}]}]}),
                supported_result_format: None,
            }, cx);
            assert_eq!(reply["status"], "ok", "{reply}");
            assert!(v.turns[4].hidden() && visible(v).is_empty());
        });
        release.send(()).unwrap();
        f.until(cx, idle);
        act(&f, cx, |v, w, cx| {
            assert!(visible(v).is_empty());
            assert_eq!(v.session.hint_requested, retry, "{case}");
            if retry {
                v.automate(Duration::ZERO, w, cx);
                assert!(v.streams.contains_key("memory"));
            } else {
                assert!(v.session.hint_due.is_none(), "{case}");
                assert_eq!(
                    v.session
                        .drafts
                        .delta
                        .as_ref()
                        .unwrap()
                        .engine
                        .rejected
                        .get("source_unavailable"),
                    Some(&1)
                );
            }
        });
        if retry {
            f.until(cx, idle);
            act(&f, cx, |v, _, _| {
                assert_eq!(visible(v).len(), usize::from(case != "repeat"))
            });
            no_repeat(&f, cx);
        }
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}
