use super::*;

mod lifecycle;

const PARK: &str = "Let me check both.";
const RESULT: &str = "Helen confirmed.";
const AID: &str = "Arrange cover.";
const OTHER: &str = "Confirm insurance.";

fn fixture() -> (Live, String, String) {
    let mut live = aligned(&[
        "Who is covering? Insured?",
        "Insured?",
        "Let me check both.",
        "Nobody is available.",
        "Helen confirmed.",
        "Policy renewed.",
    ]);
    let [a, b] = topics(&mut live);
    ask(&mut live, &a, "Who is covering?", "cover", 1);
    (live, a, b)
}
fn defer(live: &mut Live, id: &str) {
    let mut op = answer(id, 3, PARK);
    op["state"] = json!("deferred");
    apply(live, op);
}
fn park(live: &mut Live, id: &str) {
    apply(
        live,
        json!({"op":"update_topic","topic_id":id,"status":"deferred"}),
    );
}
fn action(live: &mut Live, id: &str, text: &str) {
    apply(
        live,
        json!({"op":"add_fact","topic_id":id,"kind":"action","turn_id":3,"quote":PARK,"text":text}),
    );
}
fn entry(live: &Live, id: &str, text: &str) -> String {
    live.topic(id)
        .related
        .iter()
        .find(|h| h.text == text)
        .unwrap()
        .entry_id
        .clone()
}
fn replace(live: &mut Live, id: &str, text: &str, accept: bool) {
    let key = entry(live, id, text);
    let before = json!(live.topic(id));
    let out = live.board(
        json!([{"op":"add_fact","topic_id":id,"kind":"observation","turn_id":5,
        "quote":RESULT,"text":"First aider confirmed.","replaces_entry_id":key}]),
    );
    if accept {
        assert_eq!(out["results"][0]["entry_id"], key, "{out}");
    } else {
        assert_eq!(out["results"][0]["code"], "not_accepted", "{out}");
        assert_eq!(json!(live.topic(id)), before);
    }
    assert!(live.topic(id).questions.iter().any(|q| q.known == RESULT));
}
fn pair() -> (Live, String, String) {
    let (mut live, a, b) = fixture();
    ask(&mut live, &a, "Insured?", "insurance", 2);
    defer(&mut live, "q-1");
    action(&mut live, &a, OTHER);
    defer(&mut live, "q-2");
    park(&mut live, &a);
    (live, a, b)
}
#[test]
fn shared_question_citation_is_ambiguous_even_after_both_answers() {
    let (mut live, a, _) = pair();
    apply(&mut live, answer("q-1", 5, RESULT));
    replace(&mut live, &a, OTHER, false);
    apply(&mut live, answer("q-2", 6, "Policy renewed."));
    reload_and_export(&mut live);
    replace(&mut live, &a, OTHER, false);
}

fn delta(live: &mut Live, changes: Value, verified: bool) {
    let mut rows = turns(&live.transcript, &live.rows, 0);
    if verified {
        rows[4]["audio_verified"] = json!(true);
    }
    let before = live.topics.topics.clone();
    conversation::merge(
        &mut live.topics,
        &before,
        &rows,
        0..rows.len(),
        &json!({"changes":changes}),
        Some(""),
    )
    .unwrap();
}

fn settle(a: &str) -> Value {
    json!({"id":a,"intent":"cover","kind":"observation","state":"answered","known":RESULT,
        "gaps":[],"turn_id":5,"quote":RESULT})
}

fn duplicate_observations(change: Value) -> (Live, String) {
    let (mut live, a, b) = fixture();
    live.fact(&a, 2, "Insured?", OTHER);
    live.fact(&b, 4, "Nobody is available.", OTHER);
    merge_topics(&mut live, &a, &b);
    assert_eq!(
        live.topic(&b)
            .related
            .iter()
            .filter(|h| h.text == OTHER)
            .count(),
        2
    );
    let mut fact =
        json!({"id":b,"turn_id":6,"quote":"Policy renewed.","text":OTHER,"kind":"observation"});
    fact.as_object_mut()
        .unwrap()
        .extend(change.as_object().unwrap().clone());
    delta(&mut live, json!([fact]), false);
    reload_and_export(&mut live);
    (live, b)
}

