//! Splits replace a topic, merges are permanent, and boards from versions that
//! could undo a merge still open.
use super::*;

const PLAN: &str = "[00:01] Ada · We ordered 40 trays of salmon\n\
[00:05] Ben · Who brings the rice? Who chairs?\n\
[00:09] Ada · Let's come back to who chairs. I will ask HR\n\
[00:12] Ben · Ben brings the rice on Friday\n\
[00:15] Ada · Delivery costs 120 euro\n\
[00:18] Ada · It costs 150 euro after all\n\
[00:20] Ben · The venue is close";

/// A topic that covers the food, its costs and a deferred question.
fn plan() -> (Live, String, [String; 3]) {
    let mut live = Live::new(PLAN);
    let id = party(&mut live);
    let food = live.fact(&id, 1, "40 trays", "Salmon ordered");
    let cost = live.fact(&id, 5, "120 euro", "Delivery costs 120 euro");
    let reply = live.board(json!([
        {"op":"add_fact","topic_id":id,"replaces_entry_id":cost,"kind":"observation",
            "text":"Delivery costs 150 euro","turn_id":6,"quote":"150 euro"},
        {"op":"open_question","topic_id":id,"text":"Who brings the rice?","intent":"rice","turn_ids":[2]},
        {"op":"open_question","topic_id":id,"text":"Who chairs?","intent":"chair","turn_ids":[2]},
        {"op":"update_question","question_id":"q-2","state":"deferred","known":"Ask HR",
            "answer_turn_id":3,"answer_quote":"come back to who chairs"},
        {"op":"add_fact","topic_id":id,"kind":"action","text":"Ask HR who chairs","turn_id":3,
            "quote":"I will ask HR","follow_up_question_id":"q-2"},
        {"op":"update_question","question_id":"q-1","state":"answered","answer":"Ben",
            "answer_turn_id":4,"answer_quote":"Ben brings the rice"},
        {"op":"update_topic","topic_id":id,"summary":"Food and costs"}
    ]));
    assert_eq!(statuses(&reply), ["ok"; 7], "{reply}");
    let ask = reply["results"][4]["entry_id"].as_str().unwrap().into();
    (live, id, [food, cost, ask])
}

/// Turn and quote of every timeline row.
fn rows(live: &Live, id: &str) -> Value {
    merge::timeline(live.topic(id))
        .map(|v| json!([v["turn_id"], v["quote"]]))
        .collect()
}

#[test]
fn a_split_replaces_the_topic_and_shares_out_everything() {
    let (mut live, id, [food, cost, ask]) = plan();
    let before = live.topic(&id).clone();
    let task = format!("{id}/{ask}");
    live.topics.memory["task_results"][&task] = json!({"manual":true,"outcome":"completed"});
    live.topics.memory["history"] = json!([
        {"id":id,"intent":"chair","text":"Who could chair?"},
        {"id":id,"intent":"x","question_intent":"rice","text":"Ask about rice"},
        {"id":id,"intent":"y","source":{"turn_id":6},"text":"Ask about 150 euro"},
        {"id":id,"intent":"z","source_turn_ids":[1],"text":"Ask about salmon"},
        {"id":id,"intent":"w","text":"Something else"}]);
    live.topics.memory["pins"] = json!([{"id":id,"intent":"chair","text":"Who could chair?"}]);
    let [meal, costs, chair] = split(
        &mut live,
        &id,
        [
            ("Food", json!([food, "q-1"])),
            ("Costs", json!([cost])),
            ("Chair", json!(["q-2", ask])),
        ],
    );
    let ids = live.topics.topics.iter().map(topic_key).collect::<Vec<_>>();
    assert_eq!(ids, [meal.clone(), costs.clone(), chair.clone()]);
    assert!(!ids.contains(&id));
    // Every item moved once, with its ID and its earlier reading.
    let listed = |topics: &[crate::store::Topic]| {
        let facts = topics.iter().flat_map(|t| &t.related);
        let mut facts = facts.map(|h| json!(h).to_string()).collect::<Vec<_>>();
        facts.sort();
        facts
    };
    assert_eq!(
        listed(&live.topics.topics),
        listed(std::slice::from_ref(&before))
    );
    assert_eq!(live.topic(&costs).related[0].superseded[0].turn_id, 5);
    for (id, question) in [(&meal, "q-1"), (&chair, "q-2")] {
        let asked = &live.topic(id).questions;
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].question_id, question);
    }
    // Each topic lists its own evidence. All rows are still there.
    assert_eq!(
        rows(&live, &costs),
        json!([[5, "120 euro"], [6, "150 euro"]])
    );
    assert_eq!(live.topic(&costs).fields["evidence"]["quote"], "150 euro");
    let all = live.topics.topics.iter().flat_map(merge::timeline);
    let all = all.cloned().collect::<Vec<_>>();
    for row in merge::timeline(&before) {
        assert!(all.iter().any(|v| merge::same_source(v, row)), "{row}");
    }
    for topic in &live.topics.topics {
        let facts = topic.related.iter();
        for h in facts.filter(|h| h.kind != crate::store::Kind::Question) {
            assert!(merge::timeline(topic).any(|row| merge::cites(h, row)));
        }
        assert!(!topic.fields.contains_key("summary"));
        assert_eq!(topic.fields["automatic_title"], true);
    }
    // Hints follow their subject. The first topic gets the rest.
    let homes = opportunities::history(&live.topics).iter();
    let homes = homes.map(|row| row["id"].as_str().unwrap());
    assert_eq!(
        homes.collect::<Vec<_>>(),
        [&chair, &meal, &costs, &meal, &meal]
    );
    assert_eq!(live.topics.memory["pins"][0]["id"], chair.as_str());
    assert_eq!(merge::successor(&live.topics, &id), meal);
    // The task keeps its result under its first ID.
    let tasks = tasks::context(&live.topics);
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["id"], task.as_str());
    assert_eq!(tasks[0]["outcome"], "completed");
    // The old ID is no address for new facts, and nothing else gets it.
    reopen(&mut live);
    let reply = live.board(json!([
        {"op":"add_fact","topic_id":id,"kind":"observation","text":"Close","turn_id":7,"quote":"close"},
        {"op":"create_topic","title":"Venue"}]));
    assert_eq!(reply["results"][0]["code"], "unknown_topic");
    assert_ne!(reply["results"][1]["topic_id"], id.as_str());
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
    assert_eq!(live.topic(&costs).related.len(), 1);
}

