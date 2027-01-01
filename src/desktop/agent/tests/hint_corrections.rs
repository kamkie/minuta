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

#[gpui_kit::test]
fn requested_hint_replaced_once_with_automatic_hints_off(cx: &mut gpui_kit::TestAppContext) {
    for case in [
        "plain",
        "hover",
        "queued",
        "new_request",
        "silent",
        "automatic",
    ] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
        let mut server = attach(&f, &agent, context.path());
        let script = f.rt.spawn(async move {
            server.persist().await;
            let turn = server.begin("count").await;
            assert_eq!(
                state(&turn)["guidance"]["requested"] == true,
                case != "automatic"
            );
            let mut first = card("Can they deliver 40 trays?", json!([1]));
            // The request comes from the UI, regardless of the model's flag.
            first["hint_ops"][0]["requested"] = json!(case == "automatic");
            server.answer("count", &update(first), 100).await;
            if case != "automatic" {
                let next = server.begin("repair").await;
                assert_eq!(state(&next)["guidance"]["requested"], true);
                assert!(message(&next).contains("14 trays"));
                let mut answer = card("Can they deliver 14 trays?", json!([1]));
                answer["board_ops"] = json!([]);
                if case == "silent" {
                    answer["hint_ops"] = json!([]);
                }
                server.answer("repair", &update(answer), 200).await;
            }
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        act(&f, cx, |v, w, cx| {
            v.prefs.automatic = case == "automatic";
            if case == "queued" {
                let mut reading = crate::desktop::assistant::hint_from(
                    &json!({"kind":"ask","text":"Who brings the rice?"}),
                )
                .unwrap();
                crate::desktop::hints::remember(&mut v.topics, &mut reading, 1);
                v.hints.push(reading);
                v.hover = true;
            }
            v.session.hint_requested = case != "automatic";
            v.request_with("memory", None, true, w, cx).unwrap();
        });
        f.until(cx, idle);
        act(&f, cx, |v, w, cx| {
            v.prefs.automatic = false;
            let old = v.hints.len() - 1;
            assert!(v.hints[old].record.is_some());
            assert_eq!(v.hints[old].hidden, case == "queued");
            if case == "hover" {
                v.hover = true;
            }
            correct_caption(v, cx, 1, "40", "14", false);
            if case == "hover" {
                assert!(!v.hints[old].hidden);
                v.automate(Duration::ZERO, w, cx);
                assert!(!v.streams.contains_key("memory"));
            }
            v.hover = false;
            v.reveal_queued_hints(cx);
            assert!(v.hints[old].hidden);
            if case == "new_request" {
                v.click(A::Hint, w, cx);
            }
            v.automate(Duration::ZERO, w, cx);
            assert_eq!(
                v.streams.contains_key("memory"),
                case != "automatic",
                "{case}"
            );
        });
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert_eq!(
                visible(v).contains(&"Can they deliver 14 trays?"),
                !matches!(case, "automatic" | "silent"),
                "{case}"
            );
            assert_eq!(
                visible(v).contains(&"Who brings the rice?"),
                case == "queued"
            );
        });
        no_repeat(&f, cx);
        assert_eq!(
            task(&dir, "memory")["calls"],
            if case == "automatic" { 1 } else { 2 }
        );
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn successive_spelling_changes_keep_a_hint_until_a_figure_changes(
    cx: &mut gpui_kit::TestAppContext,
) {
    for case in ["spelling", "figure", "figure_then_spelling"] {
        let (Recording { f, context, .. }, agent) = record(cx, AgentAudio::Ephemeral);
        let mut server = attach(&f, &agent, context.path());
        let (release, wait) = tokio::sync::oneshot::channel();
        let script = f.rt.spawn(async move {
            server.persist().await;
            server.begin("count").await;
            let fields = card("Can they deliver 40 trays?", json!([1]));
            server.stream_cards("count", &fields).await;
            wait.await.unwrap();
            server.answer("count", &update(fields), 100).await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        update_hint(&f, cx);
        f.until(cx, |v| !visible(v).is_empty());
        act(&f, cx, |v, _, cx| {
            hear_salmon(v, cx);
            if case == "figure_then_spelling" {
                correct_caption(v, cx, 1, "40", "14", false);
            }
            correct_caption(v, cx, 1, "trays", "Trays", true);
            assert!(v.transcript.contains("Trays of salmon"));
            if case == "figure" {
                correct_caption(v, cx, 1, "40", "14", false);
            }
            assert_eq!(v.transcript.contains("14 Trays"), case != "spelling");
            assert_eq!(visible(v).len(), usize::from(case == "spelling"));
        });
        release.send(()).unwrap();
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            assert_eq!(visible(v).len(), usize::from(case == "spelling"), "{case}");
            assert_eq!(v.session.hint_requested, case != "spelling");
        });
        if case == "spelling" {
            no_repeat(&f, cx);
        }
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn unpin_retires_a_corrected_hint_after_reading(cx: &mut gpui_kit::TestAppContext) {
    for case in ["unpin", "reopen_pin"] {
        check_restored_hint(cx, case);
    }
}

#[gpui_kit::test]
fn restored_hints_keep_caption_sources_and_accept_legacy_rows(cx: &mut gpui_kit::TestAppContext) {
    for case in ["legacy", "restore"] {
        check_restored_hint(cx, case);
    }
}

fn check_restored_hint(cx: &mut gpui_kit::TestAppContext, case: &str) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("count").await;
        server
            .answer(
                "count",
                &update(card("Can they deliver 40 trays?", json!([1]))),
                100,
            )
            .await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    update_hint(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| {
        v.prefs.automatic = false;
        let pin = matches!(case, "unpin" | "reopen_pin");
        if pin {
            v.change_hint(0, true, cx).unwrap();
        } else {
            v.topics = store::topics(&dir).unwrap();
            if case == "legacy" {
                v.topics.memory["history"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("source_turn_ids");
            }
            v.restore_hints();
            v.promote(0, cx).unwrap();
            assert!(!v.hints[0].hidden);
        }
        correct_caption(v, cx, 1, "40", "14", false);
        if pin {
            v.reveal_queued_hints(cx);
            assert!(v.hints[0].pinned && !v.hints[0].hidden);
            if case == "reopen_pin" {
                v.topics = store::topics(&dir).unwrap();
                v.restore_hints();
                assert!(v.hints[0].pinned && !v.hints[0].hidden);
            }
            v.hover = true;
            v.change_hint(0, true, cx).unwrap();
            v.reveal_queued_hints(cx);
            assert!(!v.hints[0].hidden);
            v.hover = false;
            v.reveal_queued_hints(cx);
        }
        assert_eq!(v.hints[0].hidden, case != "legacy", "{case}");
        assert_eq!(
            v.topics.memory["history"][0]["state"] == "source_changed",
            case != "legacy"
        );
    });
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn steering_an_automatic_preview_retries_the_new_voice_request(cx: &mut gpui_kit::TestAppContext) {
    steered_retry(cx, false, false);
}

#[gpui_kit::test]
fn steering_a_voice_preview_replaces_the_original_request(cx: &mut gpui_kit::TestAppContext) {
    steered_retry(cx, true, false);
}

#[gpui_kit::test]
fn editing_a_held_preview_again_keeps_the_steered_priority(cx: &mut gpui_kit::TestAppContext) {
    steered_retry(cx, true, true);
}

fn steered_retry(cx: &mut gpui_kit::TestAppContext, voice: bool, held: bool) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
    let mut server = attach(&f, &agent, context.path());
    let (finish, wait) = tokio::sync::oneshot::channel();
    let script = f.rt.spawn(async move {
        server.persist().await;
        let p = server.begin("old").await;
        let guidance = &state(&p)["guidance"];
        assert_eq!(guidance["requested"] == true, voice);
        if voice {
            assert_eq!(guidance["voice_request"], "Check delivery");
        }
        let mut fields = card("Can they deliver 40 trays?", json!([1]));
        fields["board_ops"] = json!([]);
        server.stream_cards("old", &fields).await;
        let req = server.receive().await.unwrap();
        assert_eq!(req["method"], "turn/steer");
        server
            .send(json!({"id":req["id"],"result":{"turnId":"old"}}))
            .await;
        wait.await.unwrap();
        fields["hint_ops"][0]["text"] = json!("What do 40 trays cost?");
        server.answer("old", &update(fields), 100).await;
        let p = server.begin("repair").await;
        let guidance = &state(&p)["guidance"];
        assert_eq!(guidance["requested"], true);
        let mut answer = card("Confirm the price per tray", json!([1]));
        if held {
            assert_eq!(guidance["priority_topic_id"], "pricing");
            assert!(guidance["voice_request"].is_null());
            answer["hint_ops"][0]["topic_id"] = json!("pricing");
        } else {
            assert_eq!(guidance["voice_request"], "a hint about pricing");
        }
        server.answer("repair", &update(answer), 200).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, w, cx| {
        v.prefs.automatic = !voice;
        if held {
            v.topics = serde_json::from_value(json!({"topics":[
                {"id":"pricing","title":"Pricing","status":"open"}
            ]}))
            .unwrap();
        }
        v.session.hint_requested = voice;
        v.session.voice_hint = voice.then(|| "Check delivery".into());
        v.request_with("memory", None, true, w, cx).unwrap();
    });
    f.until(cx, |v| !visible(v).is_empty());
    act(&f, cx, |v, w, cx| {
        v.hover = held;
        correct_caption(v, cx, 1, "40", "14", false);
        v.session.hint_requested = true;
        if held {
            v.session.priority = "pricing".into();
        } else {
            v.session.voice_hint = Some("a hint about pricing".into());
        }
        v.preempt_agent(w, cx);
    });
    f.until(cx, |v| {
        v.session.drafts.agent.as_ref().unwrap().steering.is_none()
    });
    if held {
        act(&f, cx, |v, _, cx| {
            correct_caption(v, cx, 1, "14", "16", false)
        });
    }
    finish.send(()).unwrap();
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        assert_stale(v);
        if held {
            assert!(!v.session.hint_requested);
            v.hover = false;
            v.reveal_queued_hints(cx);
            v.retry_released_hints();
            assert_eq!(v.session.priority, "pricing");
        }
        assert!(v.session.hint_requested);
        if !held {
            assert_eq!(
                v.session.voice_hint.as_deref(),
                Some("a hint about pricing")
            );
        }
        v.automate(Duration::ZERO, w, cx);
    });
    f.until(cx, idle);
    no_repeat(&f, cx);
    assert_eq!(task(&dir, "memory")["calls"], 2);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

fn assert_stale(v: &Desktop) {
    let rejected = &v.session.drafts.delta.as_ref().unwrap().engine.rejected;
    assert_eq!(rejected.get("source_changed"), Some(&1), "{rejected:?}");
}

#[gpui_kit::test]
fn dismissing_a_corrected_preview_retries_a_stale_sibling(cx: &mut gpui_kit::TestAppContext) {
    stale_sibling(cx, false);
}

#[gpui_kit::test]
fn pinning_a_corrected_preview_retries_a_stale_sibling(cx: &mut gpui_kit::TestAppContext) {
    stale_sibling(cx, true);
}

fn stale_sibling(cx: &mut gpui_kit::TestAppContext, pin: bool) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
    let mut server = attach(&f, &agent, context.path());
    let (finish, wait) = tokio::sync::oneshot::channel();
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("original").await;
        let mut fields = card("Confirm space for 40 trays", json!([1]));
        fields["hint_ops"][0]["requested"] = json!(false);
        fields["hint_ops"][0]["intent"] = json!("capacity");
        server.stream_cards("original", &fields).await;
        wait.await.unwrap();
        let answer = card("Can they deliver 40 trays?", json!([1]));
        server.answer("original", &update(answer), 100).await;
        let p = server.begin("repair").await;
        let guidance = &state(&p)["guidance"];
        assert_eq!(guidance["requested"], true);
        assert_eq!(guidance["voice_request"], "Check delivery");
        let mut answer = card("Can they deliver 14 trays?", json!([1]));
        answer["board_ops"] = json!([]);
        server.answer("repair", &update(answer), 200).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, w, cx| {
        v.prefs.automatic = false;
        v.session.voice_hint = Some("Check delivery".into());
        v.command(A::Hint, w, cx).unwrap();
    });
    f.until(cx, |v| !visible(v).is_empty());
    act(&f, cx, |v, _, cx| {
        v.hover = true;
        correct_caption(v, cx, 1, "40", "14", false);
        assert!(v.hints[0].retiring);
        v.change_hint(0, pin, cx).unwrap();
        assert!(!v.session.hint_run.as_ref().unwrap().voice_handled);
    });
    finish.send(()).unwrap();
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        assert_stale(v);
        assert!(v.session.hint_requested);
        assert_eq!(v.session.voice_hint.as_deref(), Some("Check delivery"));
        v.hover = false;
        v.automate(Duration::ZERO, w, cx);
    });
    f.until(cx, idle);
    no_repeat(&f, cx);
    assert_eq!(task(&dir, "memory")["calls"], 2);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn pinning_the_requested_preview_cancels_the_passive_voice_retry(
    cx: &mut gpui_kit::TestAppContext,
) {
    accepted_voice(cx, true, false);
}