#[test]
fn merged_duplicate_observations_allow_text_replacement() {
    let (live, b) =
        duplicate_observations(json!({"text":"Insurance is renewed.","replaces":OTHER}));
    assert!(
        live.topic(&b)
            .related
            .iter()
            .any(|h| h.turn_id == 6 && h.text == "Insurance is renewed.")
    );
}

#[test]
fn merged_duplicate_observations_refresh_one_citation() {
    let (live, b) = duplicate_observations(json!({}));
    let rows = &live.topic(&b).related;
    assert_eq!(rows.iter().filter(|h| h.text == OTHER).count(), 2);
    assert!(rows.iter().any(|h| h.turn_id == 6 && h.text == OTHER));
}

#[test]
fn merged_duplicate_observations_allow_a_named_action() {
    let (live, b) = duplicate_observations(json!({"kind":"action","owner":"Helen"}));
    assert!(live.topic(&b).related.iter().any(|h| h.turn_id == 6
        && h.kind == crate::store::Kind::Action
        && h.text == OTHER
        && h.owner == "Helen"));
}

#[test]
fn combined_and_separate_changes_preserve_foreign_entries() {
    for separate in [false, true] {
        for target in ["owned", "different", "ambiguous"] {
            for legacy in [false, true] {
                let (mut live, a, b) = fixture();
                action(&mut live, &a, AID);
                defer(&mut live, "q-1");
                park(&mut live, &a);
                if target == "ambiguous" {
                    action(&mut live, &b, OTHER);
                } else {
                    live.fact(&b, 2, "Insured?", OTHER);
                }
                merge_topics(&mut live, &b, &a);
                let text = if target == "owned" { AID } else { OTHER };
                let id = entry(&live, &a, text);
                let mut fact = if separate {
                    json!({"id":a,"kind":"observation","turn_id":5,"quote":RESULT})
                } else {
                    settle(&a)
                };
                fact["text"] = json!("First aider confirmed.");
                if legacy {
                    fact["replaces"] = json!(text);
                } else {
                    fact["replaces_id"] = json!(id);
                }
                let changes = if separate {
                    json!([settle(&a), fact])
                } else {
                    json!([fact])
                };
                delta(&mut live, changes, false);
                let item = live.topic(&a);
                assert_eq!(item.questions[0].known, RESULT);
                let current = item.related.iter().find(|h| h.entry_id == id).unwrap();
                assert_eq!(
                    current.text,
                    if target == "owned" {
                        "First aider confirmed."
                    } else {
                        text
                    },
                    "{separate} {target} {legacy}"
                );
                assert_eq!(item.related.len(), 3);
            }
        }
    }
}

#[test]
fn deferred_question_accepts_later_and_verified_corrections() {
    let (mut live, a, _) = fixture();
    defer(&mut live, "q-1");
    park(&mut live, &a);
    let mut negative = answer("q-1", 4, "Nobody is available.");
    negative["state"] = json!("negative");
    apply(&mut live, negative.clone());
    apply(&mut live, answer("q-1", 5, RESULT));
    assert_eq!(statuses(&live.board(json!([negative]))), ["invalid"]);
    let mut correction = settle(&a);
    correction["known"] = json!("Helen is available.");
    delta(&mut live, json!([correction]), false);
    assert_eq!(live.topic(&a).questions[0].known, RESULT);
    delta(&mut live, json!([correction]), true);
    assert_eq!(live.topic(&a).questions[0].known, "Helen is available.");
}

#[test]
fn follow_up_added_after_merge_belongs_to_the_moved_question() {
    for existing in [false, true] {
        let (mut live, a, b) = fixture();
        if existing {
            action(&mut live, &b, OTHER);
        }
        merge_topics(&mut live, &a, &b);
        defer(&mut live, "q-1");
        if !existing {
            action(&mut live, &b, AID);
        }
        park(&mut live, &b);
        reload_and_export(&mut live);
        apply(&mut live, answer("q-1", 5, RESULT));
        replace(&mut live, &b, if existing { OTHER } else { AID }, !existing);
        merge::undo(&mut live.topics).unwrap();
        reload_and_export(&mut live);
        assert_eq!(live.topic(&a).questions[0].known, RESULT);
        assert_eq!(
            live.topic(&b).related[0].text,
            if existing {
                OTHER
            } else {
                "First aider confirmed."
            }
        );
    }
}