#[test]
fn a_split_follow_up_is_settled_by_an_answer_in_another_topic() {
    let (mut live, id, [food, cost, ask]) = plan();
    let [_, people] = split(
        &mut live,
        &id,
        [
            ("Food", json!([food, cost, ask, "q-1"])),
            ("People", json!(["q-2"])),
        ],
    );
    let reply = live.board(
        json!([{"op":"update_question","question_id":"q-2","state":"answered",
        "answer":"Ben","answer_turn_id":4,"answer_quote":"Ben brings the rice"}]),
    );
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert_eq!(reply["results"][0]["topic_id"], people.as_str());
    assert_eq!(tasks::context(&live.topics)[0]["outcome"], "completed");
}

#[test]
fn a_split_has_to_give_every_item_exactly_one_topic() {
    let (mut live, id, [food, cost, ask]) = plan();
    let before = json!(live.topics);
    let all = json!([food, cost, ask, "q-1", "q-2"]);
    let part = |title: &str, ids: Value| json!({"title":title,"entry_ids":ids});
    for (parts, code, detail) in [
        (
            vec![part("A", all.clone())],
            "two_topics_required",
            "two new topics",
        ),
        (
            vec![part("A", all.clone()), part("B", json!([]))],
            "empty_topic",
            "“B”",
        ),
        (
            vec![part("A", all.clone()), part("B", json!([cost]))],
            "duplicate_entry",
            cost.as_str(),
        ),
        (
            vec![
                part("A", json!([food, food])),
                part("B", json!([cost, ask, "q-1", "q-2"])),
            ],
            "duplicate_entry",
            food.as_str(),
        ),
        (
            vec![
                part("A", json!([food, cost])),
                part("B", json!([ask, "q-2"])),
            ],
            "unassigned_entries",
            "q-1 (Who brings the rice?)",
        ),
        // One refusal tells an agent without IDs everything it needs.
        (
            vec![part("A", json!(["e9-9"])), part("B", json!(["q-2"]))],
            "unknown_entry",
            "(Salmon ordered)",
        ),
        (
            vec![
                part("A", json!([food])),
                part("a", json!([cost, ask, "q-1", "q-2"])),
            ],
            "duplicate_title",
            "title",
        ),
    ] {
        let reply = live.board(json!([{"op":"split_topic","source_topic_id":id,"topics":parts}]));
        let result = &reply["results"][0];
        assert_eq!(result["code"], code, "{result}");
        let message = result["message"].as_str().unwrap();
        assert!(message.contains(detail), "{message}");
        assert_eq!(json!(live.topics), before, "{code}");
    }
    // The earlier contract would have left the old topic in place.
    let reply = live.board(json!([{"op":"split_topic","source_topic_id":id,
        "new_title":"Food","move_entry_ids":[food]}]));
    assert_eq!(reply["results"][0]["code"], "invalid_params");
    assert_eq!(json!(live.topics), before);
}

