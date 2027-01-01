use super::*;

mod revocation;
mod round_trip;

fn owners(same: bool, source_first: bool) -> (Live, String, String) {
    let (mut live, a, b) = fixture();
    if same {
        ask(&mut live, &b, "Who is covering?", "cover", 1);
    } else {
        ask(&mut live, &b, "Insured?", "insurance", 2);
    }
    for (topic, q) in [(&a, "q-1"), (&b, "q-2")] {
        action(&mut live, topic, AID);
        defer(&mut live, q);
        park(&mut live, topic);
    }
    let (from, to) = if source_first { (a, b) } else { (b, a) };
    merge_topics(&mut live, &from, &to);
    (live, from, to)
}

fn check_owner(live: &mut Live, id: &str) {
    let topic = live.topic(id);
    let q = &topic.questions[0];
    assert_eq!(
        q.follow_up,
        Some(format!("{id}/{}", entry(live, id, AID))),
        "{id}"
    );
    if q.state == AnswerState::Deferred {
        let op = answer(&q.question_id, 5, RESULT);
        apply(live, op);
    }
    park(live, id);
    replace(live, id, AID, true);
}

fn folded_metadata(deadline: bool) {
    for source in [true, false] {
        let (mut live, a, b) = folded(source);
        let id = if source { &b } else { &a };
        apply(&mut live, answer("q-1", 5, RESULT));
        apply(
            &mut live,
            json!({"op":"update_topic","topic_id":id,"status":"open"}),
        );
        if deadline {
            update_action(&mut live, id, PARK);
        } else {
            action(&mut live, id, AID);
        }
        let task = live
            .topic(id)
            .related
            .iter()
            .find(|h| h.text == AID)
            .unwrap();
        assert_eq!(task.turn_id, 3);
        assert_eq!(task.quote, PARK);
        assert_eq!(task.deadline, if deadline { "Friday" } else { "" });
        assert_eq!(task.folded_tasks.len(), 1);
        let before = json!(task);
        replace(&mut live, id, AID, false);
        assert!(live.topic(id).related.iter().any(|h| json!(h) == before));
        undo(&mut live, true);
        check_owner(&mut live, &a);
        assert!(live.topic(&b).related.iter().any(|h| h.text == AID));
    }
}

#[test]
fn folded_deadline_edit_alone_preserves_the_original_action() {
    folded_metadata(true);
}

#[test]
fn folded_duplicate_alone_preserves_the_original_action() {
    folded_metadata(false);
}

#[test]
fn two_independent_owners_keep_their_links_during_harmless_updates() {
    for direction in [true, false] {
        for edit in ["deadline", "duplicate", "repeat"] {
            for early in [false, true] {
                let (mut live, from, to) = owners(false, direction);
                apply(
                    &mut live,
                    json!({"op":"update_topic","topic_id":to,"status":"open"}),
                );
                if early {
                    apply(&mut live, answer("q-1", 5, RESULT));
                }
                match edit {
                    "deadline" => update_action(&mut live, &to, PARK),
                    "duplicate" => action(&mut live, &to, AID),
                    _ => defer(&mut live, "q-2"),
                }
                assert!(
                    live.topic(&to)
                        .questions
                        .iter()
                        .all(|q| q.follow_up.is_some()),
                    "{direction} {edit} {early}"
                );
                undo(&mut live, true);
                let untouched = json!(live.topic(&to));
                check_owner(&mut live, &from);
                assert_eq!(json!(live.topic(&to)), untouched);
                check_owner(&mut live, &to);
            }
        }
    }
}

#[test]
fn metadata_after_both_answers_retains_both_independent_histories() {
    for direction in [true, false] {
        let (mut live, from, to) = owners(false, direction);
        apply(&mut live, answer("q-1", 5, RESULT));
        apply(&mut live, answer("q-2", 5, RESULT));
        apply(
            &mut live,
            json!({"op":"update_topic","topic_id":to,"status":"open"}),
        );
        update_action(&mut live, &to, PARK);
        replace(&mut live, &to, AID, false);
        undo(&mut live, true);
        check_owner(&mut live, &from);
        check_owner(&mut live, &to);
    }
}

