use super::*;
use crate::store::AnswerState;

#[gpui_kit::test]
fn first_aid_action_leaves_to_do_only_on_explicit_replacement(cx: &mut gpui_kit::TestAppContext) {
    for replace in [false, true] {
        let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
        let mut server = attach(&f, &agent, context.path());
        let script = f.rt.spawn(async move {
            server.persist().await;
            server.begin("defer").await;
            let first = update(json!({"board_ops":[
                {"op":"create_topic","title":"First aid","ref":"new-1","summary":null},
                {"op":"open_question","topic_id":"new-1","text":"Who covers first aid?","intent":"cover","turn_ids":[1],"known":null,"gaps":null,"ref":"new-2"},
                {"op":"add_fact","topic_id":"new-1","kind":"action","text":"Confirm first aid cover.","turn_id":2,"quote":"Let me check.","owner":"Ruth","deadline":null,"replaces_entry_id":null},
                {"op":"add_fact","topic_id":"new-1","kind":"action","text":"Call the insurer.","turn_id":2,"quote":"I will call the insurer.","owner":"Ruth","deadline":null,"replaces_entry_id":null},
                {"op":"update_question","question_id":"new-2","state":"deferred","answer":"Ruth will check.","answer_turn_id":2,"answer_quote":"Let me check.","speaker_independent":null,"known":null,"gaps":[]},
                {"op":"update_topic","topic_id":"new-1","status":"deferred","title":null,"summary":null}
            ]}));
            server.answer("defer",&first,100).await;
            let next=server.begin("answer").await;
            let results=&state(&next)["last_results"]["board_ops"];
            assert!(results.as_array().unwrap().iter().all(|op|op["status"]=="ok"),"{results}");
            let mut ops=vec![json!({"op":"update_question","question_id":"q-1","state":"answered","answer":"Helen is covering first aid.","answer_turn_id":3,"answer_quote":"Helen confirmed.","speaker_independent":null,"known":null,"gaps":[]})];
            if replace {
                ops.push(json!({"op":"add_fact","topic_id":"item-1","kind":"observation","text":"Cover confirmed.","turn_id":3,"quote":"Helen confirmed.","replaces_entry_id":"e2-1","owner":null,"deadline":null}));
            }
            ops.push(json!({"op":"update_topic","topic_id":"item-1","status":"covered","title":null,"summary":null}));
            server.answer("answer",&update(json!({"board_ops":ops})),200).await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        let first = "[00:01] Maya · Who covers first aid?\n[00:02] Ruth · Let me check. I will call the insurer.";
        for text in [
            first.to_string(),
            format!("{first}\n[00:03] Ruth · Helen confirmed."),
        ] {
            act(&f, cx, |v, _, cx| {
                let rows = TranscriptTurn::legacy(&text);
                store::recover_transcript(&dir, &text).unwrap();
                store::save_turns(&dir, &rows).unwrap();
                v.update_captions(text, rows, cx);
            });
            update_now(&f, cx);
            f.until(cx, idle);
        }
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
        let board = store::topics(&dir).unwrap();
        let topic = &board.topics[0];
        assert_eq!(topic.questions[0].state, AnswerState::Answered);
        assert!(matches!(topic.status, store::TopicStatus::Covered));
        let actions = crate::desktop::tasks::context(&board);
        assert_eq!(actions.len(), if replace { 1 } else { 2 }, "{actions:?}");
        assert!(
            actions
                .iter()
                .any(|a| a["text"] == "Call the insurer." && a["outcome"].is_null())
        );
        assert_eq!(
            actions
                .iter()
                .any(|a| a["text"] == "Confirm first aid cover." && a["outcome"].is_null()),
            !replace
        );
    }
}

#[gpui_kit::test]
fn school_chairs_answer_and_correction_share_the_last_update(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script=f.rt.spawn(async move {
        server.persist().await;
        server.begin("chairs").await;
        let open=update(json!({"board_ops":[
            {"op":"create_topic","title":"Chairs on loan from the school","ref":"new-1","summary":null},
            {"op":"open_question","topic_id":"new-1","text":"How many chairs did the school agree to lend for the fair?",
                "intent":"school-chair-count","turn_ids":[21],"known":null,"gaps":["Number of chairs agreed with the school"],"ref":null}
        ]}));
        server.answer("chairs",&open,100).await;
        let p=server.begin("answer").await;
        let id=state(&p)["last_results"]["board_ops"][1]["question_id"].clone();
        assert!(id.is_string());
        let fields=json!({"board_ops":[
            {"op":"update_question","question_id":id,"state":"answered","known":"The school has agreed to lend 50 chairs.","gaps":[],
             "answer":"The school agreed to lend 50 chairs, to be collected on Friday.","answer_turn_id":22,
             "answer_quote":"They've agreed to lend us fifty chairs","speaker_independent":null},
            {"op":"add_fact","topic_id":"item-1","kind":"action","text":"Collect the 50 chairs from the school on Friday. No individual collector was named.",
             "turn_id":22,"quote":"we collect them on Friday","replaces_entry_id":null,"owner":null,"deadline":"Friday"},
            {"op":"update_topic","topic_id":"item-1","title":null,"status":"covered","summary":"Ruth confirmed that the school agreed to lend 50 chairs for collection on Friday."}
        ],"transcript_ops":[{"op":"correct","turn_id":22,"heard":"fifteen","likely":"fifty","reason":"Audio","confidence":0.99,"vocabulary":null}]});
        server.answer("answer",&update(fields),200).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    for text in [
        "[04:49] Maya · One last thing. How many chairs did the school agree to lend us?",
        "[04:49] Maya · One last thing. How many chairs did the school agree to lend us?\n[04:55] Ruth · They've agreed to lend us fifteen chairs, and we collect them on Friday.",
    ] {
        act(&f, cx, |v, _, cx| {
            let mut rows = TranscriptTurn::legacy(text);
            for (i, row) in rows.iter_mut().enumerate() {
                row.turn_id = 21 + i as u64;
            }
            store::recover_transcript(&dir, text).unwrap();
            store::save_turns(&dir, &rows).unwrap();
            v.update_captions(text.to_owned(), rows, cx);
        });
        update_now(&f, cx);
        f.until(cx, idle);
    }
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
    let doc = store::document(&dir).unwrap();
    let board = store::topics(&dir).unwrap();
    let topic = &board.topics[0];
    let q = &topic.questions[0];
    assert_eq!(q.state, AnswerState::Answered);
    assert!(matches!(topic.status, store::TopicStatus::Covered));
    let proof = q.answer.as_ref().unwrap();
    assert_eq!(proof["turn_id"], 22);
    assert_eq!(proof["quote"], "They've agreed to lend us fifteen chairs");
    let (shown, _) = crate::desktop::citations::Citations::new(&doc.turns)
        .resolution(proof)
        .unwrap();
    assert_eq!(shown, "They've agreed to lend us fifty chairs");
}

fn delivery_fields(source: u64, quote: &str) -> Value {
    let mut fields = card("Confirm the pickup time", json!([source]));
    fields["hint_ops"][0]["topic_id"] = json!("new-1");
    fields["board_ops"] = json!([
        {"op":"create_topic","title":"Dinner","ref":"new-1","summary":null},
        {"op":"open_question","topic_id":"new-1","text":"Who brings the rice?","intent":"delivery","turn_ids":[2],"ref":"new-2","known":null,"gaps":null},
        {"op":"update_question","question_id":"new-2","state":"answered","answer":"Beth","answer_turn_id":source,"answer_quote":quote,"known":null,"gaps":null,"speaker_independent":null},
        {"op":"add_fact","topic_id":"new-1","kind":"action","text":"Collect rice on Friday.","turn_id":3,"quote":"rice on Friday","replaces_entry_id":null,"owner":null,"deadline":null}
    ]);
    fields["transcript_ops"] = json!([
        {"op":"correct","turn_id":source,"heard":"Ben","likely":"Beth","reason":"Audio","confidence":1.0,"vocabulary":null}
    ]);
    fields
}

#[gpui_kit::test]
fn joined_answer_keeps_the_quote_sent_to_the_agent(cx: &mut gpui_kit::TestAppContext) {
    check_joined_quotes(cx, 4);
}

#[gpui_kit::test]
fn joined_fact_and_resolution_survive_a_separate_answer_correction(
    cx: &mut gpui_kit::TestAppContext,
) {
    check_joined_quotes(cx, 3);
}

fn check_joined_quotes(cx: &mut gpui_kit::TestAppContext, source: u64) {
    let (Recording { f, dir, context }, agent) = record(cx, AgentAudio::Off);
    let mut server = attach(&f, &agent, context.path());
    let script = f.rt.spawn(async move {
        server.persist().await;
        server.begin("join").await;
        let mut first = card("Who should confirm the delivery?", json!([2]));
        first["board_ops"] = json!([]);
        first["transcript_ops"] = json!([{"op":"resegment","turn_ids":[4,5],
                "rows":[{"turn_id":4,"text":"Ben brings the rice"}]}]);
        server.answer("join", &update(first), 100).await;
        let next = server.begin("answer").await;
        let prior = &state(&next)["last_results"];
        assert_eq!(prior["transcript_ops"][0]["status"], "ok", "{prior}");
        assert!(prior["hint_ops"][0]["hint_id"].is_string(), "{prior}");
        let mut fields = delivery_fields(source, "Ben brings the rice");
        if source == 3 {
            let mut other = fields["transcript_ops"][0].clone();
            other["turn_id"] = json!(4);
            fields["transcript_ops"].as_array_mut().unwrap().push(other);
        }
        fields["board_ops"][3]["turn_id"] = json!(4);
        fields["board_ops"][3]["quote"] = json!("Ben brings the rice");
        fields["hint_ops"] = json!([{"op":"resolve","hint_id":prior["hint_ops"][0]["hint_id"],
                "turn_id":4,"quote":"Ben brings the rice","resolution":"answered"}]);
        server.answer("answer", &update(fields), 200).await;
        let p = server.begin("verify").await;
        let results = &state(&p)["last_results"];
        for field in ["board_ops", "hint_ops", "transcript_ops"] {
            let ops = results[field].as_array().unwrap();
            assert!(
                !ops.is_empty() && ops.iter().all(|op| op["status"] == "ok"),
                "{source} {results}"
            );
        }
        server.answer("verify", &update(json!({})), 300).await;
        assert!(server.receive().await.is_none());
    });
    spin(&f);
    act(&f, cx, |v, _, cx| {
        say(v, "[00:14] Ada · Ben brings", 40_000, cx);
        say(v, "[00:16] Ada · the rice", 40_000, cx);
        let mut rows = (*v.turns).clone();
        for (i, row) in rows.iter_mut().enumerate() {
            row.audio_file = "audio.flac".into();
            let start = i as u64 * 2000;
            row.span = Some(store::TurnSpan {
                start,
                end: start + 1500,
                source: 1,
            });
        }
        store::save_turns(&dir, &rows).unwrap();
        v.update_captions(v.transcript.clone(), rows, cx);
    });
    update_hint(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| {
        assert!(v.turns[4].hidden());
        say(v, "[00:18] Ada · Also bring trays", 50_000, cx);
    });
    update_now(&f, cx);
    f.until(cx, idle);
    act(&f, cx, |v, _, cx| {
        assert_eq!(v.turns[3].visible(), "Beth brings the rice");
        say(v, "[00:20] Ada · And glasses", 60_000, cx);
    });
    update_now(&f, cx);
    f.until(cx, idle);
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn replacement_hint_accepts_its_own_saved_background_correction(cx: &mut gpui_kit::TestAppContext) {
    let (Recording { f, dir, context }, agent) =
        record_with_persistence(cx, AgentAudio::Single, false);
    capture(&dir);
    let mut old = attach(&f, &agent, context.path());
    let (client, stream) = duplex(1 << 20);
    let mut next = peer(stream);
    let script = f.rt.spawn(async move {
        old.temporary_or_resume(false).await;
        old.speech("first", &[1, 2, 3]).await;
        old.answer("first", &update(json!({"note_ops":complete_note()})), 100)
            .await;
        assert!(old.receive().await.is_none());
        next.temporary_or_resume(false).await;
        let p = next.speech("replacement", &[]).await;
        assert!(message(&p).contains("Meeting background"));
        assert!(message(&p).contains("Ben brings the rice"));
        next.answer(
            "replacement",
            &update(delivery_fields(3, "Beth brings the rice")),
            200,
        )
        .await;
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
    act(&f, cx, |v, w, cx| {
        v.session.refresh_board = true;
        v.session.hint_requested = true;
        v.request("memory", w, cx).unwrap();
    });
    f.until(cx, idle);
    act(&f, cx, |v, w, cx| {
        assert!(v.transcript.contains("Beth brings"));
        assert_eq!(v.topics.topics[0].questions[0].state, AnswerState::Answered);
        assert_eq!(visible(v), ["Confirm the pickup time"]);
        assert!(!v.session.hint_requested);
        v.automate(Duration::ZERO, w, cx);
        assert!(!v.streams.contains_key("memory"));
    });
    assert_eq!(agent.listened(), [1, 2, 3].into());
    end(&f, cx, agent);
    f.rt.block_on(script).unwrap();
}

#[gpui_kit::test]
fn answers_use_saved_corrections_without_losing_sibling_operations(
    cx: &mut gpui_kit::TestAppContext,
) {
    for (case, quote, accepted) in [
        ("corrected", "Beth brings the rice", true),
        ("original", "Ben brings the rice", true),
        ("shared", "brings the rice", true),
        ("partial", "eth brings the rice", false),
        ("invented", "Sue brings the rice", false),
        ("save_failed", "Beth brings the rice", false),
        ("invalid", "Beth brings the rice", false),
        ("mixed", "Beth brings the rice", false),
    ] {
        let (Recording { f, dir, context }, agent) =
            record_with_persistence(cx, AgentAudio::Single, false);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let script = f.rt.spawn(async move {
            server.temporary_or_resume(false).await;
            server.speech("dinner", &[1,2,3]).await;
            let mut fields=delivery_fields(3,quote);
            fields["board_ops"].as_array_mut().unwrap().push(json!({
                "op":"add_fact","topic_id":"new-1","kind":"action","text":"Ask Beth.",
                "turn_id":3,"quote":"Beth brings","replaces_entry_id":null,"owner":null,"deadline":null
            }));
            fields["note_ops"]=complete_note();
            if case=="invalid" { fields["transcript_ops"][0]["confidence"]=json!(0.5); }
            fields["transcript_ops"].as_array_mut().unwrap().push(json!({
                "op":"correct","turn_id":1,"heard":"missing","likely":"absent","reason":"Audio",
                "confidence":1.0,"vocabulary":null
            }));
            if case=="mixed" {
                fields["transcript_ops"][1]=json!({"op":"attribute","turn_id":99,"speaker":"Ada","parts":null,"reason":"Audio"});
            }
            server.answer("dinner",&update(fields),100).await;
            let p=server.begin("next").await;
            let results = &state(&p)["last_results"];
            let board=&results["board_ops"];
            assert_eq!(board[2]["status"]=="ok",accepted,"{case} {results}");
            if !accepted {assert_eq!(board[2]["code"],"quote_not_found","{case} {results}");}
            assert_eq!(board[3]["status"],"ok","{results}");
            assert_eq!(board[4]["code"],"quote_not_found","{results}");
            assert_eq!(results["hint_ops"][0]["status"],"ok","{case} {results}");
            assert_eq!(results["note_ops"][2]["status"],"ok","{results}");
            let transcript=&results["transcript_ops"];
            if case=="save_failed" {
                assert_eq!(transcript["code"],"save_failed","{results}");
            } else {
                assert_eq!(transcript[0]["status"]=="ok",case!="invalid","{results}");
                assert_eq!(transcript[1]["status"],"invalid","{results}");
            }
            server.answer("next",&update(json!({})),200).await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        let blocker = dir.join("turns.tmp");
        if case == "save_failed" {
            std::fs::create_dir(&blocker).unwrap();
        }
        update_hint(&f, cx);
        f.until(cx, idle);
        if case == "save_failed" {
            std::fs::remove_dir(blocker).unwrap();
        }
        act(&f, cx, |v, _, cx| {
            assert_eq!(
                v.transcript.contains("Beth"),
                !matches!(case, "invalid" | "save_failed"),
                "{case}"
            );
            let q = &v.topics.topics[0].questions[0];
            assert_eq!(q.state == AnswerState::Answered, accepted, "{case}");
            if accepted {
                let expected = if case == "shared" {
                    "brings the rice"
                } else {
                    "Ben brings the rice"
                };
                assert_eq!(q.answer.as_ref().unwrap()["quote"], expected);
            }
            assert_eq!(visible(v), ["Confirm the pickup time"], "{case}");
            say(v, LATER, 60_000, cx);
        });
        update_now(&f, cx);
        f.until(cx, idle);
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}