#[test]
fn a_split_respects_newer_changes_and_topics_of_the_user() {
    let (mut live, id, [food, cost, ask]) = plan();
    let op = json!([{"op":"split_topic","source_topic_id":id,"topics":[
        {"title":"Food","entry_ids":[food, "q-1"]},
        {"title":"Costs","entry_ids":[cost, ask, "q-2"]}]}]);
    let base = live.rev("board_rev");
    live.board(
        json!([{"op":"add_fact","topic_id":id,"replaces_entry_id":cost,"kind":"observation",
        "text":"Delivery is free","turn_id":7,"quote":"close"}]),
    );
    let reply = live.call(spec::BOARD, json!({"base_rev":base,"ops":op}));
    assert_eq!(statuses(&reply), ["stale"], "{reply}");
    live.topics.topics[0].fields.remove("automatic_title");
    let reply = live.board(op.clone());
    assert_eq!(reply["results"][0]["code"], "user_topic");
    // The user can ask for it.
    let rev = live.rev("board_rev");
    let call = ToolCall {
        thread_id: "thread".into(),
        turn_id: "turn".into(),
        call_id: "command".into(),
        namespace: Some(NAMESPACE.into()),
        tool: spec::BOARD.into(),
        arguments: json!({"base_rev":rev,"ops":op}),
        supported_result_format: None,
    };
    let out = live.lend(|engine, m| {
        m.private_command = true;
        engine.call(m, &call)
    });
    assert_eq!(statuses(&out.reply), ["ok"], "{}", out.reply);
    assert_eq!(live.topics.topics.len(), 2);
}