#[test]
fn undo_maps_one_combined_answer_to_each_original_task() {
    for direction in [true, false] {
        let (mut live, from, to) = owners(true, direction);
        assert_eq!(live.topic(&to).questions.len(), 1);
        apply(&mut live, answer("q-1", 5, RESULT));
        replace(&mut live, &to, AID, false);
        undo(&mut live, true);
        for id in [&from, &to] {
            assert_eq!(live.topic(id).questions[0].known, RESULT);
            check_owner(&mut live, id);
        }
    }
}

#[test]
fn adopted_deferral_returns_only_to_its_original_owner() {
    let (mut live, a, b) = fixture();
    ask(&mut live, &b, "Who is covering?", "cover", 1);
    action(&mut live, &a, AID);
    action(&mut live, &b, AID);
    defer(&mut live, "q-1");
    park(&mut live, &a);
    merge_topics(&mut live, &a, &b);
    park(&mut live, &b);
    apply(&mut live, answer("q-2", 5, RESULT));
    undo(&mut live, true);
    check_owner(&mut live, &a);
    assert!(live.topic(&b).questions[0].follow_up.is_none());
    replace(&mut live, &b, AID, false);
}

#[test]
fn combined_undo_cannot_revive_invalidated_ownership() {
    for direction in [true, false] {
        for lost in ["withdraw", "mute", "changed", "unrelated"] {
            let (mut live, from, to) = owners(true, direction);
            apply(
                &mut live,
                json!({"op":"update_topic","topic_id":to,"status":"open"}),
            );
            match lost {
                "withdraw" => {
                    apply(
                        &mut live,
                        json!({"op":"update_question","question_id":"q-1","state":"open"}),
                    );
                }
                "mute" => mute(&mut live, 2),
                "changed" => update_action(&mut live, &to, "Let me check"),
                _ => {
                    let other = ask(&mut live, &to, "Who will file?", "file", 2);
                    defer(&mut live, &other);
                }
            }
            undo(&mut live, true);
            for id in [&from, &to] {
                assert!(
                    live.topic(id)
                        .questions
                        .iter()
                        .all(|q| q.follow_up.is_none()),
                    "{id} {lost}"
                );
            }
        }
    }
}

#[test]
fn nested_combined_questions_restore_each_original_owner() {
    let (mut live, a, b) = owners(true, true);
    let c = apply(&mut live, json!({"op":"create_topic","title":"Safety"}));
    let c = c["topic_id"].as_str().unwrap();
    ask(&mut live, c, "Who is covering?", "cover", 1);
    action(&mut live, c, AID);
    defer(&mut live, "q-3");
    park(&mut live, c);
    merge_topics(&mut live, &b, c);
    apply(&mut live, answer("q-3", 5, RESULT));
    undo(&mut live, true);
    replace(&mut live, &b, AID, false);
    undo(&mut live, true);
    for id in [&a[..], &b[..], c] {
        check_owner(&mut live, id);
    }
}

#[test]
fn undo_restores_the_independent_unlinked_task_in_the_split_topic() {
    for source in [true, false] {
        let (mut live, a, b) = folded(source);
        let merged = if source { &b } else { &a };
        apply(
            &mut live,
            json!({"op":"update_topic","topic_id":merged,"status":"open"}),
        );
        live.fact(merged, 2, "Insured?", OTHER);
        let ids = json!(["q-1", entry(&live, merged, AID)]);
        let result = apply(
            &mut live,
            json!({"op":"split_topic","source_topic_id":merged,"new_title":"Health","move_entry_ids":ids}),
        );
        let id = result["topic_id"].as_str().unwrap();
        park(&mut live, id);
        apply(&mut live, answer("q-1", 5, RESULT));
        replace(&mut live, id, AID, false);
        undo(&mut live, true);
        // The unlinked counterpart is an independently authored commitment.
        replace(&mut live, id, AID, false);
        assert_eq!(tasks::context(&live.topics).len(), 2);
    }
}