#[test]
fn folded_deferral_cannot_adopt_the_destination_action() {
    let (mut live, a, b) = fixture();
    defer(&mut live, "q-1");
    ask(&mut live, &b, "Who is covering?", "cover", 1);
    action(&mut live, &b, OTHER);
    merge_topics(&mut live, &a, &b);
    park(&mut live, &b);
    apply(&mut live, answer("q-1", 5, RESULT));
    replace(&mut live, &b, OTHER, false);
}

#[test]
fn split_does_not_make_an_unrelated_action_eligible() {
    for both in [false, true] {
        let (mut live, a, b) = fixture();
        if both {
            action(&mut live, &a, AID);
        }
        defer(&mut live, "q-1");
        action(&mut live, &b, OTHER);
        live.fact(&b, 2, "Insured?", "Ask the insurer.");
        merge_topics(&mut live, &b, &a);
        let ids = if both {
            json!([entry(&live, &a, AID)])
        } else {
            json!(["q-1", entry(&live, &a, OTHER)])
        };
        let split = apply(
            &mut live,
            json!({"op":"split_topic","source_topic_id":a,"new_title":"Other","move_entry_ids":ids}),
        );
        let id = if both {
            a.as_str()
        } else {
            split["topic_id"].as_str().unwrap()
        };
        park(&mut live, id);
        reload_and_export(&mut live);
        apply(&mut live, answer("q-1", 5, RESULT));
        replace(&mut live, id, OTHER, false);
    }
}

#[test]
fn automatic_coverage_waits_for_the_last_deferred_sibling() {
    let (mut live, a, _) = pair();
    delta(&mut live, json!([settle(&a)]), false);
    assert_eq!(live.topic(&a).questions[0].known, RESULT);
    assert!(matches!(live.topic(&a).status, TopicStatus::Deferred));
    delta(
        &mut live,
        json!([{"id":a,"intent":"insurance","kind":"observation","state":"answered",
        "known":"Policy renewed.","turn_id":6,"quote":"Policy renewed."}]),
        false,
    );
    assert!(matches!(live.topic(&a).status, TopicStatus::Covered));
}

#[test]
fn explicit_coverage_can_settle_a_topic_with_a_deferred_sibling() {
    let (mut live, a, b) = pair();
    live.topics
        .topics
        .iter_mut()
        .find(|t| topic_key(t) == b)
        .unwrap()
        .fields
        .insert("manual".into(), json!(true));
    let before = json!(live.topic(&b));
    apply(&mut live, answer("q-1", 5, RESULT));
    apply(
        &mut live,
        json!({"op":"update_topic","topic_id":a,"status":"covered"}),
    );
    assert!(matches!(live.topic(&a).status, TopicStatus::Covered));
    assert_eq!(live.topic(&a).questions[1].state, AnswerState::Deferred);
    assert_eq!(json!(live.topic(&b)), before);
}

#[test]
fn merged_then_split_question_keeps_its_own_follow_up() {
    let (mut live, a, b) = fixture();
    merge_topics(&mut live, &a, &b);
    action(&mut live, &b, AID);
    reload_and_export(&mut live);
    defer(&mut live, "q-1");
    live.fact(&b, 2, "Insured?", "Check policy.");
    let ids = json!(["q-1", entry(&live, &b, AID)]);
    let split = apply(
        &mut live,
        json!({"op":"split_topic","source_topic_id":b,"new_title":"Health","move_entry_ids":ids}),
    );
    let id = split["topic_id"].as_str().unwrap();
    park(&mut live, id);
    merge::undo(&mut live.topics).unwrap();
    reload_and_export(&mut live);
    apply(&mut live, answer("q-1", 5, RESULT));
    replace(&mut live, id, AID, true);
}

