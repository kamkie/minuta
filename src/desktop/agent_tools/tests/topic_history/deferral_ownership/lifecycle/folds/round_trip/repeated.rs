use super::*;
use crate::store::Kind;

fn split(ruth_first: bool, linked: bool) -> (Live, String, String, String) {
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
    let (from, to) = if ruth_first { (&b, &a) } else { (&a, &b) };
    merge_topics(&mut live, from, to);
    apply(
        &mut live,
        json!({"op":"update_topic","topic_id":to,"status":"open"}),
    );
    live.fact(to, 2, "Insured?", OTHER);
    let keys = json!(["q-1", entry(&live, to, AID)]);
    let result = apply(
        &mut live,
        json!({"op":"split_topic","source_topic_id":to,
        "new_title":"Health","move_entry_ids":keys}),
    );
    undo(&mut live, true);
    (live, a, b, result["topic_id"].as_str().unwrap().into())
}

fn commitments(live: &Live) -> Vec<Value> {
    let mut tasks = vec![];
    for t in &live.topics.topics {
        for (i, h) in t.related.iter().enumerate().filter(|(_, h)| h.text == AID) {
            let id = tasks::task_id(t, h, i);
            tasks.push(json!([
                id,
                h.owner,
                h.deadline,
                h.folded_tasks,
                h.entry_id,
                crate::desktop::board::topic_key(t)
            ]));
        }
    }
    tasks.sort_by_key(|r| r[0].to_string());
    tasks
}

fn remerge(third: bool) {
    for linked in [false, true] {
        for direction in [true, false] {
            let (mut live, a, b, s) = split(direction, linked);
            let target = if third {
                let r = apply(&mut live, json!({"op":"create_topic","title":"Third"}));
                let id = r["topic_id"].as_str().unwrap();
                due(&mut live, id, "", AID, "Ben", "Sunday");
                id.to_owned()
            } else if direction {
                a
            } else {
                b
            };
            let before = commitments(&live);
            assert_eq!(before.len(), if third { 3 } else { 2 });
            let marked = before.iter().find(|r| r[1] == "Maya").unwrap()[0]
                .as_str()
                .unwrap();
            assert!(tasks::toggle(&mut live.topics, marked));
            let (from, to) = if third && !direction {
                (&target, &s)
            } else {
                (&s, &target)
            };
            merge_topics(&mut live, from, to);
            let merged = commitments(&live);
            undo(&mut live, true);
            assert_eq!(commitments(&live), before);
            assert_eq!(merged.len(), 2);
            let done: Vec<_> = tasks::context(&live.topics)
                .into_iter()
                .filter(|h| !h["outcome"].is_null())
                .collect();
            assert_eq!(done.len(), 1);
            assert_eq!(done[0]["id"], marked);
            assert!(tasks::toggle(&mut live.topics, marked));
            reload_and_export(&mut live);
            assert!(
                tasks::context(&live.topics)
                    .iter()
                    .all(|h| h["outcome"].is_null())
            );
        }
    }
}

#[test]
fn remerging_into_either_original_topic_returns_both_tasks() {
    remerge(false);
}

#[test]
fn remerging_with_a_third_commitment_leaves_no_alias() {
    remerge(true);
}

#[test]
fn ambiguous_replacement_cannot_pick_an_owner_or_add_a_row() {
    for first in [false, true] {
        for deferred in [false, true] {
            for legacy in [true, false] {
                let (mut live, _, _, s) = split(first, false);
                if deferred {
                    park(&mut live, &s);
                }
                let before = commitments(&live);
                let mut ans = settle(&s);
                if legacy {
                    ans["text"] = json!("First aider confirmed.");
                    ans["replaces"] = json!(AID);
                } else {
                    ans["text"] = json!(AID);
                }
                let count = live.topic(&s).related.len();
                delta(&mut live, json!([ans]), false);
                reload_and_export(&mut live);
                let t = live.topic(&s);
                assert_eq!(t.questions[0].known, RESULT);
                assert_eq!(t.related.len(), count);
                assert_eq!(commitments(&live), before);
                assert!(
                    t.related
                        .iter()
                        .filter(|h| h.text == AID)
                        .all(|h| h.kind == Kind::Action && h.quote == PARK)
                );
            }
        }
    }
}