#[gpui_kit::test]
fn pinning_the_requested_preview_leaves_only_an_automatic_retry(cx: &mut gpui_kit::TestAppContext) {
    accepted_voice(cx, true, true);
}

#[gpui_kit::test]
fn saving_the_requested_card_cancels_the_passive_voice_retry(cx: &mut gpui_kit::TestAppContext) {
    accepted_voice(cx, false, false);
}

fn accepted_voice(cx: &mut gpui_kit::TestAppContext, pin: bool, automatic: bool) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
    let mut server = attach(&f, &agent, context.path());
    let (finish, wait) = tokio::sync::oneshot::channel();
    let script = f.rt.spawn(async move {
        server.persist().await;
        let p = server.begin("original").await;
        assert_eq!(
            state(&p)["guidance"]["voice_request"],
            "Check the rice supplier"
        );
        let mut fields = rice_card("Confirm the rice supplier");
        let mut delivery = card("Can they deliver 40 trays?", json!([1]));
        delivery["hint_ops"][0]["requested"] = json!(false);
        fields["hint_ops"]
            .as_array_mut()
            .unwrap()
            .push(delivery["hint_ops"][0].take());
        server.stream_cards("original", &fields).await;
        wait.await.unwrap();
        if pin {
            fields["hint_ops"].as_array_mut().unwrap().remove(0);
        }
        server.answer("original", &update(fields), 100).await;
        if automatic {
            let p = server.begin("repair").await;
            let guidance = &state(&p)["guidance"];
            assert_ne!(guidance["requested"], true);
            assert!(guidance["voice_request"].is_null());
            let mut answer = card("Can they deliver 14 trays?", json!([1]));
            answer["hint_ops"][0]["requested"] = json!(false);
            server.answer("repair", &update(answer), 200).await;
        }
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, w, cx| {
        v.prefs.automatic = automatic;
        v.session.voice_hint = Some("Check the rice supplier".into());
        v.command(A::Hint, w, cx).unwrap();
    });
    f.until(cx, |v| visible(v).len() == 2);
    act(&f, cx, |v, _, cx| {
        correct_caption(v, cx, 1, "40", "14", false);
        assert_eq!(visible(v), ["Confirm the rice supplier"]);
        if pin {
            v.change_hint(0, true, cx).unwrap();
            assert!(v.session.hint_run.as_ref().unwrap().voice_handled);
        }
    });
    finish.send(()).unwrap();
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        assert_stale(v);
        assert_eq!(visible(v), ["Confirm the rice supplier"]);
        assert!(v.hints[0].record.is_some());
        assert!(!v.session.hint_requested);
        assert!(v.session.voice_hint.is_none());
        v.automate(Duration::ZERO, w, cx);
        assert_eq!(v.streams.contains_key("memory"), automatic);
    });
    f.until(cx, idle);
    no_repeat(&f, cx);
    assert_eq!(task(&dir, "memory")["calls"], if automatic { 2 } else { 1 });
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn corrected_preview_retries_once_after_release(cx: &mut gpui_kit::TestAppContext) {
    for case in [
        "manual",
        "auto",
        "voice",
        "priority",
        "same_priority",
        "new_priority",
        "closed_priority",
        "steer",
        "coalesce",
    ] {
        preview_action(cx, case);
    }
}

