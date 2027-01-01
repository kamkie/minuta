use super::*;

const TALK: &str = "[03:15] Maya · Do we have a first aider for the day?\n\
[03:18] Ruth · I'm not sure. Let me come back to that.\n\
[03:26] Maya · Fine. Posters next. I'd like them up by the tenth of March.\n\
[04:00] Ruth · About the first aider, my neighbour Helen has a valid certificate, and she's confirmed for the whole day.";
const LATER: &str =
    "my neighbour Helen has a valid certificate, and she's confirmed for the whole day.";
const PRIOR: &str = "Let me come back to that.";
const FOLLOW_UP: &str = "Follow up on whether a first aider is available for fair day.";
const ANSWER: &str = "Yes. Ruth confirmed that her neighbour Helen will provide first aid cover for the whole day and holds a valid certificate.";

fn deferred() -> Live {
    deferral(true)
}

fn deferral(with_action: bool) -> Live {
    let mut live = Live::new(TALK);
    for (row, id) in live.rows.iter_mut().zip([12, 13, 14, 18]) {
        row.turn_id = id;
    }
    let opened = live.board(json!([
        {"op":"create_topic","title":"First aid cover on fair day","ref":"aid"},
        {"op":"open_question","topic_id":"aid","intent":"first-aider-availability",
            "text":"Do we have a first aider for fair day?","turn_ids":[12]}
    ]));
    assert_eq!(statuses(&opened), ["ok", "ok"], "{opened}");
    let mut later = json!({"op":"update_question","question_id":"q-1","state":"deferred",
        "answer":"Ruth will follow up on first aid cover.","answer_turn_id":13,
        "answer_quote":PRIOR,"speaker_independent":false});
    let status = json!({"op":"update_topic","topic_id":"item-1","status":"deferred",
        "summary":"Ruth will follow up on first aid cover. Availability remains unconfirmed and no deadline was set."});
    if with_action {
        // The initial reply still included a gap. Only its follow-up action was accepted.
        later["gaps"] = json!(["Confirmation of first aid cover"]);
        let first = live.board(json!([later,
        {"op":"add_fact","topic_id":"item-1","kind":"action","text":FOLLOW_UP,
            "turn_id":13,"quote":PRIOR,"owner":"Ruth"},status]));
        assert_eq!(statuses(&first), ["invalid", "ok", "invalid"], "{first}");
        assert_eq!(first["results"][0]["code"], "gaps_remain");
        assert_eq!(first["results"][1]["entry_id"], "e13-1");
        assert_eq!(first["results"][2]["code"], "questions_pending");
        later["gaps"] = Value::Null;
    }
    let retry = live.board(json!([later, status]));
    assert_eq!(statuses(&retry), ["ok", "ok"], "{retry}");
    let topic = live.topic("item-1");
    assert!(matches!(topic.status, TopicStatus::Deferred));
    assert_eq!(topic.fields["manual"], false);
    assert_eq!(topic.questions[0].state, AnswerState::Deferred);
    live
}

fn resolution() -> Value {
    json!([
        {"op":"update_question","question_id":"q-1","state":"answered","answer":ANSWER,
            "answer_turn_id":18,"answer_quote":LATER,"speaker_independent":false},
        {"op":"add_fact","topic_id":"item-1","kind":"observation","turn_id":18,"quote":LATER,
            "text":"Ruth confirmed that Helen holds a valid first aid certificate and will provide cover for the whole fair day. Ruth’s follow-up is complete.",
            "replaces_entry_id":"e13-1"},
        {"op":"update_topic","topic_id":"item-1","status":"covered",
            "summary":"Ruth confirmed that Helen has a valid first aid certificate and is available for the whole fair day."}
    ])
}

fn check_answer(live: &Live) {
    let topic = live.topic("item-1");
    assert!(matches!(topic.status, TopicStatus::Covered));
    assert_eq!(topic.questions.len(), 1);
    let q = &topic.questions[0];
    assert_eq!(q.question_id, "q-1");
    assert_eq!(q.state, AnswerState::Answered);
    assert_eq!(q.sources[0]["turn_id"], 12);
    assert_eq!(
        q.sources[0]["quote"],
        "Do we have a first aider for the day?"
    );
    assert_eq!(q.known, ANSWER);
    assert_eq!(topic.detail, ANSWER);
    assert_eq!(topic.quote, LATER);
    assert_eq!(topic.fields["summary"], resolution()[2]["summary"]);
    let proof = q.answer.as_ref().unwrap();
    assert_eq!(proof["quote"], LATER);
    assert_eq!(proof["turn_id"], 18);
    assert_eq!(topic.fields["evidence"], *proof);
    let fact = topic
        .related
        .iter()
        .find(|f| f.entry_id == "e13-1")
        .unwrap();
    assert_eq!(fact.turn_id, 18);
    assert_eq!(fact.quote, LATER);
    assert_eq!(fact.text, resolution()[1]["text"]);
    assert!(fact.owner.is_empty());
    let timeline = topic.fields["timeline"].as_array().unwrap();
    let former = timeline
        .iter()
        .find(|row| row["turn_id"] == 13 && row["quote"] == PRIOR)
        .unwrap();
    let history = former["revisions"].as_array().unwrap();
    assert!(history.contains(&json!({"question_id":"q-1"})), "{former}");
    assert!(
        history.contains(&json!({"entry_id":"e13-1","text":FOLLOW_UP})),
        "{former}"
    );
}