#[test]
fn identical_action_metadata_changes_only_the_requested_entry_and_receipt() {
    for first in [false, true] {
        let (mut live, _, _, s) = split(first, false);
        let before = commitments(&live);
        let ruth = before.iter().find(|h| h[1] == "Ruth").unwrap();
        let mut op = json!({"op":"add_fact","topic_id":s,"kind":"action","turn_id":3,"quote":PARK,"text":AID,"owner":"Ruth","deadline":"Tuesday"});
        let out = live.board(json!([op]));
        assert_eq!(out["results"][0]["code"], "not_accepted", "{out}");
        assert_eq!(commitments(&live), before);
        op["replaces_entry_id"] = ruth[4].clone();
        let receipt = apply(&mut live, op);
        assert_eq!(receipt["entry_id"], ruth[4]);
        reload_and_export(&mut live);
        let mut expected = before.clone();
        expected.iter_mut().find(|h| h[1] == "Ruth").unwrap()[2] = json!("Tuesday");
        assert_eq!(commitments(&live), expected);
        assert_eq!(
            live.topic(&s).questions[0].follow_up.as_deref(),
            ruth[0].as_str()
        );
    }
}

fn filing_question(live: &mut Live, a: &str) -> Value {
    live.transcript
        .push_str("\n[00:07] Ada · Who will file it?");
    live.rows.push(TranscriptTurn::new(7, "Who will file it?"));
    json!({"id":a,"kind":"question","state":"open","intent":"file","turn_id":7,"quote":"Who will file it?","text":"Who will file it?"})
}

fn reopened_addition(kind: Kind) {
    let (mut live, a) = parked(false);
    let q = filing_question(&mut live, &a);
    let mut fact = send_policy(&a);
    fact["kind"] = json!(kind);
    fact["summary"] = json!("Policy renewed.");
    fact["opportunity"] = json!({"kind":"ask","text":"Who gets the policy?","intent":"recipient"});
    delta(&mut live, json!([q, fact]), false);
    reload_and_export(&mut live);
    let t = live.topic(&a);
    assert!(matches!(t.status, TopicStatus::Open));
    assert_eq!(t.questions[0].state, AnswerState::Deferred);
    assert!(t.questions[1].pending());
    assert!(
        t.related
            .iter()
            .any(|h| h.kind == kind && h.text == "Send the policy.")
    );
    assert_eq!(t.fields["summary"], "Policy renewed.");
    assert_eq!(live.topics.memory["history"][0]["intent"], "recipient");
}

#[test]
fn reopened_question_accepts_an_action_without_an_answer() {
    reopened_addition(Kind::Action);
}

#[test]
fn reopened_question_accepts_an_observation_without_an_answer() {
    reopened_addition(Kind::Observation);
}

fn batch_orders(valid: bool, explicit_open: bool) {
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        for late in [false, true] {
            let (mut live, a) = parked(false);
            let q = filing_question(&mut live, &a);
            live.transcript
                .push_str("\n[00:08] Ada · Helen confirmed again.");
            live.rows
                .push(TranscriptTurn::new(8, "Helen confirmed again."));
            let mut action = send_policy(&a);
            if explicit_open {
                action["state"] = json!("open");
                action["intent"] = json!("send-policy");
            }
            let mut ans = settle(&a);
            if late {
                ans["turn_id"] = json!(8);
                ans["quote"] = json!("Helen confirmed again.");
            }
            if !valid {
                ans["question_turn_ids"] = json!([99]);
            }
            let changes = [action, q, ans];
            delta(&mut live, json!(order.map(|i| changes[i].clone())), false);
            reload_and_export(&mut live);
            let t = live.topic(&a);
            assert_eq!(t.questions.len(), 2);
            assert_eq!(t.questions[0].known == RESULT, valid, "{order:?} {late}");
            assert!(t.questions[1].pending());
            assert_eq!(
                t.related.iter().filter(|h| h.turn_id == 6).count(),
                usize::from(valid),
                "{order:?} {late}"
            );
        }
    }
}

#[test]
fn held_action_and_new_question_survive_all_six_orders() {
    batch_orders(true, false);
}

#[test]
fn rejected_answer_never_releases_the_held_action_in_any_order() {
    batch_orders(false, false);
}

#[test]
fn explicit_open_action_survives_all_six_accepted_orders() {
    batch_orders(true, true);
}

#[test]
fn explicit_open_action_waits_in_all_six_rejected_orders() {
    batch_orders(false, true);
}

