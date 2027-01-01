use super::*;

mod deferral_ownership;
mod deferred;

fn topics(live: &mut Live) -> [String; 2] {
    let reply = live.board(json!([
        {"op":"create_topic","title":"Timber"},
        {"op":"create_topic","title":"Site"}
    ]));
    [0, 1].map(|i| reply["results"][i]["topic_id"].as_str().unwrap().into())
}

fn apply(live: &mut Live, op: Value) -> Value {
    let reply = live.board(json!([op]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    reply["results"][0].clone()
}

fn merge_topics(live: &mut Live, a: &str, b: &str) {
    apply(
        live,
        json!({"op":"merge_topics","source_topic_ids":[a],"target_topic_id":b}),
    );
    live.topics = serde_json::from_value(json!(live.topics)).unwrap();
}

fn summary(id: &str, text: &str) -> Value {
    json!({"op":"update_topic","topic_id":id,"summary":text})
}

#[test]
fn folded_tasks_keep_independent_fields_and_receive_later_changes() {
    for mode in ["unchanged", "corrected", "legacy", "legacy corrected"] {
        let mut live = aligned(&["Ada on Monday and Ben on Tuesday", "Prepare a second map"]);
        let [a, b] = topics(&mut live);
        let mut add = |topic: &str, owner: &str, day: &str| {
            apply(
                &mut live,
                json!({"op":"add_fact","topic_id":topic,"kind":"action",
                "turn_id":1,"quote":owner,"text":"Prepare map","owner":owner,"deadline":day}),
            )
        };
        add(&a, "Ada", "Monday");
        let entry = add(&b, "Ben", "Tuesday");
        for (i, topic) in live.topics.topics.iter_mut().enumerate() {
            topic.related[0].intent = format!("map-{i}");
        }
        apply(&mut live, summary(&a, "Ada prepares map"));
        let original = live.topics.topics.clone();
        merge_topics(&mut live, &a, &b);
        if mode.starts_with("legacy") {
            live.topics.memory["merges"][0]["facts"][0]
                .as_array_mut()
                .unwrap()
                .truncate(3);
        }
        if mode.ends_with("corrected") {
            apply(
                &mut live,
                json!({"op":"add_fact","topic_id":b,"kind":"action",
                "replaces_entry_id":entry["entry_id"],"turn_id":2,"quote":"second map",
                "text":"Prepare two maps","owner":"Ben","deadline":"Tuesday"}),
            );
        }
        merge::undo(&mut live.topics).unwrap();
        for (expected, actual) in original.iter().zip(&live.topics.topics) {
            let mut task = expected.related[0].clone();
            if mode.ends_with("corrected") {
                task.turn_id = 2;
                task.quote = "second map".into();
                task.text = "Prepare two maps".into();
                assert!(!actual.fields.contains_key("summary"));
                assert_eq!(actual.fields["evidence"]["turn_id"], 2);
            } else {
                assert_eq!(actual.fields.get("summary"), expected.fields.get("summary"));
                assert_eq!(actual.fields["evidence"], expected.fields["evidence"]);
                assert_eq!(actual.fields["timeline"], expected.fields["timeline"]);
            }
            assert_eq!(json!(actual.related[0]), json!(task), "{mode}");
        }
    }
}

fn ask(live: &mut Live, topic: &str, text: &str, intent: &str, turn: u64) -> String {
    apply(
        live,
        json!({"op":"open_question","topic_id":topic,"text":text,"intent":intent,
        "turn_ids":[turn]}),
    )["question_id"]
        .as_str()
        .unwrap()
        .into()
}

fn answer(id: &str, turn: u64, text: &str) -> Value {
    json!({"op":"update_question","question_id":id,"state":"answered","answer":text,
        "answer_turn_id":turn,"answer_quote":text})
}

#[test]
fn folded_answers_keep_disagreements_until_a_correction_through_either_id() {
    for (prior, correction) in [
        ("942", None),
        ("In 941", None),
        ("In 941", Some(0usize)),
        ("In 941", Some(1)),
    ] {
        let mut live = aligned(&["When?", "In 941", prior, "Actually 943"]);
        let [a, b] = topics(&mut live);
        let ids = [&a, &b].map(|topic| ask(&mut live, topic, "When?", "year", 1));
        apply(&mut live, answer(&ids[0], 2, "941"));
        apply(&mut live, answer(&ids[1], 3, prior));
        apply(&mut live, summary(&a, "Beam 941"));
        merge_topics(&mut live, &a, &b);
        if let Some(i) = correction {
            apply(&mut live, answer(&ids[i], 4, "943"));
        }
        merge::undo(&mut live.topics).unwrap();
        for (i, topic) in [&a, &b].iter().enumerate() {
            let item = live.topic(topic);
            let q = &item.questions[0];
            assert_eq!(q.question_id, ids[i]);
            let (expected, turn) = if correction.is_some() {
                ("943", 4)
            } else {
                [("941", 2), (prior, 3)][i]
            };
            assert_eq!(q.known, expected);
            assert_eq!(q.answer.as_ref().unwrap()["turn_id"], turn);
            assert!(
                item.fields["timeline"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["turn_id"] == turn)
            );
        }
        assert_eq!(
            live.topic(&a).fields.contains_key("summary"),
            correction.is_none()
        );
    }
}

fn answered() -> (Live, String, String) {
    let mut live = aligned(&["When?", "In 941", "Actually 943"]);
    let [a, _] = topics(&mut live);
    let id = ask(&mut live, &a, "When?", "year", 1);
    apply(&mut live, answer(&id, 2, "941"));
    apply(&mut live, summary(&a, "Beam 941"));
    (live, a, id)
}

#[test]
fn direct_correction_clears_the_old_summary() {
    let (mut live, a, id) = answered();
    apply(&mut live, answer(&id, 3, "943"));
    assert!(!live.topic(&a).fields.contains_key("summary"));
}

#[test]
fn withdrawal_clears_the_old_summary() {
    let (mut live, a, id) = answered();
    apply(
        &mut live,
        json!({"op":"update_question","question_id":id,"state":"open"}),
    );
    assert!(!live.topic(&a).fields.contains_key("summary"));
    assert_ne!(live.topic(&a).detail, "941");
}

#[test]
fn corrections_keep_same_turn_and_newer_summaries() {
    for mode in ["concurrent", "batch", "same turn"] {
        let (mut live, a, id) = answered();
        let base = live.rev("board_rev");
        let mut ops = Vec::new();
        if mode == "concurrent" {
            apply(&mut live, summary(&a, "Beam 943"));
        } else if mode == "batch" {
            ops.push(summary(&a, "Beam 943"));
        }
        ops.push(if mode == "same turn" {
            answer(&id, 2, "In 941")
        } else {
            answer(&id, 3, "943")
        });
        let reply = live.call(spec::BOARD, json!({"base_rev":base,"ops":ops}));
        assert_eq!(statuses(&reply), vec!["ok"; ops.len()], "{mode}: {reply}");
        assert_eq!(
            live.topic(&a).fields["summary"],
            if mode == "same turn" {
                "Beam 941"
            } else {
                "Beam 943"
            }
        );
    }
}

fn check_export(live: &Live) {
    use crate::store;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    store::save(
        dir,
        &store::Meeting {
            id: "20261214120000999".into(),
            title: "Excavation".into(),
            language: "en".into(),
            ..Default::default()
        },
    )
    .unwrap();
    store::recover_transcript(dir, &live.transcript).unwrap();
    store::save_topics(dir, &live.topics).unwrap();
    store::export(dir).unwrap();
    let text = std::fs::read_to_string(dir.join("Minuta.md")).unwrap();
    assert!(
        !text.contains("  - Valley") && !text.contains("  - 941"),
        "{text}"
    );
    assert!(
        text.contains("  - Hill Fort") && text.contains("  - 943"),
        "{text}"
    );
}

fn check_returned_answers(same_intent: bool) {
    let mut live = aligned(&["When?", "941", "Where?", "Valley", "Hill Fort", "943"]);
    let [a, b] = topics(&mut live);
    let date = ask(&mut live, &a, "When?", "year", 1);
    let place = ask(
        &mut live,
        &b,
        "Where?",
        if same_intent { "year" } else { "site" },
        3,
    );
    apply(&mut live, answer(&date, 2, "941"));
    apply(&mut live, answer(&place, 4, "Valley"));
    if same_intent {
        apply(&mut live, answer(&place, 5, "Hill Fort"));
    }
    merge_topics(&mut live, &a, &b);
    if !same_intent {
        apply(&mut live, answer(&place, 5, "Hill Fort"));
    }
    apply(&mut live, answer(&date, 6, "943"));
    merge::undo(&mut live.topics).unwrap();
    for (topic, known, turn) in [(&a, "943", 6), (&b, "Hill Fort", 5)] {
        let item = live.topic(topic);
        assert_eq!(item.questions[0].known, known);
        assert_eq!(item.fields["known"], known);
        assert_eq!(item.detail, known);
        assert_eq!(item.fields["intent"], item.questions[0].intent);
        assert_eq!(item.fields["evidence"]["turn_id"], turn);
        assert_eq!(item.quote, known);
    }
    check_export(&live);
}

#[test]
fn undo_uses_the_destinations_latest_answer_in_live_notes() {
    check_returned_answers(false);
}

#[test]
fn undo_follows_the_renamed_intent_in_live_notes() {
    check_returned_answers(true);
}

fn reasked(undo: bool) {
    let mut live = aligned(&["When?", "941", "When exactly?", "943", "Gate"]);
    let [a, b] = topics(&mut live);
    let id = ask(&mut live, &a, "When?", "year", 1);
    live.fact(&b, 5, "Gate", "East gate");
    merge_topics(&mut live, &a, &b);
    apply(&mut live, answer(&id, 2, "941"));
    assert_eq!(ask(&mut live, &b, "When exactly?", "year", 3), id);
    apply(&mut live, answer(&id, 4, "943"));
    let target = if undo {
        merge::undo(&mut live.topics).unwrap();
        a
    } else {
        apply(
            &mut live,
            json!({"op":"split_topic","source_topic_id":b,
            "new_title":"Dating","move_entry_ids":[id]}),
        )["topic_id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let turns = |topic: &str| {
        live.topic(topic).fields["timeline"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["turn_id"].as_u64().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(turns(&target), [1, 2, 3, 4]);
    assert_eq!(turns(&b), [5]);
    assert_eq!(live.topic(&target).related.len(), 1);
    assert_eq!(live.topic(&target).related[0].text, "When exactly?");
    assert_eq!(live.topic(&b).related.len(), 1);
}

#[test]
fn reasked_question_moves_all_quotes_on_split() {
    reasked(false);
}

#[test]
fn reasked_question_moves_all_quotes_on_undo() {
    reasked(true);
}

#[test]
fn repeated_citation_through_either_alias_preserves_an_independent_answer() {
    for alias in [0usize, 1] {
        let mut live = aligned(&["When?", "941", "942", "Confirmed 942"]);
        let [a, b] = topics(&mut live);
        let ids = [&a, &b].map(|topic| ask(&mut live, topic, "When?", "year", 1));
        apply(&mut live, answer(&ids[0], 2, "941"));
        apply(&mut live, answer(&ids[1], 3, "942"));
        apply(&mut live, summary(&a, "Beam 941"));
        merge_topics(&mut live, &a, &b);
        apply(&mut live, answer(&ids[alias], 4, "942"));
        live.topics = serde_json::from_value(json!(live.topics)).unwrap();
        merge::undo(&mut live.topics).unwrap();
        for (topic, known, turn) in [(&a, "941", 2), (&b, "942", 4)] {
            let item = live.topic(topic);
            assert_eq!(item.questions[0].known, known);
            assert_eq!(item.questions[0].answer.as_ref().unwrap()["turn_id"], turn);
            assert_eq!(item.fields["evidence"]["turn_id"], turn);
        }
        assert_eq!(live.topic(&a).fields["summary"], "Beam 941");
        assert!(
            live.topic(&a).fields["timeline"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["turn_id"] != 4)
        );
    }
}

#[gpui_kit::test]
fn undo_keeps_the_answer_behind_a_new_open_question(cx: &mut gpui_kit::TestAppContext) {
    use crate::{
        desktop::{
            A,
            tests::{Fixture, ID},
        },
        store,
    };
    use gpui_kit::test::TestWindowExt;
    let mut live = aligned(&["When?", "Where?", "Hill Fort", "Who?", "943"]);
    let [a, b] = topics(&mut live);
    let date = ask(&mut live, &a, "When?", "date", 1);
    let site = ask(&mut live, &b, "Where?", "site", 2);
    apply(&mut live, answer(&site, 3, "Hill Fort"));
    ask(&mut live, &b, "Who?", "owner", 4);
    merge_topics(&mut live, &a, &b);
    apply(&mut live, answer(&date, 5, "943"));
    let f = Fixture::new(cx, false);
    f.resize(cx, 1360., 1300.);
    let dir = cx.update(|cx| f.entity().read(cx).backend.root.join(ID));
    store::recover_transcript(&dir, &live.transcript).unwrap();
    store::save_turns(&dir, &live.rows).unwrap();
    store::save_topics(&dir, &live.topics).unwrap();
    f.run(cx, |v, w, cx| {
        v.update(cx, |v, cx| v.click(A::Open(ID.into()), w, cx))
    });
    f.until(cx, |v| v.pending == 0);
    f.run(cx, |_, w, cx| {
        w.click("UndoMerge", cx);
        w.render_frame(cx);
        assert_eq!(w.find("spoken-answer-1-0").label(), Some("Hill Fort"));
    });
    live.topics = store::topics(&dir).unwrap();
    let card = live.topic(&b);
    assert_eq!(card.questions[0].known, "Hill Fort");
    assert_eq!(card.questions[1].state, AnswerState::Open);
    assert_eq!(card.detail, "Hill Fort");
    assert_eq!(card.fields["evidence"]["turn_id"], 3);
    check_export(&live);
}

#[test]
fn withdrawing_one_shared_citation_keeps_the_other_answer_in_the_export() {
    use crate::store;
    let mut live = aligned(&["Who owns the rollout?", "Who is on call?", "Ada"]);
    let [a, _] = topics(&mut live);
    let owner = ask(&mut live, &a, "Who owns the rollout?", "owner", 1);
    let call = ask(&mut live, &a, "Who is on call?", "call", 2);
    apply(&mut live, answer(&owner, 3, "Ada"));
    apply(&mut live, answer(&call, 3, "Ada"));
    apply(
        &mut live,
        json!({"op":"update_question","question_id":owner,"state":"open"}),
    );
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    store::save(
        dir,
        &store::Meeting {
            id: "20261214120000999".into(),
            language: "en".into(),
            ..Default::default()
        },
    )
    .unwrap();
    store::recover_transcript(dir, &live.transcript).unwrap();
    store::save_topics(dir, &live.topics).unwrap();
    live.topics = store::topics(dir).unwrap();
    let card = live.topic(&a);
    assert_eq!(card.questions[0].state, AnswerState::Open);
    assert_eq!(card.questions[1].known, "Ada");
    assert_eq!(card.detail, "Ada");
    assert_eq!(card.fields["known"], "Ada");
    assert_eq!(card.fields["evidence"]["turn_id"], 3);
    assert!(
        card.fields["timeline"][2]["revisions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["question_id"] == owner)
    );
    store::export(dir).unwrap();
    assert!(
        std::fs::read_to_string(dir.join("Minuta.md"))
            .unwrap()
            .contains("  - Ada")
    );
}

#[test]
fn same_turn_correction_clears_the_summary_for_a_different_passage() {
    let mut live = aligned(&["When?", "Friday, sorry, Monday."]);
    let [a, _] = topics(&mut live);
    let id = ask(&mut live, &a, "When?", "date", 1);
    apply(&mut live, answer(&id, 2, "Friday"));
    apply(&mut live, summary(&a, "Rollout is Friday"));
    apply(&mut live, answer(&id, 2, "Monday"));
    assert_eq!(live.topic(&a).detail, "Monday");
    assert!(!live.topic(&a).fields.contains_key("summary"));
}

#[test]
fn folded_answers_only_share_explicit_withdrawals() {
    for mode in ["withdraw", "source", "destination"] {
        let mut live = aligned(&["When?", "In 941", "In 942"]);
        let [a, b] = topics(&mut live);
        let left = ask(&mut live, &a, "When?", "year", 1);
        let right = ask(&mut live, &b, "When?", "year", 1);
        apply(&mut live, answer(&left, 2, "In 941"));
        apply(&mut live, answer(&right, 3, "In 942"));
        merge_topics(&mut live, &a, &b);
        if mode == "withdraw" {
            apply(
                &mut live,
                json!({"op":"update_question","question_id":left,"state":"open"}),
            );
        } else {
            let i = if mode == "source" { 1 } else { 2 };
            live.rows[i] = TranscriptTurn::new(i as u64 + 1, "Unknown");
            live.transcript = live
                .transcript
                .replace(if i == 1 { "In 941" } else { "In 942" }, "Unknown");
            conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
        }
        live.topics = serde_json::from_value(json!(live.topics)).unwrap();
        merge::undo(&mut live.topics).unwrap();
        conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
        for (topic, turn, valid) in [(&a, 2, mode == "destination"), (&b, 3, mode == "source")] {
            let q = &live.topic(topic).questions[0];
            assert_eq!(q.pending(), !valid, "{mode} {topic}");
            if valid {
                assert_eq!(q.answer.as_ref().unwrap()["turn_id"], turn);
                assert_eq!(live.topic(topic).fields["evidence"]["turn_id"], turn);
            } else {
                assert!(q.answer.is_none());
            }
        }
    }
}

#[test]
fn rephrased_folded_questions_keep_matching_board_entries() {
    for answered in [false, true] {
        let mut live = aligned(&["When?", "When exactly?", "943"]);
        let [a, b] = topics(&mut live);
        let ids = [&a, &b].map(|topic| ask(&mut live, topic, "When?", "year", 1));
        merge_topics(&mut live, &a, &b);
        ask(&mut live, &b, "When exactly?", "year", 2);
        if answered {
            apply(&mut live, answer(&ids[0], 3, "943"));
        }
        merge::undo(&mut live.topics).unwrap();
        for (topic, id) in [a, b].iter().zip(ids) {
            let item = live.topic(topic);
            let q = &item.questions[0];
            assert_eq!(q.question_id, id);
            assert_eq!(q.pending(), !answered);
            assert_eq!(item.related.len(), 1);
            assert_eq!(q.text, item.related[0].text);
            assert_eq!(q.text, "When exactly?");
            assert_eq!(q.sources.len(), 2);
            assert_eq!(q.sources[1]["turn_id"], item.related[0].turn_id);
        }
    }
}

#[test]
fn gaps_only_reopen_restores_answered_card() {
    reopen_gap(false, false);
}

#[test]
fn gaps_only_reopen_restores_partial_card() {
    reopen_gap(true, false);
}

#[test]
fn gaps_only_reopen_recovers_mixed_legacy_card() {
    reopen_gap(false, true);
    reopen_gap(true, true);
}

fn reopen_gap(partial: bool, legacy: bool) {
    let quote = "In the 940s";
    let mut live = aligned(&["When and where?", quote]);
    let [a, _] = topics(&mut live);
    let year = ask(&mut live, &a, "When?", "year", 1);
    let site = ask(&mut live, &a, "Where?", "site", 1);
    let mut first = answer(&year, 2, quote);
    if partial {
        first["state"] = json!("partial");
        first["gaps"] = json!(["Exact year"]);
    }
    apply(&mut live, first);
    apply(
        &mut live,
        json!({"op":"update_question","question_id":site,"state":"partial",
            "gaps":["Exact location"],"answer_turn_id":2,"answer_quote":quote}),
    );
    if legacy {
        live.topics.topics[0]
            .fields
            .insert("known".into(), json!(quote));
    } else {
        assert_eq!(live.topic(&a).fields["known"], "");
    }
    reload_and_export(&mut live);
    apply(
        &mut live,
        json!({"op":"update_question","question_id":site,"state":"open"}),
    );
    let notes = reload_and_export(&mut live);
    let card = live.topic(&a);
    let detail = if partial { "Exact year" } else { quote };
    assert_eq!(card.detail, detail);
    assert_eq!(card.fields["known"], quote);
    assert_eq!(card.fields["intent"], "year");
    assert_eq!(card.fields["gaps"], json!(card.questions[0].gaps));
    assert_eq!(card.fields["evidence"]["turn_id"], 2);
    assert!(notes.contains(&format!("  - {detail}")), "{notes}");
    assert!(!notes.contains("  - Exact location"), "{notes}");
}

#[test]
fn shared_answer_quote_survives_withdrawing_either_question_or_asking_again() {
    for i in [0usize, 1] {
        for reask in [false, true] {
            let mut live = aligned(&["When and where?", "In 941 at Hill Fort", "Again?"]);
            let [a, _] = topics(&mut live);
            let prompts = [("When?", "year"), ("Where?", "site")];
            let ids = prompts.map(|(text, intent)| ask(&mut live, &a, text, intent, 1));
            let expected = ["941", "Hill Fort"];
            for (id, text) in ids.iter().zip(expected) {
                let mut op = answer(id, 2, text);
                op["answer_quote"] = json!("In 941 at Hill Fort");
                apply(&mut live, op);
            }
            if reask {
                ask(&mut live, &a, prompts[i].0, prompts[i].1, 3);
            } else {
                apply(
                    &mut live,
                    json!({"op":"update_question","question_id":ids[i],"state":"open"}),
                );
            }
            let card = live.topic(&a);
            assert!(card.questions[i].pending());
            assert_eq!(card.detail, expected[1 - i]);
            assert_eq!(card.fields["evidence"]["turn_id"], 2);
            assert_eq!(card.fields["intent"], prompts[1 - i].1);
            assert_eq!(card.fields["kind"], "observation");
            assert_eq!(card.quote, "In 941 at Hill Fort");
        }
    }
}

#[test]
fn reanchoring_a_folded_fact_changes_only_the_shared_quote() {
    for shared in [true, false] {
        let mut live = aligned(&["Ada maps the hill and Ben mops the hill"]);
        let [a, b] = topics(&mut live);
        let prior = "Ben mops the hill";
        let revised = "Ben maps the hill";
        let own = "Ada maps the hill";
        live.fact(&a, 1, if shared { prior } else { own }, "Map hill");
        let entry = live.fact(&b, 1, prior, "Map hill");
        merge_topics(&mut live, &a, &b);
        live.rows[0].edit_wording("Ada maps the hill and Ben maps the hill".into());
        apply(
            &mut live,
            json!({"op":"revise_source","topic_id":b,"turn_id":1,
            "entry_id":entry,"quote":revised,"reanchor":true}),
        );
        merge::undo(&mut live.topics).unwrap();
        for (topic, quote) in [(&a, if shared { revised } else { own }), (&b, revised)] {
            let card = live.topic(topic);
            assert_eq!(card.related[0].quote, quote);
            assert_eq!(card.fields["evidence"]["quote"], quote);
        }
    }
}

fn reload_and_export(live: &mut Live) -> String {
    use crate::store;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    store::save(
        dir,
        &store::Meeting {
            id: "20261214120000999".into(),
            language: "en".into(),
            ..Default::default()
        },
    )
    .unwrap();
    store::recover_transcript(dir, &live.transcript).unwrap();
    store::save_turns(dir, &live.rows).unwrap();
    store::save_topics(dir, &live.topics).unwrap();
    live.topics = store::topics(dir).unwrap();
    store::export(dir).unwrap();
    std::fs::read_to_string(dir.join("Minuta.md")).unwrap()
}

fn check_withdrawal(scenario: &str, explicit: bool) {
    let mut live = aligned(&["When?", "In 941", "In 942"]);
    let [a, b] = topics(&mut live);
    let left = ask(&mut live, &a, "When?", "year", 1);
    let right = ask(&mut live, &b, "When?", "year", 1);
    apply(&mut live, answer(&left, 2, "In 941"));
    apply(&mut live, answer(&right, 3, "In 942"));
    let withdraw = json!({"op":"update_question","question_id":right,"state":"open"});
    if scenario == "repeat" {
        apply(&mut live, withdraw.clone());
        apply(&mut live, answer(&right, 3, "In 942"));
    }
    merge_topics(&mut live, &a, &b);
    if explicit {
        apply(&mut live, withdraw);
    }
    if scenario == "mute" {
        live.transcript = live
            .transcript
            .replace("Ada · In 942", "Ja (muted) · In 942");
    } else if scenario == "edit" || !explicit {
        live.rows[2] = TranscriptTurn::new(3, "Unknown");
        live.transcript = live.transcript.replace("In 942", "Unknown");
    }
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
    reload_and_export(&mut live);
    merge::undo(&mut live.topics).unwrap();
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
    let notes = reload_and_export(&mut live);
    assert_eq!(live.topic(&a).questions[0].pending(), explicit);
    assert!(live.topic(&b).questions[0].pending());
    assert_eq!(notes.contains("  - In 941"), !explicit, "{notes}");
}

#[test]
fn withdrawal_survives_losing_the_answer_caption() {
    for mode in ["edit", "mute"] {
        check_withdrawal(mode, false);
        check_withdrawal(mode, true);
    }
}

#[test]
fn withdrawal_survives_reusing_a_previously_withdrawn_quote() {
    check_withdrawal("repeat", false);
    check_withdrawal("repeat", true);
}

#[test]
fn undo_keeps_the_source_entry_when_the_destination_entry_is_already_gone() {
    let mut live = aligned(&["When?", "When again?"]);
    let [a, b] = topics(&mut live);
    ask(&mut live, &a, "When?", "year", 1);
    ask(&mut live, &b, "When?", "year", 2);
    merge_topics(&mut live, &a, &b);
    // A board saved by an earlier release after losing the destination caption.
    live.topics.topics[0].questions.clear();
    live.topics.topics[0].related.clear();
    reload_and_export(&mut live);
    merge::undo(&mut live.topics).unwrap();
    let notes = reload_and_export(&mut live);
    assert_eq!(live.topic(&a).related[0].entry_id, "e1-0");
    assert!(notes.contains("**Timber** (Open)\n  - When?"), "{notes}");
}

#[test]
fn muted_destination_keeps_the_folded_asking_turn_through_undo() {
    let mut live = aligned(&["When?", "When again?"]);
    let [a, b] = topics(&mut live);
    let left = ask(&mut live, &a, "When?", "year", 1);
    let right = ask(&mut live, &b, "When?", "year", 2);
    merge_topics(&mut live, &a, &b);
    live.transcript = live
        .transcript
        .replace("Ada · When again?", "Ja (muted) · When again?");
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
    let merged = reload_and_export(&mut live);
    let card = live.topic(&b);
    assert_eq!(card.questions.len(), 1);
    assert_eq!(card.questions[0].question_id, right);
    assert_eq!(card.questions[0].sources[0]["turn_id"], 1);
    assert_eq!(card.related[0].turn_id, 1);
    assert_eq!(card.fields["evidence"]["turn_id"], 1);
    assert!(merged.contains("  - When?"), "{merged}");
    merge::undo(&mut live.topics).unwrap();
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
    let notes = reload_and_export(&mut live);
    let card = live.topic(&a);
    assert_eq!(card.questions[0].question_id, left);
    assert_eq!(card.related[0].entry_id, "e1-0");
    assert_eq!(card.related[0].turn_id, 1);
    assert!(live.topic(&b).questions.is_empty() && live.topic(&b).related.is_empty());
    assert!(notes.contains("**Timber** (Open)\n  - When?"), "{notes}");
    assert_eq!(notes.matches("  - When?").count(), 1, "{notes}");
}

#[test]
fn rephrase_across_different_turns_stays_with_its_question_on_undo_and_split() {
    for answered in [false, true] {
        let mut live = aligned(&["When?", "When?", "Gate", "When exactly?", "943"]);
        let [a, b] = topics(&mut live);
        let left = ask(&mut live, &a, "When?", "year", 1);
        ask(&mut live, &b, "When?", "year", 2);
        live.fact(&a, 3, "Gate", "East gate");
        let original = live.topic(&a).related[0].entry_id.clone();
        merge_topics(&mut live, &a, &b);
        let mut unchanged = live.topics.clone();
        merge::undo(&mut unchanged).unwrap();
        for (i, topic) in unchanged.topics.iter().enumerate() {
            assert_eq!(topic.related[0].turn_id, i as u64 + 1);
            assert_eq!(topic.questions[0].sources.len(), 1);
        }
        let right = ask(&mut live, &b, "When exactly?", "year", 4);
        if answered {
            apply(&mut live, answer(&right, 5, "943"));
        }
        let merged = reload_and_export(&mut live);
        assert!(!merged.contains("  - When?"), "{merged}");
        merge::undo(&mut live.topics).unwrap();
        let notes = reload_and_export(&mut live);
        for id in [&a, &b] {
            let topic = live.topic(id);
            let q = &topic.questions[0];
            assert_eq!(q.text, "When exactly?");
            assert_eq!(topic.related[0].text, q.text);
            assert_eq!(topic.related[0].turn_id, 4);
            assert_eq!(q.sources.len(), 2);
            assert_eq!(q.sources[1]["turn_id"], 4);
        }
        assert!(!notes.contains("  - When?"), "{notes}");
        let new = apply(
            &mut live,
            json!({"op":"split_topic","source_topic_id":a,"new_title":"Dating","move_entry_ids":[left]}),
        );
        let notes = reload_and_export(&mut live);
        let moved = live.topic(new["topic_id"].as_str().unwrap());
        assert_eq!(moved.related[0].entry_id, original);
        assert_eq!(moved.related[0].text, "When exactly?");
        assert_eq!(moved.fields["timeline"][0]["revisions"][0]["text"], "When?");
        assert_eq!(live.topic(&a).related.len(), 1);
        assert_eq!(live.topic(&a).related[0].text, "East gate");
        assert_eq!(notes.matches("  - When exactly?").count(), 2, "{notes}");
        assert!(!notes.contains("  - When?"), "{notes}");
    }
}

#[test]
fn legacy_owner_follows_split() {
    let mut live = aligned(&["When and where?", "In 941 at Hill Fort", "Who?"]);
    live.topics = serde_json::from_str(include_str!("legacy_answer.json")).unwrap();
    let result = apply(
        &mut live,
        json!({"op":"split_topic","source_topic_id":"item-1",
        "new_title":"Location","move_entry_ids":["q-2"]}),
    );
    check_legacy_move(&mut live, result["topic_id"].as_str().unwrap());
}

#[test]
fn legacy_owner_follows_undo() {
    let mut live = aligned(&["When and where?", "In 941 at Hill Fort", "Who?"]);
    live.topics = serde_json::from_str(include_str!("legacy_answer.json")).unwrap();
    // Recreate a journal in which Site contributed the displayed answer.
    let timber = &mut live.topics.topics[0];
    let question = timber.questions.remove(1);
    let entry = timber.related.remove(1);
    timber.detail = "941".into();
    timber.fields.insert("known".into(), json!("941"));
    timber.fields.insert("intent".into(), json!("year"));
    let site = &mut live.topics.topics[1];
    site.questions.push(question);
    site.related.push(entry);
    merge::combine(&mut live.topics, "item-2", "item-1").unwrap();
    let merged = &mut live.topics.topics[0];
    merged.detail = "Hill Fort".into();
    merged.fields.insert("known".into(), json!("Hill Fort"));
    merged.fields.insert("intent".into(), json!("owner"));
    reload_and_export(&mut live);
    merge::undo(&mut live.topics).unwrap();
    check_legacy_move(&mut live, "item-2");
}

fn check_legacy_move(live: &mut Live, moved: &str) {
    let notes = reload_and_export(live);
    for (id, intent, detail) in [("item-1", "year", "941"), (moved, "site", "Hill Fort")] {
        let card = live.topic(id);
        assert_eq!(card.fields["intent"], intent);
        assert_eq!(card.detail, detail);
        assert_eq!(card.fields["known"], detail);
        assert_eq!(card.fields["evidence"]["turn_id"], 2);
        assert_eq!(card.quote, "In 941 at Hill Fort");
        assert_eq!(
            notes.matches(&format!("  - {detail}")).count(),
            1,
            "{notes}"
        );
        assert!(
            notes.contains(&format!("**{}** (Open)\n  - {detail}", card.title)),
            "{notes}"
        );
    }
}

#[test]
fn legacy_projected_answer_is_identified_by_its_value_and_shared_citation() {
    // Recorded with 01c6f91. Opening the third question changed the intent,
    // while the card still showed the second answer.
    for (i, surviving, removed) in [(0, "Hill Fort", "941"), (1, "941", "Hill Fort")] {
        let mut live = aligned(&["When and where?", "In 941 at Hill Fort", "Who?"]);
        live.topics = serde_json::from_str(include_str!("legacy_answer.json")).unwrap();
        reload_and_export(&mut live);
        let card = &live.topics.topics[0];
        assert_eq!(card.fields["intent"], "owner");
        assert_eq!(card.detail, "Hill Fort");
        let id = card.questions[i].question_id.clone();
        apply(
            &mut live,
            json!({"op":"update_question","question_id":id,"state":"open"}),
        );
        let notes = reload_and_export(&mut live);
        let card = &live.topics.topics[0];
        assert!(card.questions[i].pending() && card.questions[2].pending());
        assert_eq!(card.questions[1 - i].known, surviving);
        assert_eq!(card.fields["intent"], card.questions[1 - i].intent);
        assert_eq!(card.detail, surviving);
        assert_eq!(card.fields["known"], surviving);
        assert_eq!(card.fields["evidence"]["turn_id"], 2);
        assert!(notes.contains(&format!("  - {surviving}")), "{notes}");
        assert!(!notes.contains(&format!("  - {removed}")), "{notes}");
    }
}

#[test]
fn withdrawn_then_reconfirmed_answer_reaches_both_aliases() {
    for i in [0usize, 1] {
        for reask in [false, true] {
            let mut live = aligned(&["When?", "941", "942", "When exactly?", "Again 942"]);
            let [a, b] = topics(&mut live);
            let ids = [&a, &b].map(|t| ask(&mut live, t, "When?", "year", 1));
            apply(&mut live, answer(&ids[0], 2, "941"));
            apply(&mut live, answer(&ids[1], 3, "942"));
            merge_topics(&mut live, &a, &b);
            if reask {
                ask(&mut live, &b, "When exactly?", "year", 4);
            } else {
                apply(
                    &mut live,
                    json!({"op":"update_question","question_id":ids[i],"state":"open"}),
                );
            }
            apply(&mut live, answer(&ids[1 - i], 5, "942"));
            reload_and_export(&mut live);
            merge::undo(&mut live.topics).unwrap();
            let notes = reload_and_export(&mut live);
            for topic in [&a, &b] {
                let card = live.topic(topic);
                assert_eq!(card.questions[0].known, "942");
                assert_eq!(card.questions[0].answer.as_ref().unwrap()["turn_id"], 5);
                assert_eq!(card.fields["evidence"]["turn_id"], 5);
            }
            assert!(!notes.contains("  - 941"), "{notes}");
        }
    }
}

#[test]
fn manual_merge_reask_retires_the_hidden_answer_on_undo() {
    for reask in [false, true] {
        let mut live = aligned(&["When?", "941", "When exactly?"]);
        let [a, b] = topics(&mut live);
        let left = ask(&mut live, &a, "When?", "year", 1);
        ask(&mut live, &b, "When?", "year", 1);
        apply(&mut live, answer(&left, 2, "941"));
        merge::combine(&mut live.topics, &a, &b).unwrap();
        assert!(live.topic(&b).questions[0].answer.is_none());
        if reask {
            ask(&mut live, &b, "When exactly?", "year", 3);
        }
        reload_and_export(&mut live);
        merge::undo(&mut live.topics).unwrap();
        let notes = reload_and_export(&mut live);
        let card = live.topic(&a);
        let q = &card.questions[0];
        assert_eq!(q.text, if reask { "When exactly?" } else { "When?" });
        assert_eq!(q.answer.is_none(), reask);
        assert_eq!(q.known.is_empty(), reask);
        assert_eq!(card.detail.is_empty(), reask);
        assert_eq!(notes.contains("  - 941"), !reask, "{notes}");
    }
}

#[test]
fn reasking_a_question_with_an_adopted_answer_withdraws_it_on_undo() {
    let mut live = aligned(&["When?", "941", "When exactly?"]);
    let [a, b] = topics(&mut live);
    let left = ask(&mut live, &a, "When?", "year", 1);
    ask(&mut live, &b, "When?", "year", 1);
    apply(&mut live, answer(&left, 2, "941"));
    merge_topics(&mut live, &a, &b);
    assert_eq!(live.topic(&b).questions[0].known, "941");
    ask(&mut live, &b, "When exactly?", "year", 3);
    merge::undo(&mut live.topics).unwrap();
    assert!(!reload_and_export(&mut live).contains("  - 941"));
    assert!(live.topic(&a).questions[0].answer.is_none());
}

#[test]
fn open_question_updates_keep_known_parts_on_both_topics() {
    for open in [true, false] {
        let mut live = aligned(&["When?"]);
        let [a, b] = topics(&mut live);
        let left = ask(&mut live, &a, "When?", "year", 1);
        ask(&mut live, &b, "When?", "year", 1);
        merge_topics(&mut live, &a, &b);
        let mut op = if open {
            json!({"op":"open_question","topic_id":b,"text":"When?","intent":"year","turn_ids":[1]})
        } else {
            json!({"op":"update_question","question_id":left,"state":"open"})
        };
        op["known"] = json!("In the 940s");
        op["gaps"] = json!(["Exact year"]);
        apply(&mut live, op);
        reload_and_export(&mut live);
        merge::undo(&mut live.topics).unwrap();
        for topic in [&a, &b] {
            let q = &live.topic(topic).questions[0];
            assert!(q.pending());
            assert_eq!(q.known, "In the 940s");
            assert_eq!(q.gaps, ["Exact year"]);
        }
    }
}

fn revise_folded_question(reword: bool, turn: u64) {
    let old = "When was the vally settled?";
    let mut live = aligned(&[old, old, "In the 940s"]);
    let [a, b] = topics(&mut live);
    let ids = [
        ask(&mut live, &a, old, "year", 1),
        ask(&mut live, &b, old, "year", turn),
    ];
    if reword {
        for id in &ids {
            apply(
                &mut live,
                json!({"op":"update_question","question_id":id,"state":"partial","known":"In the 940s",
                "gaps":["Exact year"],"answer_turn_id":3,"answer_quote":"In the 940s"}),
            );
        }
    }
    merge_topics(&mut live, &a, &b);
    let text = if reword {
        "Where was it settled?"
    } else {
        "When was the valley settled?"
    };
    live.rows[turn as usize - 1].edit_wording(text.into());
    let mut op =
        json!({"op":"revise_source","topic_id":b,"question_id":ids[1],"turn_id":turn,"quote":text});
    if reword {
        op["text"] = json!(text);
    } else {
        op["reanchor"] = json!(true);
    }
    apply(&mut live, op);
    reload_and_export(&mut live);
    merge::undo(&mut live.topics).unwrap();
    let notes = reload_and_export(&mut live);
    for topic in [&a, &b] {
        let card = live.topic(topic);
        let q = &card.questions[0];
        assert_eq!(q.state, AnswerState::Open);
        assert!(q.answer.is_none() && q.known.is_empty() && q.gaps.is_empty());
        let separate = topic == &a && turn == 2;
        let expected = if separate && !reword { old } else { text };
        assert_eq!(q.sources.len(), if separate && reword { 2 } else { 1 });
        assert_eq!(q.sources.last().unwrap()["quote"], expected);
        assert_eq!(card.fields["evidence"]["quote"], expected);
        let evidence = card.fields["timeline"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["turn_id"] == card.related[0].turn_id)
            .collect::<Vec<_>>();
        assert_eq!(evidence.len(), 1);
        assert_eq!(evidence[0]["quote"], expected);
        assert_eq!(card.related[0].quote, expected);
    }
    assert!(!notes.contains("  - Exact year"), "{notes}");
}

#[test]
fn overlapping_asking_turns_reanchor_the_original_entry_on_undo() {
    let old = "When was the vally settled?";
    let corrected = "When was the valley settled?";
    let mut live = aligned(&[old, "Which year?"]);
    let [a, b] = topics(&mut live);
    ask(&mut live, &a, corrected, "year", 1);
    apply(&mut live, summary(&a, "Old spelling"));
    let right = apply(
        &mut live,
        json!({"op":"open_question","topic_id":b,"text":corrected,
        "intent":"year","turn_ids":[1,2]}),
    );
    merge_topics(&mut live, &a, &b);
    assert_eq!(live.topic(&b).related[0].turn_id, 2);
    live.rows[0].edit_wording(corrected.into());
    apply(
        &mut live,
        json!({"op":"revise_source","topic_id":b,"question_id":right["question_id"],
        "turn_id":1,"quote":corrected,"reanchor":true}),
    );
    reload_and_export(&mut live);
    merge::undo(&mut live.topics).unwrap();
    reload_and_export(&mut live);
    let card = live.topic(&a);
    assert_eq!(card.questions[0].sources[0]["quote"], corrected);
    assert_eq!(card.related[0].quote, corrected);
    assert_eq!(card.related[0].entry_id, "e1-0");
    assert_eq!(card.fields["evidence"]["quote"], corrected);
    assert_eq!(card.quote, corrected);
    assert!(!card.fields.contains_key("summary"));
    let rows = card.fields["timeline"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["quote"], corrected);
}

#[test]
fn folded_reanchor_replaces_the_quote_on_its_original_turn() {
    revise_folded_question(false, 1);
    revise_folded_question(false, 2);
}

#[test]
fn folded_rewording_retires_the_answer_to_the_previous_question() {
    revise_folded_question(true, 1);
    revise_folded_question(true, 2);
}

fn correct_answer_line(live: &mut Live, heard: &str, likely: &str) {
    let rev = live.rev("transcript_rev");
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev, "ops":[
        {"op":"correct","turn_id":2,"heard":heard,"likely":likely,"confidence":1.0,"reason":"Audio"}
    ]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
}

#[test]
fn chair_shared_corrected_answer_survives_withdrawing_either_question() {
    for withdrawn in [0, 1] {
        let mut live = aligned(&["When and where?", "In 941 at Hill Fort"]);
        let [a, _] = topics(&mut live);
        let ids = [("When?", "year"), ("Where?", "site")]
            .map(|(text, intent)| ask(&mut live, &a, text, intent, 1));
        correct_answer_line(&mut live, "941", "942");
        let values = ["942", "Hill Fort"];
        for (id, value) in ids.iter().zip(values) {
            let mut op = answer(id, 2, value);
            op["answer_quote"] = json!("In 942 at Hill Fort");
            apply(&mut live, op);
        }
        live.topics = serde_json::from_value(json!(live.topics)).unwrap();
        apply(
            &mut live,
            json!({"op":"update_question","question_id":ids[withdrawn],"state":"open"}),
        );
        let card = live.topic(&a);
        let other = &card.questions[1 - withdrawn];
        assert!(card.questions[withdrawn].pending());
        assert_eq!(card.detail, values[1 - withdrawn]);
        assert_eq!(card.quote, "In 941 at Hill Fort");
        assert_eq!(other.question_id, ids[1 - withdrawn]);
        assert_eq!(other.state, AnswerState::Answered);
        let proof = other.answer.as_ref().unwrap();
        assert_eq!(proof["quote"], "In 941 at Hill Fort");
        assert_eq!(proof["turn_id"], 2);
        let (shown, target) = crate::desktop::citations::Citations::new(&live.rows)
            .resolution(proof)
            .unwrap();
        assert_eq!((shown.as_str(), target), ("In 942 at Hill Fort", Some(1)));
    }
}

#[test]
fn chair_summary_compares_the_original_passage_after_projection() {
    for (first, retained) in [("Friday", false), ("Monday", true)] {
        let mut live = aligned(&["When?", "Friday, sorry, Monday."]);
        let [a, _] = topics(&mut live);
        let id = ask(&mut live, &a, "When?", "date", 1);
        apply(&mut live, answer(&id, 2, first));
        apply(&mut live, summary(&a, "Rollout scheduled"));
        correct_answer_line(&mut live, "Monday", "Tuesday");
        apply(&mut live, answer(&id, 2, "Tuesday"));
        let card = live.topic(&a);
        assert_eq!(card.detail, "Tuesday");
        assert_eq!(
            card.questions[0].answer.as_ref().unwrap()["quote"],
            "Monday"
        );
        assert_eq!(card.fields.contains_key("summary"), retained);
    }
}

#[test]
fn chair_shared_anchor_does_not_establish_the_number() {
    let mut live = aligned(&[
        "How many chairs and when?",
        "We lend fifteen chairs on Friday.",
    ]);
    let [a, _] = topics(&mut live);
    let count = ask(&mut live, &a, "How many chairs?", "quantity", 1);
    let date = ask(&mut live, &a, "When?", "date", 1);
    correct_answer_line(&mut live, "fifteen", "fifty");
    // Both answers cite the same untouched words. Neither the number nor the
    // day follows from that excerpt alone. The engine verifies the anchor.
    for (id, value) in [(&count, "50 chairs"), (&date, "Friday")] {
        let mut op = answer(id, 2, value);
        op["answer_quote"] = json!("We lend");
        apply(&mut live, op);
    }
    let rows = &live.topic(&a).questions;
    assert_eq!(rows.len(), 2);
    for (q, expected) in rows.iter().zip(["50 chairs", "Friday"]) {
        assert_eq!(q.known, expected);
        let proof = q.answer.as_ref().unwrap();
        assert_eq!(proof["quote"], "We lend");
        assert_eq!(proof["turn_id"], 2);
        let (shown, target) = crate::desktop::citations::Citations::new(&live.rows)
            .resolution(proof)
            .unwrap();
        assert_eq!((shown.as_str(), target), ("We lend", Some(1)));
    }
}

#[test]
fn chair_corrected_alias_survives_reload_and_merge_undo() {
    use crate::store;
    let mut live = aligned(&["How many?", "We lend 115 chairs on Friday to Ben."]);
    let [a, b] = topics(&mut live);
    let ids = [&a, &b].map(|topic| ask(&mut live, topic, "How many?", "quantity", 1));
    merge_topics(&mut live, &a, &b);
    correct_answer_line(&mut live, "115", "150");
    correct_answer_line(&mut live, "Ben", "Beth");
    apply(&mut live, answer(&ids[0], 2, "150 chairs"));
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    store::save(
        dir,
        &store::Meeting {
            id: "20261214120000999".into(),
            language: "en".into(),
            ..Default::default()
        },
    )
    .unwrap();
    store::recover_transcript(dir, &live.transcript).unwrap();
    store::save_turns(dir, &live.rows).unwrap();
    store::save_topics(dir, &live.topics).unwrap();
    live.topics = store::topics(dir).unwrap();
    merge::undo(&mut live.topics).unwrap();
    store::save_topics(dir, &live.topics).unwrap();
    live.topics = store::topics(dir).unwrap();
    let doc = store::document(dir).unwrap();
    conversation::reconcile_turns(&mut live.topics, &doc.transcript, &doc.turns);
    for (topic, id) in [&a, &b].into_iter().zip(ids) {
        let q = &live.topic(topic).questions[0];
        assert_eq!(q.question_id, id);
        assert_eq!(q.known, "150 chairs");
        let proof = q.answer.as_ref().unwrap();
        assert_eq!(proof["turn_id"], 2);
        assert_eq!(proof["quote"], "115 chairs");
        assert_eq!(doc.turns[1].raw_text.matches("115 chairs").count(), 1);
        let (shown, target) = crate::desktop::citations::Citations::new(&doc.turns)
            .resolution(proof)
            .unwrap();
        assert_eq!((shown.as_str(), target), ("150 chairs", Some(1)));
    }
}