#[test]
fn split_with_two_independent_questions_restores_both_task_identities() {
    for direction in [true, false] {
        let (mut live, _, to) = owners(false, direction);
        apply(
            &mut live,
            json!({"op":"update_topic","topic_id":to,"status":"open"}),
        );
        live.fact(&to, 2, "Insured?", OTHER);
        let ids = json!(["q-1", "q-2", entry(&live, &to, AID)]);
        let result = apply(
            &mut live,
            json!({"op":"split_topic","source_topic_id":to,"new_title":"Health","move_entry_ids":ids}),
        );
        let id = result["topic_id"].as_str().unwrap();
        park(&mut live, id);
        undo(&mut live, true);
        let links = live
            .topic(id)
            .questions
            .iter()
            .filter_map(|q| q.follow_up.as_deref())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(links.len(), 2);
        assert_eq!(tasks::context(&live.topics).len(), 2);
        assert!(
            live.topic(id)
                .related
                .iter()
                .all(|h| h.folded_tasks.is_empty())
        );
        apply(&mut live, answer("q-1", 5, RESULT));
        replace(&mut live, id, AID, false);
        apply(&mut live, answer("q-2", 5, RESULT));
        replace(&mut live, id, AID, false);
    }
}

fn batch(a: &str, answer: Value, first: bool) -> Value {
    let fact = json!({"id":a,"kind":"observation","turn_id":5,"quote":RESULT,"text":"Helen is available."});
    let action = json!({"id":a,"kind":"action","turn_id":6,"quote":"Policy renewed.","text":"Send the policy."});
    if first {
        json!([action, fact, answer])
    } else {
        json!([answer, action, fact])
    }
}

#[test]
fn additions_can_precede_or_follow_an_accepted_answer() {
    for sibling in [true, false] {
        for first in [true, false] {
            let (mut live, a) = parked(sibling);
            let mut answer = settle(&a);
            answer["text"] = json!("Cover confirmed.");
            delta(&mut live, batch(&a, answer, first), false);
            reload_and_export(&mut live);
            let t = live.topic(&a);
            assert_eq!(t.questions[0].known, RESULT);
            assert_eq!(matches!(t.status, TopicStatus::Deferred), sibling);
            for text in [
                AID,
                "Send the policy.",
                "Helen is available.",
                "Cover confirmed.",
            ] {
                assert_eq!(
                    t.related.iter().filter(|h| h.text == text).count(),
                    1,
                    "{text}"
                );
            }
        }
    }
}

#[test]
fn rejected_answers_cannot_admit_pending_entries_or_foreign_targets() {
    for first in [true, false] {
        for mode in ["invalid", "older", "manual", "other"] {
            let (mut live, a) = parked(false);
            let mut answer = settle(&a);
            match mode {
                "invalid" => answer["quote"] = json!("Not said"),
                "older" => {
                    answer["turn_id"] = json!(2);
                    answer["quote"] = json!("Insured?");
                }
                "manual" => {
                    live.topics.topics[0]
                        .fields
                        .insert("manual".into(), json!(true));
                }
                _ => answer["id"] = json!("item-2"),
            }
            let before = json!(live.topic(&a));
            delta(&mut live, batch(&a, answer, first), false);
            assert_eq!(json!(live.topic(&a)), before, "{mode}");
        }
    }
}

#[test]
fn an_early_replacement_cannot_be_retried_as_an_addition() {
    let (mut live, a, _) = fixture();
    action(&mut live, &a, AID);
    let foreign = live.fact(&a, 2, "Insured?", OTHER);
    defer(&mut live, "q-1");
    park(&mut live, &a);
    let mut changes = batch(&a, settle(&a), true);
    changes[0]["replaces_id"] = json!(foreign);
    delta(&mut live, changes, false);
    assert_eq!(live.topic(&a).questions[0].known, RESULT);
    assert_eq!(entry(&live, &a, OTHER), foreign);
    assert!(!live.topic(&a).related.iter().any(|h| h.turn_id == 6));
}