#[test]
fn a_split_of_a_parked_topic_parks_only_the_deferred_question() {
    let (mut live, id, [food, cost, ask]) = plan();
    let reply = live.board(json!([{"op":"update_topic","topic_id":id,"status":"deferred"}]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    let ids = split(
        &mut live,
        &id,
        [
            ("Rice", json!(["q-1"])),
            ("Costs", json!([food, cost])),
            ("Chair", json!(["q-2", ask])),
        ],
    );
    for (id, status) in ids.iter().zip(["covered", "open", "deferred"]) {
        let topic = live.topic(id);
        assert_eq!(json!(topic.status), status);
        assert_eq!(topic.fields["progress"], status);
    }
}

/// Two facts cite one caption. After an edit one of them gets another quote.
#[test]
fn a_requoted_fact_keeps_its_own_evidence_through_a_split() {
    for older in [false, true] {
        for requoted in [0, 1] {
            let mut live = Live::new(PLAN);
            let id = party(&mut live);
            let facts = ["Salmon ordered", "The order is large"]
                .map(|text| live.fact(&id, 1, "40 trays", text));
            live.rows[0].edit_wording("We ordered forty trays".into());
            let reply = live.board(json!([{"op":"revise_source","topic_id":id,
                "entry_id":facts[requoted],"turn_id":1,"quote":"forty trays","reanchor":true}]));
            assert_eq!(statuses(&reply), ["ok"], "{reply}");
            assert_eq!(
                rows(&live, &id),
                json!([[1, "40 trays"], [1, "forty trays"]])
            );
            if older {
                // Older versions left the second row out.
                let rows = live.topics.topics[0].fields.get_mut("timeline").unwrap();
                rows.as_array_mut().unwrap().pop();
            }
            let ids = split(
                &mut live,
                &id,
                [("A", json!([facts[0]])), ("B", json!([facts[1]]))],
            );
            for (n, id) in ids.iter().enumerate() {
                let quote = ["40 trays", "forty trays"][usize::from(n == requoted)];
                let case = format!("{older} {requoted} {n}");
                assert_eq!(rows(&live, id), json!([[1, quote]]), "{case}");
                let topic = live.topic(id);
                assert_eq!(topic.fields["evidence"]["quote"], quote, "{case}");
                assert_eq!(topic.fields["evidence"]["index"], 0, "{case}");
                assert_eq!(topic.quote, quote, "{case}");
            }
        }
    }
}

#[test]
fn requoting_facts_to_the_same_words_lists_them_once() {
    let mut live = Live::new(PLAN);
    let id = party(&mut live);
    let facts = [("40 trays", "Salmon ordered"), ("salmon", "It is fish")]
        .map(|(quote, text)| live.fact(&id, 1, quote, text));
    live.rows[0].edit_wording("We ordered forty".into());
    for entry in facts {
        let reply = live.board(json!([{"op":"revise_source","topic_id":id,
            "entry_id":entry,"turn_id":1,"quote":"forty","reanchor":true}]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
    }
    assert_eq!(rows(&live, &id), json!([[1, "forty"]]));
}

#[test]
fn context_rows_stay_with_the_evidence_around_them() {
    let (mut live, id, [food, cost, ask]) = plan();
    let list = live.topics.topics[0].fields.get_mut("timeline").unwrap();
    let list = list.as_array_mut().unwrap();
    for (turn, quote) in [(6, "after all"), (7, "venue")] {
        list.push(json!({"turn_id":turn,"index":turn - 1,"quote":quote}));
    }
    let [_, costs] = split(
        &mut live,
        &id,
        [
            ("Food", json!([food, ask, "q-1", "q-2"])),
            ("Costs", json!([cost])),
        ],
    );
    assert_eq!(
        rows(&live, &costs),
        json!([
            [5, "120 euro"],
            [6, "150 euro"],
            [6, "after all"],
            [7, "venue"]
        ])
    );
}

#[test]
fn facts_saved_without_ids_can_be_split() {
    let mut live = Live::new(PLAN);
    live.topics = serde_json::from_value(
        json!({"topics":[{"id":"old","title":"Old","status":"open","automatic_title":true,"related":[
            {"kind":"action","text":"Order salmon","turn_id":1,"quote":"40 trays"},
            {"kind":"observation","text":"Costs 120 euro","turn_id":5,"quote":"120 euro"}]}],
        "memory":{"task_results":{"old/1-0":{"manual":true,"outcome":"completed"}}}}),
    )
    .unwrap();
    live.header();
    let ids = live.topics.topics[0].related.iter();
    let ids = ids.map(|h| h.entry_id.clone()).collect::<Vec<_>>();
    assert_eq!(ids, ["e1-0", "e5-1"]);
    let [salmon, _] = split(
        &mut live,
        "old",
        [("Salmon", json!([ids[0]])), ("Costs", json!([ids[1]]))],
    );
    assert_eq!(tasks::context(&live.topics)[0]["outcome"], "completed");
    assert_eq!(rows(&live, &salmon), json!([[1, "40 trays"]]));
}

#[test]
fn a_former_title_does_not_lead_to_a_part_of_its_topic() {
    let (mut live, id, [food, cost, ask]) = plan();
    let made = live.board(json!([{"op":"create_topic","title":"Budget"},
        {"op":"create_topic","title":"Other"}]));
    let [budget, other] = [0, 1].map(|i| made["results"][i]["topic_id"].as_str().unwrap());
    live.board(json!([{"op":"merge_topics","source_topic_ids":[budget],"target_topic_id":id}]));
    assert_eq!(
        merge::alias(&live.topics.memory, "budget").as_deref(),
        Some(id.as_str())
    );
    let [meal, costs] = split(
        &mut live,
        &id,
        [
            ("Food", json!([food, ask, "q-1", "q-2"])),
            ("Budget", json!([cost])),
        ],
    );
    assert!(merge::alias(&live.topics.memory, "budget").is_none());
    // Threads of both old topics continue in the first new one.
    assert_eq!(merge::successor(&live.topics, budget), meal);
    let reply = live.board(json!([
        {"op":"create_topic","title":"budget"},
        {"op":"merge_topics","source_topic_ids":[meal],"target_topic_id":other}]));
    assert_eq!(reply["results"][0]["topic_id"], costs.as_str());
    assert_eq!(merge::successor(&live.topics, &id), other);
}

#[test]
fn a_question_merged_from_two_wordings_moves_as_one() {
    let mut live = Live::new(PLAN);
    let id = party(&mut live);
    let other = live.board(json!([{"op":"create_topic","title":"Other"}]));
    let other = other["results"][0]["topic_id"].as_str().unwrap();
    let salmon = live.fact(&id, 1, "40 trays", "Salmon ordered");
    for (topic, text) in [
        (id.as_str(), "Who brings the rice?"),
        (other, "who brings  the rice"),
    ] {
        let reply = live.board(json!([{"op":"open_question","topic_id":topic,"text":text,
            "intent":"rice","turn_ids":[2]}]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
    }
    merge::combine(&mut live.topics, other, &id).unwrap();
    assert_eq!(live.topic(&id).questions.len(), 1);
    let [_, rice] = split(
        &mut live,
        &id,
        [("Fish", json!([salmon])), ("Rice", json!(["q-1"]))],
    );
    assert_eq!(live.topic(&rice).questions[0].question_id, "q-1");
    assert!(!rows(&live, &rice).as_array().unwrap().is_empty());
    // The ID of the folded question still reaches it.
    let (at, _) = question(&live.topics, "q-2").unwrap();
    assert_eq!(topic_key(&live.topics.topics[at]), rice);
}

#[test]
fn the_agent_sees_settled_questions_and_no_useless_recommendation() {
    let (mut live, id, _) = plan();
    let state = live.call(spec::GET_STATE, json!({"topic_id":id}));
    let settled = state["topics"][0]["settled_questions"].as_array().unwrap();
    let settled = settled.iter().map(|q| &q["question_id"]);
    assert_eq!(settled.collect::<Vec<_>>(), ["q-1", "q-2"]);
    let fact = live.topics.topics[0].related[0].clone();
    for n in 0..board::SPLIT_FACTS {
        let mut fact = fact.clone();
        fact.entry_id = format!("e1-{}", 100 + n);
        live.topics.topics[0].related.push(fact);
    }
    for user in [false, true] {
        let topic = &mut live.topics.topics[0];
        topic.fields.insert("automatic_title".into(), json!(!user));
        let reply = live.board(json!([{"op":"create_topic","title":format!("T{user}")}]));
        assert_eq!(reply["split_recommended"].is_null(), user);
    }
}

#[test]
fn a_board_with_an_undo_journal_opens_without_it() {
    let mut saved: Value = serde_json::from_str(LEGACY_MERGE).unwrap();
    // A chained merge, a rename and the links of later versions.
    let mut first = saved["memory"]["merges"][0].clone();
    first["from"] = json!("z");
    first["to"] = json!("a");
    first["source"] = json!({"title":"Zero","status":"open"});
    let journal = saved["memory"]["merges"].as_array_mut().unwrap();
    journal[0]["previous_title"] = json!("Before");
    journal[0]["new_title"] = json!("B");
    journal[0]["traced"] = json!(true);
    journal[0]["shared"] = json!([[1, {"entry_id":"e3-0"}]]);
    journal.insert(0, first);
    journal.push(json!("damaged"));
    let rows = saved["topics"][0]["timeline"].as_array_mut().unwrap();
    rows[1]["merged_from"] = json!([["a", 0, false]]);
    rows[1]["revisions"] = json!(["X"]);
    let mut twin = rows[1].clone();
    twin["merged_from"] = json!([["a", 1, true]]);
    twin["revisions"] = json!(["Y"]);
    rows.insert(2, twin);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("topics.json"), saved.to_string()).unwrap();
    let mut live = Live::new(LECTURE);
    live.topics = crate::store::topics(dir.path()).unwrap();
    merge::retire_journal(&mut live.topics);
    let text = json!(live.topics).to_string();
    for old in ["\"merges\"", "merged_from", "traced", "shared", "Opening"] {
        assert!(!text.contains(old), "{old}");
    }
    assert_eq!(
        texts(&live, "b"),
        ["Opened in 1921", "Ben read 1923", "No date yet"]
    );
    let rows = live.topic("b").fields["timeline"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1]["revisions"], json!(["X", "Y"]));
    // Old IDs and titles still lead to the topic.
    for id in ["a", "z"] {
        assert_eq!(merge::canonical(&live.topics, id), "b");
    }
    for title in ["a", "zero", "before"] {
        let id = merge::alias(&live.topics.memory, title);
        assert_eq!(id.as_deref(), Some("b"), "{title}");
    }
    // Opening it again changes nothing.
    let before = json!(live.topics);
    reopen(&mut live);
    merge::retire_journal(&mut live.topics);
    assert_eq!(json!(live.topics), before);
    let [opened, _] = split(
        &mut live,
        "b",
        [
            ("Opening", json!(["e3-0", "e1-2"])),
            ("Ben", json!(["e4-1"])),
        ],
    );
    assert_eq!(live.topic(&opened).related.len(), 2);
    // Damaged or unexpected values never stop a meeting from opening.
    for memory in [
        json!(null),
        json!([]),
        json!("x"),
        json!({"merges":7}),
        json!({"merges":[{}]}),
    ] {
        let mut board: MeetingTopics =
            serde_json::from_value(json!({"topics":[],"memory":memory})).unwrap();
        merge::retire_journal(&mut board);
    }
}

#[test]
fn damaged_rows_do_not_stop_a_board_from_opening() {
    let mut board: MeetingTopics = serde_json::from_value(json!({"topics":[
        {"id":"a","title":"A","status":"open","automatic_title":true,"timeline":[
            {"turn_id":1,"index":0,"quote":"Yes","merged_from":[]}, 7, 7, "x", "x", null, null]},
        {"id":"b","title":"B","status":"open","timeline":[7, 7]}]}))
    .unwrap();
    merge::retire_journal(&mut board);
    let rows = merge::timeline(&board.topics[0]).collect::<Vec<_>>();
    assert_eq!(rows, [&json!({"turn_id":1,"index":0,"quote":"Yes"})]);
    merge::combine(&mut board, "a", "b").unwrap();
    assert_eq!(
        merge::timeline(&board.topics[0]).last().unwrap()["quote"],
        "Yes"
    );
}

#[test]
fn a_reworded_question_needs_no_second_id_in_a_split() {
    // Older versions left the first wording on the board.
    for older in [false, true] {
        let mut live = Live::new(PLAN);
        let id = party(&mut live);
        let salmon = live.fact(&id, 1, "40 trays", "Salmon ordered");
        for (text, turn) in [
            ("Who brings the rice?", 2),
            ("Who takes care of the rice?", 4),
        ] {
            let reply = live.board(json!([{"op":"open_question","topic_id":id,"text":text,
                "intent":"rice","turn_ids":[turn]}]));
            assert_eq!(statuses(&reply), ["ok"], "{reply}");
        }
        let question = crate::store::Kind::Question;
        let related = &mut live.topics.topics[0].related;
        assert_eq!(related.iter().filter(|h| h.kind == question).count(), 1);
        if older {
            let mut entry = related.iter().find(|h| h.kind == question).unwrap().clone();
            entry.entry_id = "e2-9".into();
            entry.turn_id = 2;
            entry.text = "Who brings the rice?".into();
            related.push(entry);
        }
        let state = live.call(spec::GET_STATE, json!({"topic_id":id}));
        assert_eq!(state["topics"][0]["facts"].as_array().unwrap().len(), 1);
        let [_, rice] = split(
            &mut live,
            &id,
            [("Fish", json!([salmon])), ("Rice", json!(["q-1"]))],
        );
        assert_eq!(live.topic(&rice).related.len(), 1 + usize::from(older));
    }
}

#[test]
fn get_state_lists_every_item_that_a_split_needs() {
    let (mut live, id, [food, cost, ask]) = plan();
    // A question that only the board of an older version knows.
    let mut lone = live.topics.topics[0].related[0].clone();
    lone.kind = crate::store::Kind::Question;
    lone.entry_id = "e7-9".into();
    lone.text = "How close?".into();
    lone.turn_id = 7;
    live.topics.topics[0].related.push(lone);
    let state = live.call(spec::GET_STATE, json!({"topic_id":id}));
    let facts = state["topics"][0]["facts"].as_array().unwrap().iter();
    let facts = facts.map(|h| h["entry_id"].as_str().unwrap());
    assert_eq!(facts.collect::<Vec<_>>(), [&food, &cost, &ask, "e7-9"]);
}

#[test]
fn a_merge_suggestion_follows_the_part_with_its_subject() {
    let (mut live, id, [food, cost, ask]) = plan();
    let made = live.board(json!([{"op":"create_topic","title":"Budget"}]));
    let budget = made["results"][0]["topic_id"].as_str().unwrap().to_owned();
    let mut hint = hint_from(
        &json!({"kind":"suggest","topic":budget,"text":"Combine costs",
        "intent":"combine","source_turn_ids":[6],"operation":"merge_topics","targets":[id,budget]}),
    )
    .unwrap();
    opportunities::record(&mut live.topics, &mut hint, 0, None, Stage::Live);
    live.hints.push(hint);
    live.topics.memory["merge_offer"] = json!([id, budget]);
    let [_, costs] = split(
        &mut live,
        &id,
        [
            ("Food", json!([food, ask, "q-1", "q-2"])),
            ("Costs", json!([cost])),
        ],
    );
    let row = &opportunities::history(&live.topics)[0];
    assert_eq!(row["targets"], json!([costs, budget]));
    assert_eq!(live.hints[0].merge_targets, [costs.clone(), budget.clone()]);
    assert!(live.topics.memory["merge_offer"].is_null());
    let reply = live.board(json!([{"op":"merge_topics","source_topic_ids":[costs],
        "target_topic_id":budget}]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert_eq!(
        opportunities::history(&live.topics)[0]["state"],
        "addressed"
    );
    assert!(live.hints[0].hidden);
}

#[test]
fn a_hint_follows_its_question_through_a_merge_and_a_split() {
    for key in ["question_intent", "intent"] {
        let mut live = Live::new(PLAN);
        let id = party(&mut live);
        let other = live.board(json!([{"op":"create_topic","title":"Other"}]));
        let other = other["results"][0]["topic_id"].as_str().unwrap().to_owned();
        let salmon = live.fact(&id, 1, "40 trays", "Salmon ordered");
        for (topic, intent) in [(&id, "rice"), (&other, "side-dish")] {
            let reply = live.board(json!([{"op":"open_question","topic_id":topic,
                "text":"Who brings the rice?","intent":intent,"turn_ids":[2]}]));
            assert_eq!(statuses(&reply), ["ok"], "{reply}");
        }
        let mut row = json!({"id":other,"intent":"ask","text":"Ask about rice"});
        row[key] = json!("side-dish");
        live.topics.memory["history"] = json!([row]);
        merge::combine(&mut live.topics, &other, &id).unwrap();
        let [_, rice] = split(
            &mut live,
            &id,
            [("Fish", json!([salmon])), ("Rice", json!(["q-1"]))],
        );
        let row = &opportunities::history(&live.topics)[0];
        assert_eq!(row["id"], rice.as_str(), "{key}");
        assert!(opportunities::linked_question(&live.topics, row).is_some());
    }
}

#[test]
fn a_split_restores_missing_evidence_of_earlier_readings() {
    let (mut live, id, [food, cost, ask]) = plan();
    let rows_of = live.topics.topics[0].fields.get_mut("timeline").unwrap();
    rows_of
        .as_array_mut()
        .unwrap()
        .retain(|v| v["turn_id"] != 5);
    let [_, costs] = split(
        &mut live,
        &id,
        [
            ("Food", json!([food, ask, "q-1", "q-2"])),
            ("Costs", json!([cost])),
        ],
    );
    assert_eq!(
        rows(&live, &costs),
        json!([[5, "120 euro"], [6, "150 euro"]])
    );
    assert_eq!(live.topic(&costs).fields["evidence"]["quote"], "150 euro");
}

#[test]
fn a_revised_action_keeps_its_question_in_another_topic() {
    for named in [true, false] {
        let (mut live, id, [food, cost, ask]) = plan();
        let [todo, _] = split(
            &mut live,
            &id,
            [
                ("Food", json!([food, cost, ask, "q-1"])),
                ("People", json!(["q-2"])),
            ],
        );
        let mut revise = json!({"op":"add_fact","topic_id":todo,"replaces_entry_id":ask,
            "kind":"action","text":"Ask HR today who chairs","turn_id":3,"quote":"I will ask HR"});
        if named {
            revise["follow_up_question_id"] = json!("q-2");
        }
        let reply = live.board(json!([revise]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        let link = &reply["results"][0]["follow_up_question_id"];
        assert_eq!(*link, if named { json!("q-2") } else { Value::Null });
        let reply = live.board(
            json!([{"op":"update_question","question_id":"q-2","state":"answered",
            "answer":"Ben","answer_turn_id":4,"answer_quote":"Ben brings the rice"}]),
        );
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        let done = tasks::context(&live.topics)[0]["outcome"] == "completed";
        assert_eq!(done, named);
    }
    // An action without that link cannot gain one to another topic.
    let (mut live, id, [food, cost, ask]) = plan();
    let [todo, _] = split(
        &mut live,
        &id,
        [
            ("Food", json!([food, cost, ask, "q-1"])),
            ("People", json!(["q-2"])),
        ],
    );
    let reply = live.board(json!([{"op":"add_fact","topic_id":todo,"kind":"action",
        "text":"Call the venue","turn_id":7,"quote":"venue","follow_up_question_id":"q-2"}]));
    assert!(
        reply["results"][0]["follow_up_question_id"].is_null(),
        "{reply}"
    );
}

#[test]
fn an_action_that_was_replaced_keeps_its_result() {
    for merged in [false, true] {
        let (mut live, id, [food, cost, ask]) = plan();
        let task = format!("{id}/{ask}");
        live.topics.memory["task_results"][&task] = json!({"manual":true,"outcome":"completed"});
        let reply = live.board(
            json!([{"op":"add_fact","topic_id":id,"replaces_entry_id":ask,
            "kind":"observation","text":"The venue chairs","turn_id":7,"quote":"venue"}]),
        );
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        let home = if merged {
            let made = live.board(json!([{"op":"create_topic","title":"Other"}]));
            let other = made["results"][0]["topic_id"].as_str().unwrap().to_owned();
            merge::combine(&mut live.topics, &id, &other).unwrap();
            other
        } else {
            let [_, people] = split(
                &mut live,
                &id,
                [
                    ("Food", json!([food, cost, "q-1"])),
                    ("People", json!([ask, "q-2"])),
                ],
            );
            people
        };
        let facts = live.topic(&home).related.iter();
        let entry = facts
            .clone()
            .find(|h| h.turn_id == 7)
            .unwrap()
            .entry_id
            .clone();
        live.rows[6].edit_wording("It is close".into());
        let reply = live.board(
            json!([{"op":"revise_source","topic_id":home,"entry_id":entry,
            "turn_id":7,"quote":"It is close","retract":true}]),
        );
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        let tasks = tasks::context(&live.topics);
        assert_eq!(tasks[0]["id"], task.as_str(), "{merged}");
        assert_eq!(tasks[0]["outcome"], "completed", "{merged}");
    }
}

#[test]
fn equal_facts_that_replaced_different_actions_stay_apart() {
    for other in ["Ben", "Ada"] {
        let mut live = Live::new(PLAN);
        let [a, b] = ["Food", "People"].map(|title| {
            let reply = live.board(json!([{"op":"create_topic","title":title}]));
            reply["results"][0]["topic_id"].as_str().unwrap().to_owned()
        });
        let mut asks = Vec::new();
        for (topic, owner) in [(&a, "Ada"), (&b, other)] {
            let reply = live.board(
                json!([{"op":"add_fact","topic_id":topic,"kind":"action","text":"Ask HR",
                "owner":owner,"turn_id":3,"quote":"I will ask HR"}]),
            );
            assert_eq!(statuses(&reply), ["ok"], "{reply}");
            asks.push(reply["results"][0]["entry_id"].as_str().unwrap().to_owned());
        }
        assert!(tasks::toggle(&mut live.topics, &format!("{a}/{}", asks[0])));
        for (topic, ask) in [(&a, &asks[0]), (&b, &asks[1])] {
            live.board(
                json!([{"op":"add_fact","topic_id":topic,"replaces_entry_id":ask,
                "kind":"observation","text":"The venue asks","turn_id":7,"quote":"venue"}]),
            );
        }
        merge::combine(&mut live.topics, &b, &a).unwrap();
        live.rows[6].edit_wording("It is close".into());
        let entries = live.topic(&a).related.iter().map(|h| h.entry_id.clone());
        for entry in entries.collect::<Vec<_>>() {
            let reply = live.board(json!([{"op":"revise_source","topic_id":a,"entry_id":entry,
                "turn_id":7,"quote":"It is close","retract":true}]));
            assert_eq!(statuses(&reply), ["ok"], "{reply}");
        }
        let facts = live.topic(&a).related.iter();
        let owners = facts.map(|h| h.owner.as_str()).collect::<Vec<_>>();
        let tasks = tasks::context(&live.topics);
        let done = tasks.iter().map(|t| t["outcome"] == "completed");
        let done = done.collect::<Vec<_>>();
        if other == "Ben" {
            assert_eq!((owners, done), (vec!["Ada", "Ben"], vec![true, false]));
        } else {
            assert_eq!((owners, done), (vec!["Ada"], vec![true]));
        }
    }
}

#[test]
fn a_merge_suggestion_follows_a_topic_merged_before_the_split() {
    // A pinned card can also come from a board without its history.
    for case in 0..8 {
        let [chained, recorded, batched] = [1, 2, 4].map(|bit| case & bit != 0);
        let (mut live, id, [food, cost, ask]) = plan();
        let made = live.board(json!([{"op":"create_topic","title":"Budget"},
            {"op":"create_topic","title":"Prices"}]));
        let [budget, prices] = [0, 1].map(|i| {
            let id = made["results"][i]["topic_id"].as_str().unwrap();
            id.to_owned()
        });
        let named = if chained { &prices } else { &id };
        let mut hint = hint_from(&json!({"kind":"suggest","topic":budget,
            "text":"Combine costs","intent":"combine","source_turn_ids":[6],
            "operation":"merge_topics","targets":[named,budget]}))
        .unwrap();
        hint.pinned = true;
        if recorded {
            opportunities::record(&mut live.topics, &mut hint, 0, None, Stage::Live);
        }
        live.topics.memory["pins"] = json!([crate::desktop::assistant::snapshot(&hint)]);
        live.hints.push(hint);
        if chained {
            let reply = live.board(json!([{"op":"merge_topics","source_topic_ids":[prices],
                "target_topic_id":id}]));
            assert_eq!(statuses(&reply), ["ok"], "{reply}");
        }
        let food = json!([food, ask, "q-1", "q-2"]);
        if batched {
            let reply = live.board(json!([
                {"op":"split_topic","source_topic_id":id,"topics":[
                    {"title":"Food","entry_ids":food},
                    {"title":"Costs","entry_ids":[cost],"ref":"costs"}]},
                {"op":"merge_topics","source_topic_ids":["costs"],"target_topic_id":budget}]));
            assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
        } else {
            let parts = [("Food", food), ("Costs", json!([cost]))];
            let [_, costs] = split(&mut live, &id, parts);
            let targets = json!([costs, budget]);
            assert_eq!(live.topics.memory["pins"][0]["targets"], targets);
            assert_eq!(json!(live.hints[0].merge_targets), targets);
            if recorded {
                let row = &opportunities::history(&live.topics)[0];
                assert_eq!(row["targets"], targets);
            }
            assert!(!live.hints[0].hidden);
            let reply = live.board(json!([{"op":"merge_topics","source_topic_ids":[costs],
                "target_topic_id":budget}]));
            assert_eq!(statuses(&reply), ["ok"], "{reply}");
        }
        assert_eq!(live.topics.memory["pins"], json!([]));
        assert!(live.hints[0].hidden && !live.hints[0].pinned);
        if recorded {
            let row = &opportunities::history(&live.topics)[0];
            assert_eq!(row["state"], "addressed");
        }
    }
}

#[test]
fn a_folded_question_keeps_its_older_board_entry() {
    let mut live = Live::new(PLAN);
    let id = party(&mut live);
    let made = live.board(json!([{"op":"create_topic","title":"Other"}]));
    let other = made["results"][0]["topic_id"].as_str().unwrap().to_owned();
    let salmon = live.fact(&id, 1, "40 trays", "Salmon ordered");
    let text = "Who takes care of the rice?";
    for (topic, text, turn) in [
        (&other, "Who brings the rice?", 2),
        (&other, text, 4),
        (&id, text, 7),
    ] {
        let reply = live.board(json!([{"op":"open_question","topic_id":topic,"text":text,
            "intent":"rice","turn_ids":[turn]}]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
    }
    // Older versions left the first wording on the board.
    let mut topics = live.topics.topics.iter();
    let at = topics.position(|t| topic_key(t) == other).unwrap();
    let related = &mut live.topics.topics[at].related;
    let mut entry = related[0].clone();
    entry.entry_id = "e2-9".into();
    entry.turn_id = 2;
    entry.quote = "Who brings the rice?".into();
    entry.text = "Who brings the rice?".into();
    related.push(entry);
    let older = related.len();
    merge::combine(&mut live.topics, &other, &id).unwrap();
    let kept = live.topic(&id).questions[0].question_id.clone();
    assert_eq!(live.topic(&id).questions.len(), 1);
    let [_, rice] = split(
        &mut live,
        &id,
        [("Fish", json!([salmon])), ("Rice", json!([kept]))],
    );
    assert_eq!(live.topic(&rice).related.len(), older + 1);
    let turns = rows(&live, &rice);
    let turns = turns.as_array().unwrap().iter().map(|row| &row[0]);
    assert!(turns.clone().any(|turn| *turn == 2));
}
