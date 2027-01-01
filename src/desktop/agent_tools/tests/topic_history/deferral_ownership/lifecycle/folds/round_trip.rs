use super::*;

mod repeated;

fn send_policy(a: &str) -> Value {
    json!({"id":a,"kind":"action","turn_id":6,"quote":"Policy renewed.","text":"Send the policy."})
}

#[test]
fn held_summary_obeys_the_original_order_including_explicit_clears() {
    for early in [true, false] {
        for summary in ["Helen covers.", ""] {
            let (mut live, a) = parked(false);
            let mut answer = settle(&a);
            answer["summary"] = json!(summary);
            let mut addition = send_policy(&a);
            addition["summary"] = json!("Cover is still open.");
            let batch = if early {
                json!([addition, answer])
            } else {
                json!([answer, addition])
            };
            delta(&mut live, batch, false);
            reload_and_export(&mut live);
            let t = live.topic(&a);
            assert!(t.related.iter().any(|h| h.turn_id == 6));
            let expected = if early {
                summary
            } else {
                "Cover is still open."
            };
            assert_eq!(
                t.fields.get("summary").and_then(Value::as_str),
                (!expected.is_empty()).then_some(expected)
            );
        }
    }
}

#[test]
fn held_commitment_survives_a_new_question_after_the_answer() {
    for early in [true, false] {
        let (mut live, a) = parked(false);
        live.transcript
            .push_str("\n[00:07] Ada · Who will file it?");
        live.rows.push(TranscriptTurn::new(7, "Who will file it?"));
        let q = json!({"id":a,"kind":"question","state":"open","intent":"file","turn_id":7,"quote":"Who will file it?","text":"Who will file it?"});
        let changes = if early {
            json!([send_policy(&a), settle(&a), q])
        } else {
            json!([settle(&a), send_policy(&a), q])
        };
        delta(&mut live, changes, false);
        reload_and_export(&mut live);
        let t = live.topic(&a);
        assert!(matches!(t.status, TopicStatus::Open));
        assert_eq!(t.questions[0].known, RESULT);
        assert_eq!(t.questions.len(), 2);
        assert_eq!(t.related.iter().filter(|h| h.turn_id == 6).count(), 1);
    }
}

fn verified_correction(early: bool) {
    for turn in [1, 99] {
        let (mut live, a) = parked(true);
        delta(&mut live, json!([settle(&a)]), false);
        let mut correction = settle(&a);
        correction["known"] = json!("Revised cover.");
        correction["question_turn_ids"] = json!([turn]);
        let changes = if early {
            json!([send_policy(&a), correction])
        } else {
            json!([correction, send_policy(&a)])
        };
        delta(&mut live, changes, true);
        reload_and_export(&mut live);
        let topic = live.topic(&a);
        assert_eq!(
            topic.questions[0].known,
            if turn == 1 { "Revised cover." } else { RESULT }
        );
        assert_eq!(topic.related.iter().any(|h| h.turn_id == 6), turn == 1);
        assert_eq!(topic.detail, topic.questions[0].known);
    }
}

#[test]
fn cached_proof_does_not_authorize_an_early_addition() {
    verified_correction(true);
}
#[test]
fn cached_proof_does_not_authorize_a_late_addition() {
    verified_correction(false);
}

fn due(live: &mut Live, id: &str, q: &str, text: &str, owner: &str, day: &str) {
    apply(
        live,
        json!({"op":"add_fact","topic_id":id,"kind":"action","text":text,"turn_id":3,"quote":PARK,"owner":owner,"deadline":day}),
    );
    if !q.is_empty() {
        defer(live, q);
    }
    park(live, id);
}