#[gpui_kit::test]
fn dismissing_a_preview_ends_its_request_even_after_a_correction(
    cx: &mut gpui_kit::TestAppContext,
) {
    for case in ["dismiss", "held_dismiss", "late_dismiss"] {
        preview_action(cx, case);
    }
}

#[gpui_kit::test]
fn pinning_a_preview_keeps_it_without_a_second_request(cx: &mut gpui_kit::TestAppContext) {
    for case in ["pin", "held_pin", "late_pin"] {
        preview_action(cx, case);
    }
}

fn preview_action(cx: &mut gpui_kit::TestAppContext, case: &'static str) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
    let mut server = attach(&f, &agent, context.path());
    let (release, wait) = tokio::sync::oneshot::channel();
    let priority = matches!(
        case,
        "priority" | "same_priority" | "new_priority" | "closed_priority"
    );
    let retry = (priority && case != "closed_priority")
        || matches!(case, "manual" | "voice" | "auto" | "steer" | "coalesce");
    let replacement = if case == "new_priority" {
        "Can the van carry 14 trays?"
    } else {
        "Can they deliver 14 trays?"
    };
    let script = f.rt.spawn(async move {
        server.persist().await;
        let initial = server.begin("count").await;
        let mut fields = card("Can they deliver 40 trays?", json!([1]));
        let guidance = &state(&initial)["guidance"];
        if case == "voice" {
            assert_eq!(guidance["voice_request"], "Check delivery");
        }
        if priority {
            assert_eq!(guidance["priority_topic_id"], "food", "initial request");
            assert!(guidance["voice_request"].is_null());
            fields["board_ops"] = json!([]);
            fields["hint_ops"][0]["topic_id"] = json!("food");
        }
        server.stream_cards("count", &fields).await;
        if case == "steer" {
            let req = server.receive().await.unwrap();
            assert_eq!(req["method"], "turn/steer");
            server
                .send(json!({"id":req["id"],"result":{"turnId":"count"}}))
                .await;
        }
        wait.await.unwrap();
        server.answer("count", &update(fields), 100).await;
        if retry {
            let p = server.begin("repair").await;
            assert!(message(&p).contains("14 trays"), "{}", message(&p));
            let guidance = &state(&p)["guidance"];
            assert_eq!(guidance["live_hints"], true);
            assert_eq!(guidance["requested"] == true, case != "auto");
            let mut answer = card(replacement, json!([1]));
            answer["board_ops"] = json!([]);
            if case == "voice" {
                assert_eq!(guidance["voice_request"], "Check delivery");
            }
            if priority {
                let expected = if case == "new_priority" {
                    "van"
                } else {
                    "food"
                };
                assert_eq!(guidance["priority_topic_id"], expected, "{case}");
                assert!(guidance["voice_request"].is_null());
                answer["hint_ops"][0]["topic_id"] = json!(expected);
            }
            server.answer("repair", &update(answer), 200).await;
        }
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, w, cx| {
        v.prefs.automatic = case == "auto";
        if priority {
            // Only existing open topics can be selected before the first turn.
            v.topics = serde_json::from_value(json!({"topics":[
                {"id":"food","title":"Food","status":"open"},
                {"id":"van","title":"Transport","status":"open"}
            ]}))
            .unwrap();
            v.click(A::Bring(0), w, cx);
        } else if case == "voice" {
            v.session.voice_hint = Some("Check delivery".into());
            v.command(A::Hint, w, cx).unwrap();
        } else {
            v.session.hint_requested = case != "auto";
            v.request_with("memory", None, true, w, cx).unwrap();
        }
    });
    f.until(cx, |v| !visible(v).is_empty());
    act(&f, cx, |v, w, cx| {
        v.hover = true;
        if matches!(case, "dismiss" | "pin") {
            v.change_hint(0, case == "pin", cx).unwrap();
        }
        correct_caption(v, cx, 1, "40", "14", false);
        if matches!(case, "held_dismiss" | "held_pin") {
            v.change_hint(0, case == "held_pin", cx).unwrap();
        }
        if case == "steer" {
            v.session.hint_requested = true;
            v.preempt_agent(w, cx);
        }
    });
    if case == "steer" {
        f.until(cx, |v| {
            v.session.drafts.agent.as_ref().unwrap().steering.is_none()
        });
    }
    release.send(()).unwrap();
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        assert_eq!(
            visible(v).len(),
            usize::from(!matches!(case, "dismiss" | "held_dismiss")),
            "{case}"
        );
        for _ in 0..2 {
            v.automate(Duration::ZERO, w, cx);
            assert!(!v.streams.contains_key("memory"), "{case}");
        }
        if matches!(case, "late_dismiss" | "late_pin") {
            v.change_hint(0, case == "late_pin", cx).unwrap();
        }
        if case == "closed_priority" {
            v.click(A::Cover(0), w, cx);
            assert!(visible(v).is_empty());
        }
        v.hover = false;
        match case {
            "coalesce" => v.click(A::Hint, w, cx),
            "same_priority" => v.click(A::Bring(0), w, cx),
            "new_priority" => v.click(A::Bring(1), w, cx),
            _ => (),
        }
        v.automate(Duration::ZERO, w, cx);
        assert_eq!(v.streams.contains_key("memory"), retry, "{case}");
    });
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        if retry {
            assert_eq!(visible(v), [replacement], "{case}");
        } else if case == "closed_priority" {
            assert!(v.session.priority.is_empty());
            assert!(v.session.voice_hint.is_none());
            assert!(visible(v).is_empty());
        } else {
            assert_eq!(
                visible(v).len(),
                usize::from(case.ends_with("pin")),
                "{case}"
            );
            if case.ends_with("pin") {
                v.change_hint(0, true, cx).unwrap();
                v.reveal_queued_hints(cx);
            } else {
                v.click(A::UndoHint, w, cx);
            }
            assert!(visible(v).is_empty(), "{case}");
            assert_eq!(
                store::topics(&dir).unwrap().memory["history"][0]["state"],
                "source_changed",
                "{case}"
            );
        }
    });
    no_repeat(&f, cx);
    assert_eq!(task(&dir, "memory")["calls"], if retry { 2 } else { 1 });
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn expired_corrected_hints_leave_the_waiting_list(cx: &mut gpui_kit::TestAppContext) {
    for case in ["expired", "history_only"] {
        hidden_action(cx, case);
    }
}