#[test]
fn implicit_text_match_cannot_overwrite_an_unrelated_fact() {
    let (mut live, a, _) = fixture();
    live.fact(&a, 2, "Insured?", OTHER);
    defer(&mut live, "q-1");
    park(&mut live, &a);
    let mut op = settle(&a);
    op["text"] = json!(OTHER);
    delta(&mut live, json!([op]), false);
    let item = live.topic(&a);
    assert_eq!(item.questions[0].known, RESULT);
    assert_eq!(
        item.related
            .iter()
            .find(|h| h.text == OTHER)
            .unwrap()
            .turn_id,
        2
    );
}

#[test]
fn same_turn_questions_keep_distinct_intents() {
    let (mut live, a, _) = fixture();
    let sibling = ask(&mut live, &a, "Insured?", "insurance", 1);
    assert_ne!(sibling, "q-1");
    action(&mut live, &a, AID);
    defer(&mut live, "q-1");
    apply(&mut live, answer(&sibling, 6, "Policy renewed."));
    park(&mut live, &a);
    apply(&mut live, answer("q-1", 5, RESULT));
    replace(&mut live, &a, AID, true);
    assert_eq!(
        live.topic(&a)
            .questions
            .iter()
            .find(|q| q.question_id == sibling)
            .unwrap()
            .known,
        "Policy renewed."
    );
}

fn mute(live: &mut Live, index: usize) {
    let mut lines = live
        .transcript
        .lines()
        .map(String::from)
        .collect::<Vec<_>>();
    lines[index] = lines[index].replace("Ada", crate::live::MUTED);
    live.transcript = lines.join("\n");
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
}

#[test]
fn invalidating_action_or_answer_prunes_only_the_lost_evidence_through_undo() {
    for lost in ["withdraw", "answer", "action"] {
        let (mut live, a, b) = fixture();
        action(&mut live, &a, AID);
        defer(&mut live, "q-1");
        park(&mut live, &a);
        apply(&mut live, answer("q-1", 5, RESULT));
        merge_topics(&mut live, &a, &b);
        reload_and_export(&mut live);
        assert!(json!(live.topic(&b).questions[0])["follow_up"].is_string());
        match lost {
            "withdraw" => {
                apply(
                    &mut live,
                    json!({"op":"update_question","question_id":"q-1","state":"open"}),
                );
            }
            "answer" => mute(&mut live, 4),
            _ => mute(&mut live, 2),
        }
        for id in [&b, &a] {
            if id == &a {
                merge::undo(&mut live.topics).unwrap();
            }
            reload_and_export(&mut live);
            let item = live.topic(id);
            let q = &item.questions[0];
            assert!(json!(q)["follow_up"].is_null(), "{lost} {id}");
            assert_eq!(q.answer.is_some(), lost == "action", "{lost} {id}");
            assert_eq!(item.related.iter().any(|h| h.text == AID), lost != "action");
            if lost == "action" {
                assert_eq!(q.known, RESULT);
            }
        }
    }
}

#[test]
fn muted_unpaired_action_cannot_return_as_a_candidate_after_undo() {
    let (mut live, a, b) = fixture();
    action(&mut live, &a, AID);
    assert!(
        live.topic(&a)
            .fields
            .contains_key("pending_deferral_actions")
    );
    merge_topics(&mut live, &a, &b);
    mute(&mut live, 2);
    merge::undo(&mut live.topics).unwrap();
    reload_and_export(&mut live);
    assert!(
        !live
            .topic(&a)
            .fields
            .contains_key("pending_deferral_actions")
    );
    assert!(!live.topic(&a).related.iter().any(|h| h.text == AID));
}

#[test]
fn folded_action_with_two_owners_cannot_be_replaced() {
    let (mut live, a, b) = fixture();
    action(&mut live, &a, AID);
    defer(&mut live, "q-1");
    park(&mut live, &a);
    action(&mut live, &b, AID);
    merge_topics(&mut live, &b, &a);
    apply(&mut live, answer("q-1", 5, RESULT));
    replace(&mut live, &a, AID, false);
    merge::undo(&mut live.topics).unwrap();
    assert!(live.topic(&b).related.iter().any(|h| h.text == AID));
}