#[test]
fn split_and_undo_preserve_distinct_task_ids_metadata_and_manual_marks() {
    for linked in [true, false] {
        for direction in [true, false] {
            for moved in ["q-1", "q-2"] {
                if !linked && moved == "q-2" {
                    continue;
                }
                let (mut live, a, b) = fixture();
                if linked {
                    ask(&mut live, &b, "Insured?", "insurance", 2);
                }
                due(&mut live, &a, "q-1", AID, "Ruth", "Monday");
                due(
                    &mut live,
                    &b,
                    if linked { "q-2" } else { "" },
                    AID,
                    "Maya",
                    "Friday",
                );
                let ids = [&a, &b].map(|id| format!("{id}/{}", entry(&live, id, AID)));
                let independent = if moved == "q-1" { 1 } else { 0 };
                assert!(tasks::toggle(&mut live.topics, &ids[independent]));
                let (from, to) = if direction { (&a, &b) } else { (&b, &a) };
                merge_topics(&mut live, from, to);
                apply(
                    &mut live,
                    json!({"op":"update_topic","topic_id":to,"status":"open"}),
                );
                live.fact(to, 2, "Insured?", OTHER);
                let keys = json!([moved, entry(&live, to, AID)]);
                let result = apply(
                    &mut live,
                    json!({"op":"split_topic","source_topic_id":to,"new_title":"Health","move_entry_ids":keys}),
                );
                let id = result["topic_id"].as_str().unwrap();
                park(&mut live, id);
                undo(&mut live, true);
                apply(&mut live, answer(moved, 5, RESULT));
                replace(&mut live, id, AID, false);
                let export = reload_and_export(&mut live);
                assert_eq!(export.matches(AID).count(), 2, "{export}");
                let actions = tasks::context(&live.topics);
                assert_eq!(actions.len(), 2);
                for (n, (owner, day)) in [("Ruth", "Monday"), ("Maya", "Friday")]
                    .into_iter()
                    .enumerate()
                {
                    let task = actions.iter().find(|h| h["id"] == ids[n]).unwrap();
                    assert_eq!(task["outcome"].is_null(), independent != n);
                    assert!(export.contains(&format!("{owner} · {day}")));
                    let topic = live.topic(id);
                    assert!(
                        topic
                            .related
                            .iter()
                            .enumerate()
                            .any(|(i, h)| h.deadline == day
                                && h.owner == owner
                                && tasks::task_id(topic, h, i) == ids[n])
                    );
                }
                assert!(tasks::toggle(&mut live.topics, &ids[independent]));
                reload_and_export(&mut live);
                assert_eq!(
                    tasks::context(&live.topics)
                        .iter()
                        .filter(|h| h["outcome"].is_null())
                        .count(),
                    2
                );
                assert!(tasks::toggle(&mut live.topics, &ids[1 - independent]));
                reload_and_export(&mut live);
                let open: Vec<_> = tasks::context(&live.topics)
                    .into_iter()
                    .filter(|h| h["outcome"].is_null())
                    .collect();
                assert_eq!(open.len(), 1);
                assert_eq!(open[0]["id"], ids[independent]);
            }
        }
    }
}

fn different_defer(live: &mut Live, q: &str) {
    let mut op = answer(q, 4, "Nobody is available.");
    op["state"] = json!("deferred");
    apply(live, op);
}
fn alternate(live: &mut Live, id: &str) {
    apply(
        live,
        json!({"op":"add_fact","topic_id":id,"kind":"action","text":OTHER,"turn_id":4,"quote":"Nobody is available."}),
    );
}

