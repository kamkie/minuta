use super::*;

mod folds;

fn parked(sibling: bool) -> (Live, String) {
    let (mut live, a, _) = fixture();
    if sibling {
        ask(&mut live, &a, "Insured?", "insurance", 2);
        let mut op = answer("q-2", 4, "Nobody is available.");
        op["state"] = json!("deferred");
        op["answer"] = json!("Check insurance later.");
        apply(&mut live, op);
    }
    action(&mut live, &a, AID);
    defer(&mut live, "q-1");
    park(&mut live, &a);
    (live, a)
}

#[test]
fn separate_additions_after_an_answer_survive_the_delta() {
    for sibling in [false, true] {
        for combined in [false, true] {
            let (mut live, a) = parked(sibling);
            let mut answer = settle(&a);
            if combined {
                answer["text"] = json!("Helen is covering.");
            }
            let fact = json!({"id":a,"turn_id":5,"quote":RESULT,"kind":"observation","text":"Helen confirmed attendance."});
            let action = json!({"id":a,"turn_id":6,"quote":"Policy renewed.","kind":"action","text":"Send Helen the policy."});
            delta(&mut live, json!([answer, fact, action]), false);
            reload_and_export(&mut live);
            let topic = live.topic(&a);
            assert_eq!(topic.questions[0].known, RESULT);
            assert_eq!(matches!(topic.status, TopicStatus::Deferred), sibling);
            for text in [AID, "Helen confirmed attendance.", "Send Helen the policy."] {
                assert!(
                    topic.related.iter().any(|h| h.text == text),
                    "{sibling} {combined} {text}"
                );
            }
            assert_eq!(
                topic.related.iter().any(|h| h.text == "Helen is covering."),
                combined
            );
        }
    }
}

#[test]
fn unrelated_additions_need_an_accepted_answer_in_this_delta() {
    let (mut live, a) = parked(true);
    let fact = json!({"id":a,"turn_id":6,"quote":"Policy renewed.","kind":"action","text":"Send the policy."});
    let mut invalid = settle(&a);
    invalid["quote"] = json!("Never said");
    delta(&mut live, json!([invalid, fact]), false);
    assert_eq!(live.topic(&a).questions[0].state, AnswerState::Deferred);
    delta(&mut live, json!([settle(&a)]), false);
    delta(&mut live, json!([fact]), false);
    assert!(!live.topic(&a).related.iter().any(|h| h.turn_id == 6));
}

fn finish(live: &mut Live, a: &str, accept: bool) {
    park(live, a);
    reload_and_export(live);
    apply(live, answer("q-1", 5, RESULT));
    replace(live, a, AID, accept);
}

fn update_action(live: &mut Live, a: &str, quote: &str) {
    apply(
        live,
        json!({"op":"add_fact","topic_id":a,"kind":"action","turn_id":3,
        "quote":quote,"text":AID,"deadline":"Friday","replaces_entry_id":entry(live,a,AID)}),
    );
}

#[test]
fn repeating_the_same_deferral_keeps_its_action() {
    let (mut live, a, _) = fixture();
    action(&mut live, &a, AID);
    defer(&mut live, "q-1");
    defer(&mut live, "q-1");
    finish(&mut live, &a, true);
}

#[test]
fn duplicate_actions_and_deadlines_keep_candidates_and_links() {
    for pending in [false, true] {
        for duplicate in [true, false] {
            let (mut live, a, _) = fixture();
            action(&mut live, &a, AID);
            if !pending {
                defer(&mut live, "q-1");
            }
            if duplicate {
                action(&mut live, &a, AID);
            } else {
                update_action(&mut live, &a, PARK);
            }
            if pending {
                defer(&mut live, "q-1");
            }
            finish(&mut live, &a, true);
        }
    }
}

#[test]
fn deadline_edit_after_the_answer_does_not_make_its_own_history_ambiguous() {
    let (mut live, a, _) = fixture();
    action(&mut live, &a, AID);
    defer(&mut live, "q-1");
    apply(&mut live, answer("q-1", 5, RESULT));
    update_action(&mut live, &a, PARK);
    park(&mut live, &a);
    reload_and_export(&mut live);
    assert!(
        live.topic(&a)
            .related
            .iter()
            .any(|h| h.deadline == "Friday")
    );
    replace(&mut live, &a, AID, true);
}

#[test]
fn verified_reanchors_keep_candidates_and_links() {
    for pending in [false, true] {
        let (mut live, a, _) = fixture();
        action(&mut live, &a, AID);
        if !pending {
            defer(&mut live, "q-1");
        }
        live.rows[2].edit_wording("Let me check again.".into());
        let id = entry(&live, &a, AID);
        apply(
            &mut live,
            json!({"op":"revise_source","topic_id":a,"entry_id":id,
            "turn_id":3,"quote":"Let me check","reanchor":true}),
        );
        if pending {
            let mut op = answer("q-1", 3, "Let me check");
            op["state"] = json!("deferred");
            apply(&mut live, op);
        }
        finish(&mut live, &a, true);
    }
}