#[gpui_kit::test]
fn undo_cannot_revive_a_dismissed_corrected_card(cx: &mut gpui_kit::TestAppContext) {
    for case in ["dismissed", "unrelated"] {
        hidden_action(cx, case);
    }
}

#[gpui_kit::test]
fn dismissing_a_retiring_card_prevents_undo_and_retry(cx: &mut gpui_kit::TestAppContext) {
    hidden_action(cx, "retiring");
}

fn hidden_action(cx: &mut gpui_kit::TestAppContext, case: &str) {
    use crate::desktop::opportunities;
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("count").await;
        server
            .answer(
                "count",
                &update(card("Can they deliver 40 trays?", json!([1]))),
                100,
            )
            .await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    update_hint(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        v.prefs.automatic = case != "retiring";
        let expired = matches!(case, "expired" | "history_only");
        if expired {
            v.hints[0].remaining = Duration::ZERO;
            v.automate(Duration::ZERO, w, cx);
            assert!(opportunities::pending(&v.topics).any(|(i, _)| i == 0));
            if case == "history_only" {
                v.hints.clear();
            }
        } else if case == "retiring" {
            v.hover = true;
        } else {
            v.click(A::Hide(0), w, cx);
            assert!(v.session.undone.is_some());
        }
        if case == "unrelated" {
            correct_caption(v, cx, 2, "rice", "wheat", false);
        } else {
            correct_caption(v, cx, 1, "40", "14", false);
        }
        if case == "retiring" {
            assert!(v.hints[0].retiring && !v.hints[0].hidden);
            v.click(A::Hide(0), w, cx);
            v.hover = false;
            v.reveal_queued_hints(cx);
        }
        if expired {
            v.promote(0, cx).unwrap();
        } else {
            v.click(A::UndoHint, w, cx);
        }
        assert_eq!(visible(v).len(), usize::from(case == "unrelated"), "{case}");
        if case != "unrelated" {
            assert!(v.session.undone.is_none());
            assert!(opportunities::pending(&v.topics).next().is_none());
            v.topics = store::topics(&dir).unwrap();
            assert_eq!(v.topics.memory["history"][0]["state"], "source_changed");
            v.restore_hints();
            v.promote(0, cx).unwrap();
            v.change_hint(0, false, cx).unwrap();
            assert!(visible(v).is_empty());
        }
    });
    no_repeat(&f, cx);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn command_requested_card_retries_without_replaying_private_words(
    cx: &mut gpui_kit::TestAppContext,
) {
    for case in ["incidental", "requested"] {
        command_card(cx, case);
    }
}

#[gpui_kit::test]
fn command_reshow_preserves_an_existing_hint_request(cx: &mut gpui_kit::TestAppContext) {
    command_card(cx, "reshow");
}

#[gpui_kit::test]
fn private_rewording_preserves_the_original_hint_request(cx: &mut gpui_kit::TestAppContext) {
    command_card(cx, "reword");
}

#[gpui_kit::test]
fn promotion_preserves_whether_the_card_was_requested(cx: &mut gpui_kit::TestAppContext) {
    for case in ["promote_incidental", "promote_requested"] {
        command_card(cx, case);
    }
}

#[gpui_kit::test]
fn requested_pin_survives_switching_to_on_demand_before_release(cx: &mut gpui_kit::TestAppContext) {
    for case in ["pin_incidental", "pin_requested"] {
        command_card(cx, case);
    }
}