#[test]
fn supported_reanchor_of_a_distinct_returned_action_keeps_the_source_owner() {
    for direction in [true, false] {
        for answered in [true, false] {
            let (mut live, a, b) = fixture();
            ask(&mut live, &b, "Who is covering?", "cover", 1);
            due(&mut live, &a, "q-1", AID, "Ruth", "Monday");
            alternate(&mut live, &b);
            different_defer(&mut live, "q-2");
            park(&mut live, &b);
            let (from, to, text, turn, updated, quote) = if direction {
                (&a, &b, AID, 3, "Let me check again.", "Let me check")
            } else {
                (
                    &b,
                    &a,
                    OTHER,
                    4,
                    "Nobody is available today.",
                    "Nobody is available",
                )
            };
            merge_topics(&mut live, from, to);
            if answered {
                apply(&mut live, answer("q-1", 5, RESULT));
            }
            let key = entry(&live, to, text);
            live.rows[turn - 1].edit_wording(updated.into());
            apply(
                &mut live,
                json!({"op":"revise_source","topic_id":to,"entry_id":key,"turn_id":turn,"quote":quote,"reanchor":true}),
            );
            undo(&mut live, true);
            assert_eq!(
                live.topic(from)
                    .related
                    .iter()
                    .find(|h| h.text == text)
                    .unwrap()
                    .quote,
                quote
            );
            check_owner(&mut live, &a);
            if !answered {
                apply(&mut live, answer("q-2", 5, RESULT));
            }
            replace(&mut live, &b, OTHER, true);
        }
    }
}

#[test]
fn legacy_undo_distinguishes_revoked_retained_and_never_adopted_links() {
    for case in ["retained", "settled", "manual", "revoked"] {
        let (mut live, a, b) = fixture();
        ask(&mut live, &b, "Who is covering?", "cover", 1);
        due(&mut live, &a, "q-1", AID, "Ruth", "Monday");
        action(&mut live, &b, AID);
        if case == "settled" {
            different_defer(&mut live, "q-2");
        }
        if case == "manual" {
            merge::combine(&mut live.topics, &a, &b).unwrap();
            live.topics.memory["merges"][0]["unrecorded"] = json!([]);
            apply(&mut live, answer("q-2", 5, RESULT));
        } else {
            merge_topics(&mut live, &a, &b);
        }
        assert_eq!(
            live.topic(&b).questions[0].follow_up.is_some(),
            matches!(case, "retained" | "revoked")
        );
        live.topics.memory["merges"][0]
            .as_object_mut()
            .unwrap()
            .remove("adopted_follow_ups");
        if case == "revoked" {
            let third = ask(&mut live, &b, "Who is filing?", "file", 2);
            defer(&mut live, &third);
            assert!(live.topic(&b).questions[0].follow_up.is_none());
        }
        undo(&mut live, true);
        if case == "revoked" {
            assert!(live.topic(&a).questions[0].follow_up.is_none());
            apply(&mut live, answer("q-1", 5, RESULT));
            replace(&mut live, &a, AID, false);
        } else {
            check_owner(&mut live, &a);
        }
    }
}

#[test]
fn two_restored_pairs_fold_one_to_one_in_either_direction() {
    for direction in [true, false] {
        let (mut live, _, _, s) = split(direction, false);
        let [c, d] = ["Third", "Fourth"].map(|title| {
            apply(&mut live, json!({"op":"create_topic","title":title}))["topic_id"]
                .as_str()
                .unwrap()
                .to_owned()
        });
        due(&mut live, &c, "", AID, "Ben", "Sunday");
        due(&mut live, &d, "", AID, "Jo", "Wednesday");
        merge_topics(&mut live, &c, &d);
        apply(
            &mut live,
            json!({"op":"update_topic","topic_id":d,"status":"open"}),
        );
        live.fact(&d, 2, "Insured?", OTHER);
        let key = entry(&live, &d, AID);
        let receipt = apply(
            &mut live,
            json!({"op":"split_topic","source_topic_id":d,"new_title":"Policy","move_entry_ids":[key]}),
        );
        let t = receipt["topic_id"].as_str().unwrap();
        undo(&mut live, true);
        let before = commitments(&live);
        assert_eq!(before.len(), 4);
        let (from, to) = if direction { (&s[..], t) } else { (t, &s[..]) };
        let mark = before[0][0].as_str().unwrap();
        assert!(tasks::toggle(&mut live.topics, mark));
        merge_topics(&mut live, from, to);
        let merged = commitments(&live);
        undo(&mut live, true);
        assert_eq!(commitments(&live), before);
        assert_eq!(merged.len(), 2);
        assert!(merged.iter().all(|h| h[3].as_array().unwrap().len() == 1));
        assert!(
            tasks::context(&live.topics)
                .iter()
                .any(|h| h["id"] == mark && !h["outcome"].is_null())
        );
    }
}