#[test]
fn replaced_evidence_and_shared_quotes_revoke_the_link() {
    for mode in ["changed", "shared", "deferral", "retract", "kind"] {
        let (mut live, a, _) = fixture();
        action(&mut live, &a, AID);
        defer(&mut live, "q-1");
        let id = entry(&live, &a, AID);
        match mode {
            "changed" => update_action(&mut live, &a, "Let me check"),
            "shared" => action(&mut live, &a, OTHER),
            "deferral" => {
                let mut op = answer("q-1", 4, "Nobody is available.");
                op["state"] = json!("deferred");
                apply(&mut live, op);
            }
            "retract" => {
                live.rows[2].edit_wording("Let me check again.".into());
                apply(
                    &mut live,
                    json!({"op":"revise_source","topic_id":a,"entry_id":id,
                    "turn_id":3,"quote":"Let me check","retract":true}),
                );
            }
            "kind" => {
                apply(
                    &mut live,
                    json!({"op":"add_fact","topic_id":a,"text":AID,
                "kind":"observation","turn_id":3,"quote":PARK,"replaces_entry_id":id}),
                );
            }
            _ => unreachable!(),
        }
        reload_and_export(&mut live);
        assert!(live.topic(&a).questions[0].follow_up.is_none(), "{mode}");
        if mode != "retract" {
            finish(&mut live, &a, false);
        }
    }
}

fn folded(source: bool) -> (Live, String, String) {
    let (mut live, a, b) = fixture();
    action(&mut live, &a, AID);
    defer(&mut live, "q-1");
    park(&mut live, &a);
    action(&mut live, &b, AID);
    park(&mut live, &b);
    if source {
        merge_topics(&mut live, &a, &b);
    } else {
        merge_topics(&mut live, &b, &a);
    }
    (live, a, b)
}

fn undo(live: &mut Live, reconcile: bool) {
    if reconcile {
        reload_and_export(live);
        conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
        reload_and_export(live);
    }
    merge::undo(&mut live.topics).unwrap();
    reload_and_export(live);
}

fn folded_round_trip(source: bool) {
    for reconcile in [true, false] {
        for answered in [false, true] {
            let (mut live, a, b) = folded(source);
            let merged = if source { &b } else { &a };
            if answered {
                apply(&mut live, answer("q-1", 5, RESULT));
                replace(&mut live, merged, AID, false);
            }
            undo(&mut live, reconcile);
            if !answered {
                apply(&mut live, answer("q-1", 5, RESULT));
            }
            replace(&mut live, &a, AID, true);
            assert!(live.topic(&b).related.iter().any(|h| h.text == AID));
        }
    }
}
#[test]
fn undo_restores_the_destination_follow_up() {
    folded_round_trip(false);
}
#[test]
fn undo_restores_the_source_follow_up() {
    folded_round_trip(true);
}

#[test]
fn nested_undo_keeps_the_first_fold_ambiguous_until_both_actions_separate() {
    let (mut live, a, b) = folded(false);
    let c = apply(&mut live, json!({"op":"create_topic","title":"Safety"}));
    let c = c["topic_id"].as_str().unwrap();
    action(&mut live, c, AID);
    merge_topics(&mut live, c, &a);
    apply(&mut live, answer("q-1", 5, RESULT));
    undo(&mut live, true);
    replace(&mut live, &a, AID, false);
    undo(&mut live, true);
    replace(&mut live, &a, AID, true);
    for other in [&b[..], c] {
        assert!(live.topic(other).related.iter().any(|h| h.text == AID));
    }
}

#[test]
fn folded_follow_up_cannot_be_consumed_on_an_open_or_covered_destination() {
    for status in ["open", "covered"] {
        let (mut live, a, b) = fixture();
        action(&mut live, &a, AID);
        defer(&mut live, "q-1");
        park(&mut live, &a);
        action(&mut live, &b, AID);
        if status == "covered" {
            apply(
                &mut live,
                json!({"op":"update_topic","topic_id":b,"status":status}),
            );
        }
        merge_topics(&mut live, &a, &b);
        apply(&mut live, answer("q-1", 5, RESULT));
        replace(&mut live, &b, AID, false);
        undo(&mut live, true);
        replace(&mut live, &a, AID, true);
    }
}

#[test]
fn folded_undo_does_not_restore_lost_or_withdrawn_evidence() {
    for source in [true, false] {
        for lost in ["mute", "withdraw", "manual", "changed"] {
            let (mut live, a, b) = folded(source);
            let merged = if source { &b } else { &a };
            match lost {
                "mute" => mute(&mut live, 2),
                "withdraw" => {
                    apply(
                        &mut live,
                        json!({"op":"update_question","question_id":"q-1","state":"open"}),
                    );
                }
                "manual" => {
                    let topic = &mut live.topics.topics[0];
                    topic.fields.insert("manual".into(), json!(true));
                    let before = json!(topic);
                    assert_ne!(
                        statuses(&live.board(json!([answer("q-1", 5, RESULT)]))),
                        ["ok"]
                    );
                    assert_eq!(json!(live.topic(merged)), before);
                }
                "changed" => {
                    apply(
                        &mut live,
                        json!({"op":"update_topic","topic_id":merged,"status":"open"}),
                    );
                    update_action(&mut live, merged, "Let me check");
                }
                _ => unreachable!(),
            }
            undo(&mut live, true);
            if lost != "manual" {
                assert!(
                    live.topic(&a).questions[0].follow_up.is_none(),
                    "{source} {lost}"
                );
            } else {
                assert_eq!(live.topic(merged).fields["manual"], true);
            }
        }
    }
}