fn command_card(cx: &mut gpui_kit::TestAppContext, case: &'static str) {
    use crate::desktop::talk::Destination;
    const PRIVATE: &str = "Check delivery for my private plan";
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
    let mut server = attach(&f, &agent, context.path());
    let retry = !matches!(case, "incidental" | "promote_incidental" | "pin_incidental");
    let existing = matches!(case, "reshow" | "reword");
    let wording = if case == "reword" {
        "Confirm delivery of 40 trays"
    } else {
        "Can they deliver 40 trays?"
    };
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("warmup").await;
        let mut fields = card("Can they deliver 40 trays?", json!([1]));
        let first = if existing { fields.clone() } else { json!({}) };
        server.answer("warmup", &update(first), 100).await;
        let p = server.begin("command").await;
        assert!(message(&p).contains(PRIVATE));
        fields["board_ops"] = json!([]);
        fields["hint_ops"][0]["requested"] = json!(retry && !existing);
        fields["hint_ops"][0]["text"] = json!(wording);
        fields["hint_ops"][0]["why"] = json!("New explanation");
        fields["answer"] = json!("Done.");
        server.answer("command", &update(fields), 200).await;
        if retry {
            let p = server.begin("repair").await;
            assert!(message(&p).contains("14 trays"));
            assert!(!p.to_string().contains(PRIVATE));
            assert_eq!(state(&p)["guidance"]["requested"], true);
            assert!(state(&p)["guidance"]["voice_request"].is_null());
            let mut answer = card("Can they deliver 14 trays?", json!([1]));
            answer["board_ops"] = json!([]);
            server.answer("repair", &update(answer), 300).await;
        }
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, _, _| v.prefs.automatic = false);
    if existing {
        update_hint(&f, cx);
    } else {
        update_now(&f, cx);
    }
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        v.dispatch_voice(
            1000,
            Destination::Command,
            PRIVATE.into(),
            v.voice_target(cx),
            w,
            cx,
        )
        .unwrap();
    });
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        assert_eq!(visible(v), [wording], "{case}");
        assert_eq!(v.hints[0].why, "New explanation");
        let rows = v.topics.memory["history"].as_array().unwrap();
        assert_eq!(rows.len(), 1 + usize::from(case == "reword"));
        if case == "reword" {
            assert_eq!(rows[1]["previous"], 0);
        }
        if matches!(case, "promote_requested" | "promote_incidental") {
            v.hints[0].remaining = Duration::ZERO;
            v.automate(Duration::ZERO, w, cx);
            assert!(visible(v).is_empty());
            v.click(A::Promote(0), w, cx);
            assert_eq!(visible(v), [wording]);
        }
        let pinned = matches!(case, "pin_requested" | "pin_incidental");
        if pinned {
            v.click(A::HintTime("1".into()), w, cx);
            assert!(v.prefs.automatic);
            v.click(A::Pin(0), w, cx);
        }
        correct_caption(v, cx, 1, "40", "14", false);
        if pinned {
            assert!(v.hints[0].pinned && v.hints[0].retiring);
            v.click(A::HintTime("0".into()), w, cx);
            assert!(!v.prefs.automatic);
            v.click(A::Pin(0), w, cx);
            v.reveal_queued_hints(cx);
        }
        assert!(visible(v).is_empty());
        v.automate(Duration::ZERO, w, cx);
        assert_eq!(v.streams.contains_key("memory"), retry, "{case}");
    });
    f.until(cx, idle);
    act(&f, cx, |v, _, _| {
        assert_eq!(visible(v).contains(&"Can they deliver 14 trays?"), retry);
        assert!(!v.topics.memory.to_string().contains(PRIVATE));
    });
    no_repeat(&f, cx);
    assert_eq!(task(&dir, "voice")["plan_calls"], 1);
    assert_eq!(task(&dir, "memory")["calls"], if retry { 2 } else { 1 });
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn answered_request_supersedes_a_held_preview_retry(cx: &mut gpui_kit::TestAppContext) {
    for case in ["voice", "priority", "automatic", "releasing", "before_tick"] {
        superseding_request(cx, true, case);
    }
}

#[gpui_kit::test]
fn answered_request_supersedes_a_held_recorded_retry(cx: &mut gpui_kit::TestAppContext) {
    for case in ["voice", "priority", "automatic", "releasing", "before_tick"] {
        superseding_request(cx, false, case);
    }
}

#[gpui_kit::test]
fn unfulfilled_requests_keep_one_held_retry(cx: &mut gpui_kit::TestAppContext) {
    for preview in [true, false] {
        for case in ["reading", "silent", "unsaved"] {
            superseding_request(cx, preview, case);
        }
    }
}

#[gpui_kit::test]
fn unrelated_passive_card_leaves_the_preview_request_pending(cx: &mut gpui_kit::TestAppContext) {
    superseding_request(cx, true, "unrelated");
}

#[gpui_kit::test]
fn unrelated_passive_card_leaves_the_saved_request_pending(cx: &mut gpui_kit::TestAppContext) {
    superseding_request(cx, false, "unrelated");
}

#[gpui_kit::test]
fn interrupted_new_request_leaves_the_earlier_request_pending(cx: &mut gpui_kit::TestAppContext) {
    for preview in [true, false] {
        superseding_request(cx, preview, "interrupted");
    }
}

#[gpui_kit::test]
fn saved_hint_satisfies_a_request_even_when_the_turn_later_fails(
    cx: &mut gpui_kit::TestAppContext,
) {
    for preview in [true, false] {
        superseding_request(cx, preview, "failed_after_save");
    }
}

#[gpui_kit::test]
fn mixed_reply_keeps_a_blocked_preview_retry_in_either_order(cx: &mut gpui_kit::TestAppContext) {
    for case in ["blocked_first", "blocked_last", "later_supplied"] {
        superseding_request(cx, true, case);
    }
}

#[gpui_kit::test]
fn mixed_reply_keeps_a_blocked_saved_retry_in_either_order(cx: &mut gpui_kit::TestAppContext) {
    for case in ["blocked_first", "blocked_last", "later_supplied"] {
        superseding_request(cx, false, case);
    }
}

#[gpui_kit::test]
fn shared_background_does_not_answer_a_requested_card(cx: &mut gpui_kit::TestAppContext) {
    for preview in [true, false] {
        superseding_request(cx, preview, "shared_passive");
        superseding_request(cx, preview, "shared_pair");
    }
}

#[gpui_kit::test]
fn shared_background_keeps_a_blocked_retry_in_either_order(cx: &mut gpui_kit::TestAppContext) {
    for preview in [true, false] {
        for case in ["shared_first", "shared_last"] {
            superseding_request(cx, preview, case);
        }
    }
}

#[gpui_kit::test]
fn two_subjects_on_one_caption_do_not_share_a_retry(cx: &mut gpui_kit::TestAppContext) {
    for preview in [true, false] {
        superseding_request(cx, preview, "shared_turn");
    }
}

#[gpui_kit::test]
fn same_subject_needs_the_changed_evidence_for_a_new_intent(cx: &mut gpui_kit::TestAppContext) {
    for preview in [true, false] {
        for case in ["shared_relevant", "shared_unchanged"] {
            superseding_request(cx, preview, case);
        }
    }
}

#[gpui_kit::test]
fn repeated_corrections_keep_both_changed_sources(cx: &mut gpui_kit::TestAppContext) {
    for preview in [true, false] {
        for case in ["shared_repeat_first", "shared_repeat_last"] {
            superseding_request(cx, preview, case);
        }
    }
}