#[test]
fn first_aid_replaces_the_deferral_and_its_action() {
    let mut live = deferred();
    let out = live.board(resolution());
    assert_eq!(statuses(&out), ["ok", "ok", "ok"], "{out}");
    check_answer(&live);
    let export = reload_and_export(&mut live);
    check_answer(&live);
    assert!(export.contains(ANSWER), "{export}");
}

#[test]
fn answer_only_preserves_manual_completion_and_reopening() {
    for reopen in [false, true] {
        let mut live = deferred();
        let id = "item-1/e13-1";
        assert!(tasks::toggle(&mut live.topics, id));
        if reopen {
            assert!(tasks::toggle(&mut live.topics, id));
        }
        let before = live.topics.memory["task_results"][id].clone();
        let ops = resolution();
        let reply = live.board(json!([ops[0], ops[2]]));
        assert_eq!(statuses(&reply), ["ok", "ok"]);
        reload_and_export(&mut live);
        assert_eq!(live.topics.memory["task_results"][id], before);
        let actions = tasks::context(&live.topics);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0]["text"], FOLLOW_UP);
        assert_eq!(actions[0]["outcome"].is_null(), reopen);
    }
}

#[test]
fn later_negative_answer_can_settle_the_same_deferred_question() {
    let mut live = deferred();
    live.transcript = live.transcript.replace(LATER, "nobody is available.");
    live.rows[3] = TranscriptTurn::new(18, "About the first aider, nobody is available.");
    let mut op = answer("q-1", 18, "nobody is available");
    op["state"] = json!("negative");
    apply(&mut live, op);
    let item = live.topic("item-1");
    assert!(matches!(item.status, TopicStatus::Deferred));
    assert_eq!(item.questions[0].state, AnswerState::Negative);
    assert_eq!(item.detail, "nobody is available");
    assert!(!item.fields.contains_key("summary"));
}

#[test]
fn stale_or_unrelated_evidence_cannot_lift_a_deferral() {
    for case in [
        "older",
        "same",
        "quote",
        "unknown",
        "manual",
        "legacy",
        "unrelated",
        "wrong_id",
        "provisional",
        "private",
        "stale",
    ] {
        let mut live = deferred();
        let base = live.rev("board_rev");
        let mut op = resolution()[0].clone();
        match case {
            "older" => op = answer("q-1", 12, "first aider"),
            "same" => op = answer("q-1", 13, PRIOR),
            "quote" => op["answer_quote"] = json!("Never said"),
            "unknown" => op["answer_turn_id"] = json!(99),
            "manual" => {
                live.topics.topics[0]
                    .fields
                    .insert("manual".into(), json!(true));
            }
            "legacy" => {
                live.topics.topics[0].fields.remove("manual");
            }
            "unrelated" => {
                op = json!({"op":"add_fact","topic_id":"item-1","kind":"observation","turn_id":14,"quote":"Posters","text":"Posters"})
            }
            "wrong_id" => op["question_id"] = json!("q-8"),
            "provisional" => {
                live.transcript = live
                    .transcript
                    .replace("[04:00] Ruth", "[04:00] Speaker 2 (?)")
            }
            "private" => live.rows[3].private_audio = true,
            "stale" => live.topics.topics[0].questions[0].known = "User revision".into(),
            _ => unreachable!(),
        }
        let before = json!(live.topics.topics);
        let reply = live.call(spec::BOARD, json!({"base_rev":base,"ops":[op]}));
        assert_ne!(reply["results"][0]["status"], "ok", "{case} {reply}");
        assert_eq!(json!(live.topics.topics), before, "{case}");
        if case == "stale" {
            assert_eq!(reply["results"][0]["status"], "stale");
        }
        if case == "provisional" {
            assert_eq!(reply["results"][0]["code"], "speaker_unconfirmed");
            op["speaker_independent"] = json!(true);
            apply(&mut live, op);
            assert_eq!(
                live.topic("item-1").questions[0].state,
                AnswerState::Answered
            );
        }
    }
}