#[test]
fn nested_reanchor_keeps_the_folded_task_link_through_both_undos() {
    let (mut live, a, b) = folded(true);
    let task = live.topic(&b).questions[0].follow_up.clone().unwrap();
    assert!(
        live.topic(&b)
            .related
            .iter()
            .any(|h| h.folded_tasks.contains(&task))
    );
    let c = apply(&mut live, json!({"op":"create_topic","title":"Third"}))["topic_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let peer = ask(&mut live, &c, "Who is covering?", "cover", 1);
    different_defer(&mut live, &peer);
    park(&mut live, &c);
    merge_topics(&mut live, &b, &c);
    let key = entry(&live, &c, AID);
    live.rows[2].edit_wording("Let me check again.".into());
    apply(
        &mut live,
        json!({"op":"revise_source","topic_id":c,"entry_id":key,"turn_id":3,"quote":"Let me check","reanchor":true}),
    );
    undo(&mut live, true);
    assert_eq!(live.topic(&b).questions[0].follow_up.as_ref(), Some(&task));
    undo(&mut live, true);
    check_owner(&mut live, &a);
}
#[test]
fn a_destination_never_linked_to_the_folded_action_cannot_revoke_the_source() {
    for case in ["different quote", "answered", "other follow-up"] {
        for early in [false, true] {
            let (mut live, a, b) = fixture();
            ask(&mut live, &b, "Who is covering?", "cover", 1);
            due(&mut live, &a, "q-1", AID, "Ruth", "Monday");
            action(&mut live, &b, AID);
            if case == "other follow-up" {
                alternate(&mut live, &b);
            }
            if case == "answered" {
                apply(&mut live, answer("q-2", 4, "Nobody is available."));
            } else {
                different_defer(&mut live, "q-2");
            }
            park(&mut live, &b);
            merge_topics(&mut live, &a, &b);
            if early {
                apply(&mut live, answer("q-2", 5, RESULT));
            }
            undo(&mut live, true);
            let untouched = json!(live.topic(&b));
            check_owner(&mut live, &a);
            assert_eq!(json!(live.topic(&b)), untouched);
        }
    }
}

#[test]
fn distinct_returned_tasks_keep_each_original_owner_after_a_combined_answer() {
    for direction in [true, false] {
        for same_quote in [true, false] {
            let (mut live, a, b) = fixture();
            ask(&mut live, &b, "Who is covering?", "cover", 1);
            due(&mut live, &a, "q-1", AID, "Ruth", "Monday");
            if same_quote {
                due(&mut live, &b, "q-2", OTHER, "Maya", "Friday");
            } else {
                alternate(&mut live, &b);
                different_defer(&mut live, "q-2");
                park(&mut live, &b);
            }
            let (from, to) = if direction { (&a, &b) } else { (&b, &a) };
            merge_topics(&mut live, from, to);
            apply(&mut live, answer("q-1", 5, RESULT));
            undo(&mut live, true);
            for (id, text) in [(&a, AID), (&b, OTHER)] {
                assert_eq!(
                    live.topic(id).questions[0].follow_up,
                    Some(format!("{id}/{}", entry(&live, id, text)))
                );
                replace(&mut live, id, text, true);
            }
        }
    }
}

#[test]
fn returned_action_requires_valid_evidence_and_no_withdrawal() {
    for lost in ["withdraw", "changed", "retract", "mute"] {
        let (mut live, a, b) = fixture();
        ask(&mut live, &b, "Who is covering?", "cover", 1);
        due(&mut live, &a, "q-1", AID, "Ruth", "Monday");
        alternate(&mut live, &b);
        different_defer(&mut live, "q-2");
        park(&mut live, &b);
        merge_topics(&mut live, &a, &b);
        apply(
            &mut live,
            json!({"op":"update_topic","topic_id":b,"status":"open"}),
        );
        match lost {
            "withdraw" => {
                apply(
                    &mut live,
                    json!({"op":"update_question","question_id":"q-1","state":"open"}),
                );
            }
            "changed" => update_action(&mut live, &b, "Let me check"),
            "retract" => {
                let key = entry(&live, &b, AID);
                live.rows[2].edit_wording("Let me check again.".into());
                apply(
                    &mut live,
                    json!({"op":"revise_source","topic_id":b,"entry_id":key,"turn_id":3,"quote":"Let me check","retract":true}),
                );
            }
            _ => mute(&mut live, 2),
        }
        undo(&mut live, true);
        assert!(live.topic(&a).questions[0].follow_up.is_none(), "{lost}");
    }
}

#[test]
fn nested_split_undo_preserves_three_stable_ids_and_deadlines() {
    let (mut live, a, b) = fixture();
    let c = apply(&mut live, json!({"op":"create_topic","title":"Third"}));
    let c = c["topic_id"].as_str().unwrap();
    due(&mut live, &a, "q-1", AID, "Ruth", "Monday");
    due(&mut live, &b, "", AID, "Maya", "Friday");
    due(&mut live, c, "", AID, "Ben", "Sunday");
    let ids = [&a[..], &b[..], c].map(|id| format!("{id}/{}", entry(&live, id, AID)));
    merge_topics(&mut live, &a, &b);
    merge_topics(&mut live, &b, c);
    apply(
        &mut live,
        json!({"op":"update_topic","topic_id":c,"status":"open"}),
    );
    live.fact(c, 2, "Insured?", OTHER);
    let keys = json!(["q-1", entry(&live, c, AID)]);
    let result = apply(
        &mut live,
        json!({"op":"split_topic","source_topic_id":c,"new_title":"Health","move_entry_ids":keys}),
    );
    let id = result["topic_id"].as_str().unwrap();
    park(&mut live, id);
    undo(&mut live, true);
    assert_eq!(tasks::context(&live.topics).len(), 2);
    undo(&mut live, true);
    apply(&mut live, answer("q-1", 5, RESULT));
    replace(&mut live, id, AID, false);
    let export = reload_and_export(&mut live);
    assert_eq!(export.matches(AID).count(), 3);
    let t = live.topic(id);
    for (n, day) in ["Monday", "Friday", "Sunday"].iter().enumerate() {
        assert!(
            t.related
                .iter()
                .enumerate()
                .any(|(i, h)| h.deadline == *day && tasks::task_id(t, h, i) == ids[n])
        );
    }
}

#[test]
fn losing_an_adopted_deferral_does_not_restore_it_on_undo() {
    let (mut live, a, b) = fixture();
    ask(&mut live, &b, "Who is covering?", "cover", 1);
    due(&mut live, &a, "q-1", AID, "Ruth", "Monday");
    action(&mut live, &b, AID);
    merge_topics(&mut live, &a, &b);
    let third = ask(&mut live, &b, "Who is filing?", "file", 2);
    defer(&mut live, &third);
    assert!(live.topic(&b).questions[0].follow_up.is_none());
    undo(&mut live, true);
    assert!(live.topic(&a).questions[0].follow_up.is_none());
}