fn superseding_request(cx: &mut gpui_kit::TestAppContext, preview: bool, case: &'static str) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
    let mut server = attach(&f, &agent, context.path());
    let (release, wait) = tokio::sync::oneshot::channel();
    let (ready, received) = tokio::sync::watch::channel(false);
    let (finish, done) = tokio::sync::oneshot::channel();
    let shared = case.starts_with("shared_");
    let mixed = matches!(
        case,
        "blocked_first" | "blocked_last" | "later_supplied" | "shared_first" | "shared_last"
    );
    let passive = matches!(case, "automatic" | "unrelated") || shared && !mixed;
    let relevant_update = matches!(
        case,
        "automatic" | "shared_relevant" | "shared_repeat_first" | "shared_repeat_last"
    );
    let retry = shared && !relevant_update
        || matches!(
            case,
            "reading"
                | "silent"
                | "unsaved"
                | "unrelated"
                | "interrupted"
                | "blocked_first"
                | "blocked_last"
        );
    let script = f.rt.spawn(async move {
        server.persist().await;
        let p = server.begin("old").await;
        assert_eq!(state(&p)["guidance"]["voice_request"], "Old request");
        let sources = if case == "shared_pair" { json!([1,2]) } else if shared { json!([1,3]) } else { json!([1]) };
        let fields = card("Can they deliver 40 trays?", sources);
        if preview {
            server.stream_cards("old", &fields).await;
        }
        wait.await.unwrap();
        server.answer("old", &update(fields), 100).await;
        let p = server.begin("new").await;
        assert!(message(&p).contains("14 trays"), "{}", message(&p));
        assert!(!p.to_string().contains("Old request"));
        let guidance = &state(&p)["guidance"];
        assert_eq!(guidance["requested"] == true, !passive);
        if case == "voice" {
            assert_eq!(guidance["voice_request"], "New request");
        }
        let mut new = card("Confirm the rice supplier", json!([2]));
        new["hint_ops"][0]["subject"] = json!("Rice");
        new["hint_ops"][0]["intent"] = json!("supplier");
        if shared && case != "shared_pair" {
            new["hint_ops"][0]["source_turn_ids"] = json!([2,3]);
        }
        if case == "shared_turn" {
            new["hint_ops"][0]["subject"] = json!("Salmon");
            new["hint_ops"][0]["source_turn_ids"] = json!([1]);
            new["hint_ops"][0]["text"] = json!("Confirm the salmon supplier");
        }
        if case == "shared_unchanged" {
            new["hint_ops"][0]["subject"] = json!("Delivery");
            new["hint_ops"][0]["source_turn_ids"] = json!([3]);
        }
        if case == "priority" {
            assert_eq!(guidance["priority_topic_id"], "item-1");
            new["hint_ops"][0]["topic_id"] = json!("item-1");
        }
        let mut relevant = card("Confirm space for 14 trays", json!([1]));
        relevant["hint_ops"][0]["intent"] = json!("capacity");
        if case == "shared_repeat_last" {
            relevant["hint_ops"][0]["source_turn_ids"] = json!([3]);
            relevant["hint_ops"][0]["text"] = json!("Confirm delivery on Monday");
        }
        if mixed {
            let blocked = card("Ask about the 14 trays", json!([1]))["hint_ops"][0].take();
            let ops = new["hint_ops"].as_array_mut().unwrap();
            ops.insert(usize::from(matches!(case, "blocked_last" | "shared_last")),blocked);
            if case == "later_supplied" {
                ops.push(relevant["hint_ops"][0].take());
            }
        } else if relevant_update {
            new = relevant;
        } else if case == "reading" {
            new = card("Ask about the 14 trays", json!([1]));
        } else if matches!(case,"silent"|"unsaved") {
            new["hint_ops"] = json!([]);
        }
        new["board_ops"] = json!([]);
        ready.send(true).unwrap();
        done.await.unwrap();
        match case {
            "interrupted" => {
                server.respond("turn/interrupt",json!({})).await;
                server.usage("new", [200,0,10], [100,0,10]).await;
                server.finish("new","interrupted").await;
            }
            "failed_after_save" => {
                server.send(json!({"method":"turn/completed","params":{"threadId":"a","turn":{
                    "id":"new","status":"failed","error":{"codexErrorInfo":"usageLimitExceeded","message":"limit"}
                }}})).await;
            }
            _ => server.answer("new", &update(new), 200).await,
        }
        if retry {
            let p = server.begin("repair").await;
            let guidance = &state(&p)["guidance"];
            assert_eq!(guidance["requested"], true);
            assert_eq!(
                guidance["voice_request"].as_str(),
                preview.then_some("Old request")
            );
            let mut answer = card("Can they deliver 14 trays?", json!([1]));
            answer["board_ops"] = json!([]);
            server.answer("repair", &update(answer), 300).await;
        }
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, w, cx| {
        v.prefs.automatic = passive;
        v.session.voice_hint = Some("Old request".into());
        v.command(A::Hint, w, cx).unwrap();
    });
    if preview {
        f.until(cx, |v| !visible(v).is_empty());
    }
    let edit = |v: &mut Desktop, cx: &mut gpui_kit::Context<Desktop>| {
        assert_eq!(v.hints[0].record.is_none(), preview);
        v.hover = true;
        correct_caption(v, cx, 1, "40", "14", false);
    };
    if preview {
        act(&f, cx, |v, _, cx| edit(v, cx));
    }
    release.send(()).unwrap();
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        if !preview {
            edit(v, cx);
        }
        if case.starts_with("shared_repeat") {
            correct_caption(v, cx, 3, "Friday", "Monday", false);
        }
        assert!(v.hints[0].retiring);
        if case == "before_tick" {
            v.hover = false;
        }
        match case {
            _ if passive => v.request_with("memory", None, true, w, cx).unwrap(),
            "priority" => v.click(A::Bring(0), w, cx),
            "voice" => {
                v.session.voice_hint = Some("New request".into());
                v.command(A::Hint, w, cx).unwrap();
            }
            _ => v.click(A::Hint, w, cx),
        }
    });
    f.until(cx, |_| *received.borrow());
    act(&f, cx, |v, w, cx| {
        if matches!(case, "before_tick" | "releasing") {
            v.hover = false;
            v.automate(Duration::ZERO, w, cx);
            assert!(!v.session.hint_requested);
        }
        if case == "interrupted" {
            v.click(A::SkipTurn, w, cx);
        }
        if matches!(case, "unsaved" | "failed_after_save") {
            let rev = v.orientation().unwrap()["state"]["hint_rev"].clone();
            v.topic_error = (case == "unsaved").then(|| "disk full".into());
            let receipt=v.delta_call(&crate::quality::ToolCall {
                thread_id:"a".into(),turn_id:"new".into(),call_id:"failed".into(),namespace:None,
                tool:"hint".into(),
                arguments:json!({"base_rev":rev,"ops":[{"op":"show","kind":"suggest","subject":"Rice","intent":"supplier","text":"Confirm the rice supplier","why":"Open","source_turn_ids":[2]}]}),
                supported_result_format:None,
            },cx);
            v.topic_error = None;
            if case == "unsaved" {
                assert_eq!(receipt["code"], "save_failed", "{receipt}");
            } else {
                assert_eq!(receipt["status"], "ok", "{receipt}");
                assert_eq!(receipt["results"][0]["queued"], true, "{receipt}");
            }
        }
    });
    finish.send(()).unwrap();
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        if case == "failed_after_save" {
            assert!(v.session.failed.contains(&"memory"));
        }
        if case == "reading" || mixed {
            assert_eq!(
                v.session
                    .drafts
                    .delta
                    .as_ref()
                    .unwrap()
                    .engine
                    .rejected
                    .get("user_reading"),
                Some(&1)
            );
        }
        if v.hover {
            assert_eq!(visible(v), ["Can they deliver 40 trays?"], "{case}");
        }
        v.hover = false;
        v.automate(Duration::ZERO, w, cx);
        assert_eq!(
            v.streams.contains_key("memory"),
            retry,
            "preview={preview}, {case}"
        );
    });
    f.until(cx, idle);
    act(&f, cx, |v, _, _| {
        let expected: &[&str] = if case == "later_supplied" {
            &["Confirm the rice supplier", "Confirm space for 14 trays"]
        } else if case == "shared_turn" {
            &["Confirm the salmon supplier", "Can they deliver 14 trays?"]
        } else if case == "unrelated" || mixed || shared && retry {
            &["Confirm the rice supplier", "Can they deliver 14 trays?"]
        } else if case == "shared_repeat_last" {
            &["Confirm delivery on Monday"]
        } else if relevant_update {
            &["Confirm space for 14 trays"]
        } else if retry {
            &["Can they deliver 14 trays?"]
        } else {
            &["Confirm the rice supplier"]
        };
        assert_eq!(visible(v), expected, "{case}");
        assert!(!v.topics.memory.to_string().contains("Old request"));
    });
    no_repeat(&f, cx);
    if case != "failed_after_save" {
        assert_eq!(task(&dir, "memory")["calls"], if retry { 3 } else { 2 });
    }
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn corrected_expiry_allows_a_valid_inflight_revision(cx: &mut gpui_kit::TestAppContext) {
    for case in ["unchanged", "dismissed", "corrected"] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
        let mut server = attach(&f, &agent, context.path());
        let (finish, wait) = tokio::sync::oneshot::channel();
        let script = f.rt.spawn(async move {
            server.persist().await;
            server.begin("count").await;
            server
                .answer(
                    "count",
                    &update(card("Can they deliver 40 trays?", json!([1]))),
                    100,
                )
                .await;
            let turn = server.begin("rewrite").await;
            assert_eq!(state(&turn)["guidance"]["reword"], true);
            wait.await.unwrap();
            let mut answer = card("Confirm the rice delivery", json!([2]));
            answer["board_ops"] = json!([]);
            server.answer("rewrite", &update(answer), 200).await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        act(&f, cx, |v, _, _| v.prefs.automatic = false);
        update_hint(&f, cx);
        f.until(cx, idle);
        update_hint(&f, cx);
        f.until(cx, |_| agent.running());
        act(&f, cx, |v, w, cx| {
            assert_eq!(v.session.hint_run.as_ref().unwrap().prior.len(), 1);
            if case == "dismissed" {
                v.click(A::Hide(0), w, cx);
            } else {
                v.hints[0].remaining = Duration::ZERO;
                v.automate(Duration::ZERO, w, cx);
            }
            assert!(visible(v).is_empty());
            if case != "unchanged" {
                correct_caption(v, cx, 1, "40", "14", false);
                assert_eq!(v.topics.memory["history"][0]["state"], "source_changed");
            }
        });
        finish.send(()).unwrap();
        f.until(cx, idle);
        act(&f, cx, |v, _, _| {
            if case == "dismissed" {
                assert!(visible(v).is_empty());
            } else {
                assert_eq!(visible(v), ["Confirm the rice delivery"], "{case}");
                let new = v.hints.iter().find(|h| !h.hidden).unwrap();
                assert_eq!(new.source_turn_ids, [2]);
                let row = &v.topics.memory["history"][new.record.unwrap()];
                assert_eq!(row["previous"].as_u64(), (case == "unchanged").then_some(0));
            }
        });
        no_repeat(&f, cx);
        assert_eq!(task(&dir, "memory")["calls"], 2);
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}

#[gpui_kit::test]
fn scheduled_repair_does_not_supersede_a_pinned_request(cx: &mut gpui_kit::TestAppContext) {
    for case in ["explicit", "scheduled"] {
        two_requests(cx, case);
    }
}

#[gpui_kit::test]
fn a_rewrite_resolved_by_previous_id_is_not_a_live_answer(cx: &mut gpui_kit::TestAppContext) {
    for case in ["live", "resolved"] {
        two_requests(cx, case);
    }
}

fn rice_card(text: &str) -> Value {
    let mut fields = card(text, json!([2]));
    fields["board_ops"] = json!([]);
    fields["hint_ops"][0]["subject"] = json!("Rice");
    fields["hint_ops"][0]["intent"] = json!("supplier");
    fields
}

fn two_requests(cx: &mut gpui_kit::TestAppContext, case: &'static str) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
    let mut server = attach(&f, &agent, context.path());
    let retry = matches!(case, "scheduled" | "resolved");
    let edit_b = matches!(case, "scheduled" | "explicit");
    let wording = if edit_b {
        "Confirm the wheat supplier"
    } else {
        "Check who supplies rice"
    };
    let script=f.rt.spawn(async move {
        server.persist().await;
        server.begin("trays").await;
        server.answer("trays",&update(card("Can they deliver 40 trays?",json!([1]))),100).await;
        server.begin("rice").await;
        server.answer("rice",&update(rice_card("Confirm the rice supplier")),200).await;
        let p=server.begin("replacement").await;
        assert!(message(&p).contains("14 trays"));
        assert_eq!(state(&p)["guidance"]["requested"],true);
        let mut fields=rice_card(wording);
        if case=="resolved" {
            fields["hint_ops"].as_array_mut().unwrap().push(json!({
                "op":"resolve","hint_id":"h-2","turn_id":3,"quote":"Ben brings the rice","resolution":"answered"
            }));
        }
        server.answer("replacement",&update(fields),300).await;
        if retry {
            let p=server.begin("trays-again").await;
            assert_eq!(state(&p)["guidance"]["requested"],true);
            let mut answer=card("Can they deliver 14 trays?",json!([1]));
            answer["board_ops"]=json!([]);
            server.answer("trays-again",&update(answer),400).await;
        }
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, _, _| v.prefs.automatic = false);
    update_hint(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| v.click(A::Pin(0), w, cx));
    update_hint(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        assert_eq!(visible(v).len(), 2);
        assert!(v.hints[0].pinned && v.hints[0].requested && v.hints[1].requested);
        assert_eq!(v.hints[1].record, Some(1));
        correct_caption(v, cx, 1, "40", "14", false);
        if edit_b {
            correct_caption(v, cx, 2, "rice", "wheat", false);
        }
        if case == "scheduled" {
            v.automate(Duration::ZERO, w, cx);
        } else {
            v.click(A::Hint, w, cx);
        }
        assert!(v.streams.contains_key("memory"));
    });
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        let saved = store::topics(&dir).unwrap();
        let rows = &saved.memory["history"];
        assert_eq!(rows[2]["text"], wording, "{case}");
        if !edit_b {
            assert_eq!(rows[1]["state"], "revised");
            assert_eq!(rows[2]["previous"], 1);
        }
        assert_eq!(
            rows[2]["state"],
            if case == "resolved" {
                "addressed"
            } else {
                "live"
            }
        );
        assert_eq!(visible(v).contains(&wording), case != "resolved");
        v.click(A::Pin(0), w, cx);
        v.automate(Duration::ZERO, w, cx);
        assert_eq!(v.streams.contains_key("memory"), retry, "{case}");
    });
    f.until(cx, idle);
    act(&f, cx, |v, _, _| {
        assert_eq!(visible(v).contains(&"Can they deliver 14 trays?"), retry);
        assert_eq!(visible(v).contains(&wording), case != "resolved");
    });
    no_repeat(&f, cx);
    assert_eq!(task(&dir, "memory")["calls"], if retry { 4 } else { 3 });
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn original_reply_rejecting_the_held_preview_keeps_its_request(cx: &mut gpui_kit::TestAppContext) {
    original_reply(cx, true);
}

#[gpui_kit::test]
fn original_reply_omitting_the_held_preview_keeps_its_request(cx: &mut gpui_kit::TestAppContext) {
    original_reply(cx, false);
}

fn original_reply(cx: &mut gpui_kit::TestAppContext, reject: bool) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
    let mut server = attach(&f, &agent, context.path());
    let (finish, wait) = tokio::sync::oneshot::channel();
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("original").await;
        let mut fields = card("Can they deliver 40 trays?", json!([1]));
        server.stream_cards("original", &fields).await;
        wait.await.unwrap();
        let mut rice = rice_card("Confirm the rice supplier");
        rice["hint_ops"][0]["requested"] = json!(false);
        if !reject {
            fields["hint_ops"] = json!([]);
        }
        fields["hint_ops"]
            .as_array_mut()
            .unwrap()
            .push(rice["hint_ops"][0].take());
        server.answer("original", &update(fields), 100).await;
        let p = server.begin("repair").await;
        assert!(message(&p).contains("14 trays"));
        assert_eq!(state(&p)["guidance"]["requested"], true);
        let mut answer = card("Can they deliver 14 trays?", json!([1]));
        answer["board_ops"] = json!([]);
        server.answer("repair", &update(answer), 200).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, _, _| v.prefs.automatic = false);
    update_hint(&f, cx);
    f.until(cx, |v| !visible(v).is_empty());
    act(&f, cx, |v, _, cx| {
        v.hover = true;
        correct_caption(v, cx, 1, "40", "14", false);
    });
    finish.send(()).unwrap();
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        assert_eq!(visible(v), ["Can they deliver 40 trays?"]);
        assert_eq!(
            v.topics.memory["history"][0]["text"],
            "Confirm the rice supplier"
        );
        assert_eq!(
            v.session
                .drafts
                .delta
                .as_ref()
                .unwrap()
                .engine
                .rejected
                .contains_key("source_changed"),
            reject
        );
        v.automate(Duration::ZERO, w, cx);
        assert!(!v.streams.contains_key("memory"));
        v.hover = false;
        v.automate(Duration::ZERO, w, cx);
        assert_eq!(visible(v), ["Confirm the rice supplier"]);
        assert!(v.streams.contains_key("memory"), "reject={reject}");
    });
    f.until(cx, idle);
    act(&f, cx, |v, _, _| {
        assert_eq!(
            visible(v),
            ["Confirm the rice supplier", "Can they deliver 14 trays?"]
        )
    });
    no_repeat(&f, cx);
    assert_eq!(task(&dir, "memory")["calls"], 2);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn pinned_duplicate_keeps_its_retry_in_mixed_replies(cx: &mut gpui_kit::TestAppContext) {
    for case in ["blocked_first", "blocked_last", "later_supplied"] {
        pinned_reply(cx, case);
    }
}