#[test]
fn only_the_superseded_action_can_use_the_new_answer_before_topic_update() {
    let mut live = deferred();
    let other = apply(&mut live, json!({"op":"create_topic","title":"Posters"}));
    let other = other["topic_id"].as_str().unwrap();
    apply(
        &mut live,
        json!({"op":"add_fact","topic_id":other,"kind":"action",
        "turn_id":14,"quote":"Posters","text":"Put up the posters."}),
    );
    merge_topics(&mut live, other, "item-1");
    let ops = resolution();
    let early = live.board(json!([ops[1]]));
    assert_eq!(statuses(&early), ["invalid"]);
    apply(&mut live, ops[0].clone());
    reload_and_export(&mut live);
    let before = json!(live.topic("item-1"));
    let posters = live
        .topic("item-1")
        .related
        .iter()
        .find(|h| h.turn_id == 14)
        .unwrap();
    let mut unrelated = ops[1].clone();
    unrelated["replaces_entry_id"] = json!(posters.entry_id);
    let mut wrong_proof = ops[1].clone();
    wrong_proof["quote"] = json!("About the first aider");
    let rejected = live.board(json!([unrelated, wrong_proof]));
    assert_eq!(statuses(&rejected), ["invalid", "invalid"], "{rejected}");
    assert_eq!(rejected["results"][0]["code"], "not_accepted");
    assert_eq!(json!(live.topic("item-1")), before);
    apply(&mut live, ops[1].clone());
    apply(&mut live, ops[2].clone());
    merge::undo(&mut live.topics).unwrap();
    reload_and_export(&mut live);
    check_answer(&live);
    assert_eq!(live.topic(other).related[0].text, "Put up the posters.");
}

#[test]
fn shared_quotes_cannot_identify_a_single_follow_up() {
    for own_action in [false, true] {
        let mut live = deferral(own_action);
        let other = apply(&mut live, json!({"op":"create_topic","title":"Insurance"}));
        let other = other["topic_id"].as_str().unwrap();
        apply(
            &mut live,
            json!({"op":"add_fact","topic_id":other,"kind":"action",
        "turn_id":13,"quote":PRIOR,"text":"Confirm the insurance."}),
        );
        merge_topics(&mut live, other, "item-1");
        let ops = resolution();
        apply(&mut live, ops[0].clone());
        let item = live.topic("item-1");
        let actions: Vec<_> = item.related.iter().filter(|h| h.turn_id == 13).collect();
        assert_eq!(actions.len(), if own_action { 2 } else { 1 });
        assert_eq!(item.questions[0].state, AnswerState::Answered);
        let before = json!(item);
        let mut wrong = ops[1].clone();
        wrong["replaces_entry_id"] = json!(
            actions
                .iter()
                .find(|h| h.text == "Confirm the insurance.")
                .unwrap()
                .entry_id
        );
        let reply = live.board(json!([wrong]));
        assert_eq!(reply["results"][0]["code"], "not_accepted", "{reply}");
        if own_action {
            let reply = live.board(json!([ops[1]]));
            assert_eq!(reply["results"][0]["code"], "not_accepted", "{reply}");
        }
        assert_eq!(json!(live.topic("item-1")), before);
    }
}

#[test]
fn merged_question_can_replace_its_own_moved_action() {
    let mut live = deferred();
    let other = apply(&mut live, json!({"op":"create_topic","title":"Safety"}));
    let other = other["topic_id"].as_str().unwrap();
    live.fact(other, 14, "Posters", "Post the safety information.");
    live.fact(other, 14, "the tenth of March", "Publish by 10 March.");
    apply(
        &mut live,
        json!({"op":"update_topic","topic_id":other,"status":"deferred"}),
    );
    merge_topics(&mut live, "item-1", other);
    reload_and_export(&mut live);
    let id = live
        .topic(other)
        .related
        .iter()
        .find(|h| h.text == FOLLOW_UP)
        .unwrap()
        .entry_id
        .clone();
    assert_ne!(id, "e13-1");
    let mut ops = resolution();
    ops[1]["topic_id"] = json!(other);
    ops[1]["replaces_entry_id"] = json!(id);
    ops[2]["topic_id"] = json!(other);
    let reply = live.board(ops);
    assert_eq!(statuses(&reply), ["ok", "ok", "ok"], "{reply}");
    assert_eq!(reply["results"][1]["entry_id"], id);
    merge::undo(&mut live.topics).unwrap();
    reload_and_export(&mut live);
    let restored = live.topic("item-1");
    assert_eq!(restored.questions[0].state, AnswerState::Answered);
    assert!(
        restored
            .related
            .iter()
            .any(|h| h.entry_id == "e13-1" && h.quote == LATER)
    );
}

#[test]
fn undo_keeps_the_later_answer_and_the_original_deferral_history() {
    let mut live = deferred();
    let other = apply(&mut live, json!({"op":"create_topic","title":"Posters"}));
    let other = other["topic_id"].as_str().unwrap();
    live.fact(other, 14, "Posters", "Plan publicity.");
    let posters = json!(live.topic(other));
    let out = live.board(resolution());
    assert_eq!(statuses(&out), ["ok", "ok", "ok"], "{out}");
    assert_eq!(json!(live.topic(other)), posters);
    merge_topics(&mut live, "item-1", other);
    reload_and_export(&mut live);
    merge::undo(&mut live.topics).unwrap();
    reload_and_export(&mut live);
    check_answer(&live);
    assert_eq!(live.topic(other).related.len(), 1);
    assert!(live.topic(other).questions.is_empty());
}