#[gpui_kit::test]
fn pin_during_a_request_keeps_the_blocked_update_pending(cx: &mut gpui_kit::TestAppContext) {
    pinned_reply(cx, "update_pinned");
}

#[gpui_kit::test]
fn blocked_preview_record_keeps_its_pinned_retry(cx: &mut gpui_kit::TestAppContext) {
    pinned_reply(cx, "preview_hidden_or_pinned");
}

fn pinned_reply(cx: &mut gpui_kit::TestAppContext, case: &'static str) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Ephemeral);
    let mut server = attach(&f, &agent, context.path());
    let (finish, wait) = tokio::sync::oneshot::channel();
    let retry = case != "later_supplied";
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("old").await;
        let mut first = card("Can they deliver 40 trays?", json!([1, 2]));
        first["board_ops"][0]["ref"] = json!("food");
        first["hint_ops"][0]["topic_id"] = json!("food");
        server.answer("old", &update(first), 100).await;
        let p = server.begin("new").await;
        assert!(message(&p).contains("14 trays"));
        assert_eq!(state(&p)["guidance"]["requested"], true);
        let mut second = rice_card("Confirm the rice supplier");
        let mut blocked = card("Check delivery of 14 trays", json!([1]))["hint_ops"][0].take();
        blocked["topic_id"] = json!("item-1");
        let ops = second["hint_ops"].as_array_mut().unwrap();
        ops.insert(usize::from(case == "blocked_last"), blocked);
        if !retry {
            let mut other = card("Confirm space for 14 trays", json!([1]))["hint_ops"][0].take();
            other["topic_id"] = json!("item-1");
            other["intent"] = json!("capacity");
            ops.push(other);
        }
        wait.await.unwrap();
        server.answer("new", &update(second), 200).await;
        if retry {
            let p = server.begin("repair").await;
            assert_eq!(state(&p)["guidance"]["requested"], true);
            let mut answer = card("Can they deliver 14 trays?", json!([1]));
            answer["board_ops"] = json!([]);
            answer["hint_ops"][0]["topic_id"] = json!("item-1");
            server.answer("repair", &update(answer), 300).await;
        }
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, _, _| v.prefs.automatic = false);
    update_hint(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        assert_eq!(v.hints[0].topic, "item-1");
        if case == "update_pinned" {
            v.hover = true;
        } else {
            v.click(A::Pin(0), w, cx);
        }
        correct_caption(v, cx, 1, "40", "14", false);
        v.click(A::Hint, w, cx);
        if case == "update_pinned" {
            v.click(A::Pin(0), w, cx);
            v.hover = false;
        } else if case == "preview_hidden_or_pinned" {
            // Exercise the ranking guard directly. The ordinary Pin action
            // removes a committed preview from this list.
            v.session
                .hint_run
                .as_mut()
                .unwrap()
                .preview
                .push(v.hints[0].hint_id);
        }
        assert!(v.hints[0].pinned && v.hints[0].retiring);
    });
    finish.send(()).unwrap();
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        let reason = match case {
            "update_pinned" | "preview_hidden_or_pinned" => case,
            _ => "visible_duplicate",
        };
        let rejected = &v.session.drafts.delta.as_ref().unwrap().engine.rejected;
        assert_eq!(rejected.get(reason), Some(&1), "{case}: {rejected:?}");
        assert!(visible(v).contains(&"Confirm the rice supplier"));
        v.click(A::Pin(0), w, cx);
        v.automate(Duration::ZERO, w, cx);
        assert_eq!(v.streams.contains_key("memory"), retry, "{case}");
    });
    f.until(cx, idle);
    act(&f, cx, |v, _, _| {
        let trays = if retry {
            "Can they deliver 14 trays?"
        } else {
            "Confirm space for 14 trays"
        };
        assert_eq!(visible(v), ["Confirm the rice supplier", trays], "{case}");
    });
    no_repeat(&f, cx);
    assert_eq!(task(&dir, "memory")["calls"], if retry { 3 } else { 2 });
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}
