use super::*;
use crate::store::{AnswerState, Correction, TopicStatus};

/// A meeting without a window. It applies effects the way Desktop does.
#[derive(Default)]
pub(in crate::desktop) struct Live {
    pub engine: Engine,
    pub topics: MeetingTopics,
    pub transcript: String,
    pub rows: Vec<TranscriptTurn>,
    pub voice_choices: Value,
    pub manual: String,
    pub hints: Vec<Hint>,
    pub run: Option<hints::HintRun>,
    pub hold: bool,
    pub stopping: bool,
    pub edits: Edits,
    pub ms: u64,
    calls: u64,
}

impl Live {
    pub fn new(transcript: &str) -> Self {
        Self {
            transcript: transcript.into(),
            rows: TranscriptTurn::legacy(transcript),
            run: Some(hints::HintRun {
                invited: true,
                echoes: hints::spoken(transcript),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn lend<T>(&mut self, act: impl FnOnce(&mut Engine, &mut Meeting) -> T) -> T {
        act(
            &mut self.engine,
            &mut Meeting {
                topics: &mut self.topics,
                transcript: &self.transcript,
                rows: &self.rows,
                voice_choices: &self.voice_choices,
                notes: Some(&self.manual),
                hints: &mut self.hints,
                run: self.run.as_mut(),
                hold: self.hold,
                writable: !self.stopping,
                recording: !self.stopping,
                private_command: false,
                ms: self.ms,
            },
        )
    }

    pub fn header(&mut self) -> Value {
        self.lend(|engine, m| engine.header(m))
    }

    pub fn serve(&mut self, call: &ToolCall) -> Value {
        let out = self.lend(|engine, m| engine.call(m, call));
        self.edits.extend(out.edits);
        for row in out.transcript_changes {
            let at = self
                .rows
                .iter()
                .position(|r| r.turn_id == row.turn_id)
                .unwrap();
            let mut lines = self
                .transcript
                .lines()
                .map(String::from)
                .collect::<Vec<_>>();
            lines[at] = row.patched_line(&self.rows[at], &lines[at]).unwrap();
            self.transcript = lines.join("\n");
            self.rows[at] = row;
        }
        out.reply
    }

    fn call_as(&mut self, call_id: &str, tool: &str, arguments: Value) -> Value {
        self.serve(&ToolCall {
            thread_id: "thread".into(),
            turn_id: "turn".into(),
            call_id: call_id.into(),
            namespace: Some(NAMESPACE.into()),
            tool: tool.into(),
            arguments,
            supported_result_format: None,
        })
    }

    pub fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.calls += 1;
        self.call_as(&format!("call-{}", self.calls), tool, arguments)
    }

    fn rev(&mut self, name: &str) -> u64 {
        self.header()[name].as_u64().unwrap()
    }

    fn board(&mut self, ops: Value) -> Value {
        let rev = self.rev("board_rev");
        self.call(spec::BOARD, json!({"base_rev":rev,"ops":ops}))
    }

    fn fact(&mut self, topic: &str, turn: u64, quote: &str, text: &str) -> String {
        let reply = self.board(
            json!([{"op":"add_fact","topic_id":topic,"kind":"observation",
            "text":text,"turn_id":turn,"quote":quote}]),
        );
        assert_eq!(reply["status"], "ok", "{reply}");
        reply["results"][0]["entry_id"].as_str().unwrap().into()
    }

    fn topic(&self, id: &str) -> &crate::store::Topic {
        self.topics
            .topics
            .iter()
            .find(|t| topic_key(t) == id)
            .unwrap()
    }
}

const TALK: &str = "[00:01] Ada · We ordered 40 trays of salmon\n\
[00:05] Ben · Who brings the rice?\n\
[00:09] Ada · Ben brings the rice on Friday\n\
[00:12] Ja (muted) · Private remark\n\
[00:15] Ada · Delivery costs 120 euro\n\
[00:18] Speaker 1 (?) · I will bring it";

fn statuses(reply: &Value) -> Vec<&str> {
    reply["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["status"].as_str().unwrap())
        .collect()
}

#[test]
fn delta_topics_are_created_updated_split_and_merged_with_stable_ids() {
    let mut live = Live::new(TALK);
    let reply = live.board(json!([
        {"op":"create_topic","title":"Order","summary":"Fish for the party"},
        {"op":"create_topic","title":"Costs"},
        {"op":"create_topic","title":"order"}
    ]));
    assert_eq!(statuses(&reply), ["ok", "ok", "ok"]);
    let order = reply["results"][0]["topic_id"].as_str().unwrap().to_owned();
    let costs = reply["results"][1]["topic_id"].as_str().unwrap().to_owned();
    assert_eq!(reply["results"][2]["topic_id"], order.as_str());
    assert_eq!(reply["results"][2]["existing"], true);
    assert_eq!(live.topics.topics.len(), 2);

    let salmon = live.fact(
        &order,
        1,
        "40 trays of salmon",
        "40 trays of salmon ordered",
    );
    let price = live.fact(&order, 5, "120 euro", "Delivery costs 120 euro");
    // A revision keeps the entry ID.
    let reply = live.board(
        json!([{"op":"add_fact","topic_id":order,"replaces_entry_id":salmon,
        "kind":"decision","text":"Salmon order placed","turn_id":1,"quote":"We ordered 40 trays"}]),
    );
    assert_eq!(reply["results"][0]["entry_id"], salmon.as_str());
    assert_eq!(reply["topics"][0], json!({"topic_id":order,"fact_count":2}));
    assert!(reply["split_recommended"].is_null());

    let reply = live.board(json!([
        {"op":"update_topic","topic_id":order,"title":"Fish order","status":"covered","summary":"Placed"},
        {"op":"split_topic","source_topic_id":order,"new_title":"Delivery","move_entry_ids":[price]}
    ]));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    let delivery = reply["results"][1]["topic_id"].as_str().unwrap().to_owned();
    assert_ne!(delivery, order);
    assert_eq!(live.topic(&order).title, "Fish order");
    assert!(matches!(live.topic(&order).status, TopicStatus::Covered));
    assert_eq!(live.topic(&order).related.len(), 1);
    assert_eq!(live.topic(&delivery).related[0].entry_id, price);
    assert_eq!(live.topic(&delivery).fields["evidence"]["turn_id"], 5);

    let reply = live.board(json!([{"op":"merge_topics","source_topic_ids":[delivery],
        "target_topic_id":costs,"combined_title":"Delivery costs"}]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert_eq!(live.topic(&costs).title, "Delivery costs");
    assert_eq!(live.topic(&costs).related.len(), 1);
    // The merged ID stays usable.
    let reply = live.board(json!([{"op":"update_topic","topic_id":delivery,"summary":"120 euro"}]));
    assert_eq!(reply["results"][0]["topic_id"], costs.as_str());
    let detail = live.call(spec::GET_STATE, json!({"topic_id":delivery}));
    assert_eq!(detail["topics"][0]["facts"].as_array().unwrap().len(), 1);
}

#[test]
fn delta_split_is_recommended_by_count_alone() {
    let words = (0..14).map(|n| format!("item{n}")).collect::<Vec<_>>();
    let mut live = Live::new(&format!("[00:01] Ada · {}", words.join(" ")));
    let id = live.board(json!([{"op":"create_topic","title":"Stock"}]))["results"][0]["topic_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut last = Value::Null;
    for (i, word) in words.iter().enumerate().take(13) {
        assert!(last["split_recommended"].is_null(), "after {i}");
        last = live.board(json!([{"op":"add_fact","topic_id":id,"kind":"observation",
            "text":format!("Count {word}"),"turn_id":1,"quote":word}]));
    }
    assert_eq!(last["topics"][0]["fact_count"], 13);
    assert_eq!(last["split_recommended"], json!([id]));
    assert!(last["notice"].as_str().unwrap().contains("split_topic"));
    let state = live.call(spec::GET_STATE, json!({}));
    assert_eq!(state["topics"][0]["fact_count"], 13);
}

#[test]
fn delta_question_ids_survive_rewording_answers_and_merges() {
    let mut live = Live::new(TALK);
    let topics = live.board(json!([
        {"op":"create_topic","title":"Rice"},{"op":"create_topic","title":"Side dishes"}
    ]));
    let ids = [0, 1].map(|i| {
        topics["results"][i]["topic_id"]
            .as_str()
            .unwrap()
            .to_owned()
    });
    let reply = live.board(json!([
        {"op":"open_question","topic_id":ids[0],"text":"Who brings the rice?","intent":"rice-owner","turn_ids":[2],"gaps":["owner"]},
        {"op":"open_question","topic_id":ids[1],"text":"Who brings rice?","intent":"rice-owner","turn_ids":[2]},
        {"op":"open_question","topic_id":ids[1],"text":"Who brings the rice?","intent":"side-owner","turn_ids":[2]}
    ]));
    assert_eq!(statuses(&reply), ["ok", "ok", "ok"], "{reply}");
    let minted = (0..3)
        .map(|i| reply["results"][i]["question_id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(minted, ["q-1", "q-2", "q-3"]);
    assert_eq!(live.topic(&ids[0]).questions[0].gaps, ["owner"]);
    let open = live.call(spec::GET_STATE, json!({"what":["questions"]}));
    assert_eq!(open["open_questions"][0]["age_turns"], 4);
    assert_eq!(open["open_questions"][0]["turn_ids"], json!([2]));

    // q-3 repeats q-1. q-2 only shares its intent.
    let reply = live
        .board(json!([{"op":"merge_topics","source_topic_ids":[ids[1]],"target_topic_id":ids[0]}]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert_eq!(reply["results"][0]["question_ids"], json!(["q-1", "q-2"]));
    let answer = |id: &str, turn: u64, quote: &str| {
        json!({"op":"update_question","question_id":id,"state":"answered",
            "answer":"Ben, on Friday","answer_turn_id":turn,"answer_quote":quote})
    };
    let reply = live.board(json!([
        answer("q-3", 3, "Ben brings the rice"),
        answer("q-2", 6, "I will bring it"),
        answer("q-2", 3, "Ada brings the rice"),
        {"op":"update_question","question_id":"q-2","state":"answered","answer":"Ben"},
        {"op":"update_question","question_id":"q-9","state":"open"}
    ]));
    assert_eq!(reply["status"], "partial");
    assert_eq!(
        statuses(&reply),
        ["ok", "invalid", "invalid", "invalid", "invalid"]
    );
    assert_eq!(reply["results"][0]["question_id"], "q-1");
    let codes = (1..5)
        .map(|i| reply["results"][i]["code"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        codes,
        [
            "speaker_unconfirmed",
            "quote_not_found",
            "evidence_required",
            "unknown_question"
        ]
    );
    let topic = live.topic(&ids[0]);
    assert_eq!(topic.questions[0].state, AnswerState::Answered);
    assert_eq!(topic.questions[0].known, "Ben, on Friday");
    // One question is still open, so the subject cannot be closed.
    assert!(matches!(topic.status, TopicStatus::Open));
    let reply = live.board(json!([{"op":"update_topic","topic_id":ids[0],"status":"covered"}]));
    assert_eq!(reply["results"][0]["code"], "questions_pending");
    let mut provisional = answer("q-2", 6, "I will bring it");
    provisional["speaker_independent"] = json!(true);
    let reply = live
        .board(json!([provisional, {"op":"update_topic","topic_id":ids[0],"status":"covered"}]));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    // IDs survive storage and are never reused.
    live.topics = serde_json::from_value(json!(live.topics)).unwrap();
    let reply = live.board(json!([
        {"op":"update_question","question_id":"q-1","state":"open","gaps":["time"]},
        {"op":"open_question","topic_id":ids[0],"text":"Which day?","intent":"day","turn_ids":[2]}
    ]));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    assert_eq!(reply["results"][1]["question_id"], "q-4");
    assert!(live.topic(&ids[0]).questions[0].answer.is_none());
    assert!(matches!(live.topic(&ids[0]).status, TopicStatus::Open));
}

#[test]
fn delta_board_respects_the_user_and_the_evidence() {
    let mut live = Live::new(TALK);
    live.manual = "Call the florist".into();
    live.topics = serde_json::from_value(json!({
        "topics":[
            {"id":"mine","title":"My topic","status":"open"},
            {"id":"done","title":"Closed","status":"covered","manual":true,"automatic_title":true},
            {"id":"ai","title":"Fish","status":"open","automatic_title":true}
        ],
        "memory":{"removed":["parking"],"declined_merges":[["ai","mine"]]}
    }))
    .unwrap();
    let fact = |topic: &str, turn: u64, quote: &str, text: &str| json!({"op":"add_fact","topic_id":topic,"kind":"observation","text":text,"turn_id":turn,"quote":quote});
    let reply = live.board(json!([
        {"op":"create_topic","title":"Parking"},
        {"op":"update_topic","topic_id":"mine","title":"Renamed"},
        {"op":"update_topic","topic_id":"done","status":"open"},
        fact("done", 1, "40 trays", "Trays"),
        fact("ai", 4, "Private", "Leaked"),
        fact("ai", 1, "50 trays", "Wrong"),
        fact("ai", 1, "40 trays", "Call the florist"),
        {"op":"merge_topics","source_topic_ids":["mine"],"target_topic_id":"ai"},
        {"op":"merge_topics","source_topic_ids":["ai"],"target_topic_id":"mine"},
        {"op":"teleport"},
        fact("ai", 1, "40 trays", "40 trays ordered")
    ]));
    assert_eq!(reply["status"], "partial");
    let results = reply["results"].as_array().unwrap();
    let codes = results[..9]
        .iter()
        .map(|r| (r["status"].as_str().unwrap(), r["code"].as_str().unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(
        codes,
        [
            ("locked", "removed_by_user"),
            ("locked", "user_title"),
            ("locked", "user_status"),
            ("locked", "closed_by_user"),
            ("locked", "muted_turn"),
            ("invalid", "quote_not_found"),
            ("locked", "in_user_notes"),
            ("locked", "user_topic"),
            ("locked", "declined_by_user"),
        ]
    );
    assert_eq!(results[9]["code"], "invalid_params");
    assert_eq!(results[10]["status"], "ok");
    assert_eq!(live.topics.topics.len(), 3);
    assert_eq!(live.topic("mine").title, "My topic");
    assert_eq!(live.topic("ai").related.len(), 1);
    // Facts from the tools survive reconciliation with the same transcript.
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
    assert_eq!(live.topic("ai").related.len(), 1);
}

#[test]
fn delta_split_carries_questions_and_task_results() {
    let mut live = Live::new(TALK);
    let id = live.board(json!([{"op":"create_topic","title":"Party"}]))["results"][0]["topic_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let reply = live.board(json!([
        {"op":"add_fact","topic_id":id,"kind":"action","text":"Ben brings rice","turn_id":3,
            "quote":"Ben brings the rice","owner":"Ben","deadline":"Friday"},
        {"op":"open_question","topic_id":id,"text":"Who brings the rice?","intent":"rice","turn_ids":[2]},
        {"op":"add_fact","topic_id":id,"kind":"observation","text":"Salmon ordered","turn_id":1,"quote":"40 trays"}
    ]));
    let entry = reply["results"][0]["entry_id"].as_str().unwrap().to_owned();
    let task = tasks::task_id(live.topic(&id), &live.topic(&id).related[0], 0);
    let all = json!([{"op":"split_topic","source_topic_id":id,"new_title":"Everything",
        "move_entry_ids":[entry,"q-1",reply["results"][2]["entry_id"]]}]);
    assert_eq!(live.board(all)["results"][0]["code"], "nothing_left");
    let reply = live.board(
        json!([{"op":"split_topic","source_topic_id":id,"new_title":"Rice",
        "new_summary":"Ben","move_entry_ids":[entry,"q-1"]}]),
    );
    let rice = reply["results"][0]["topic_id"].as_str().unwrap().to_owned();
    let topic = live.topic(&rice);
    assert_eq!(topic.questions[0].question_id, "q-1");
    let i = topic
        .related
        .iter()
        .position(|h| h.entry_id == entry)
        .unwrap();
    assert_eq!(tasks::task_id(topic, &topic.related[i], i), task);
    assert_eq!(topic.related[i].owner, "Ben");
    assert!(live.topic(&id).questions.is_empty());
    assert_eq!(live.topic(&id).related.len(), 1);
}

#[test]
fn delta_note_patches_sections_without_touching_the_rest() {
    let mut live = Live::new(TALK);
    let patch = |live: &mut Live, ops: Value| {
        let rev = live.rev("note_rev");
        live.call(spec::NOTE, json!({"base_rev":rev,"ops":ops}))
    };
    let reply = patch(
        &mut live,
        json!([
            {"op":"set_title","title":"Party plan"},
            {"op":"set_tldr","markdown":"Fish is ordered."},
            {"op":"upsert_section","section_id":"order","heading":"## Order","markdown":"- 40 trays\n\n### Detail\nCold"},
            {"op":"upsert_section","section_id":"rice","heading":"Rice","markdown":"- Ben"},
            {"op":"upsert_section","section_id":"cost","heading":"Costs","markdown":"```\n# 120\n```","after_section_id":"order"}
        ]),
    );
    assert_eq!(reply["status"], "ok", "{reply}");
    assert_eq!(reply["section_ids"], json!(["order", "cost", "rice"]));
    let expected = "# Party plan\n\n## TL;DR\n\nFish is ordered.\n\n<!-- minuta:note -->\n\n### Order\n\n- 40 trays\n\n### Detail\nCold\n\n### Costs\n\n```\n# 120\n```\n\n### Rice\n\n- Ben";
    assert_eq!(live.engine.note.render(), expected);
    let summary = live.engine.note.summary();
    let (overview, details) = crate::store::note_parts(&summary);
    assert!(overview.ends_with("- Ben") && details.is_empty());

    let base = live.rev("note_rev");
    let reply = patch(
        &mut live,
        json!([
            {"op":"upsert_section","section_id":"rice","heading":"Rice","markdown":"- Ben, Friday"},
            {"op":"remove_section","section_id":"cost"},
            {"op":"remove_section","section_id":"gone"},
            {"op":"upsert_section","section_id":"bad id","heading":"X","markdown":"Y"},
            {"op":"upsert_section","section_id":"x","heading":"X","markdown":"## Transcript\ninjected"},
            {"op":"set_tldr","markdown":"<!-- minuta:details -->"},
            {"op":"upsert_section","section_id":"rice","heading":"Rice","markdown":"- Ben, Friday","after_section_id":""}
        ]),
    );
    assert_eq!(reply["status"], "partial");
    assert_eq!(
        statuses(&reply),
        ["ok", "ok", "invalid", "invalid", "invalid", "invalid", "ok"]
    );
    assert_eq!(reply["new_rev"], base + 1);
    assert_eq!(reply["section_ids"], json!(["rice", "order"]));
    assert_eq!(
        live.engine.note.render(),
        "# Party plan\n\n## TL;DR\n\nFish is ordered.\n\n<!-- minuta:note -->\n\n### Rice\n\n- Ben, Friday\n\n### Order\n\n- 40 trays\n\n### Detail\nCold"
    );
    // A new caption leaves the note revision and its sections writable.
    live.transcript.push_str("\n[00:20] Ada · One more thing");
    live.rows.push(TranscriptTurn::new(7, "One more thing"));
    let header = live.header();
    assert_eq!(header["note_rev"], base + 1);
    // Only the section that moved on is stale.
    let reply = live.call(
        spec::NOTE,
        json!({"base_rev":base,"ops":[
            {"op":"upsert_section","section_id":"rice","heading":"Rice","markdown":"old"},
            {"op":"upsert_section","section_id":"order","heading":"Order","markdown":"- 41 trays"}
        ]}),
    );
    assert_eq!(statuses(&reply), ["stale", "ok"]);
    let state = live.call(spec::GET_STATE, json!({"what":["note"]}));
    assert_eq!(state["note"]["sections"][1]["markdown"], "- 41 trays");
}

#[test]
fn same_reply_citations_preserve_original_answers_in_live_and_agent() {
    use crate::desktop::assistant::{MemoryContext, merge_memory};

    let text = "[00:01] Ada · Who?\n[00:02] Ben · no, no, Ben brings the rice on Fridey. Łuka orders 15 trays and 20 cups.";
    let fix = |heard: &str, likely: &str| {
        json!({"op":"correct","turn_id":2,"heard":heard,"likely":likely,
            "reason":"Audio","confidence":0.99})
    };
    let name = fix("Ben", "Benjamin");
    let date = fix("Fridey", "Friday");
    for (edits, quote, expected) in [
        (json!([name]), "Ben", Some("Ben")),
        (json!([fix("Łuka", "Łukasz")]), "Łuka", Some("Łuka")),
        (json!([fix("15", "150")]), "15", Some("15")),
        (json!([name]), "no", Some("no")),
        (
            json!([name, date]),
            "brings the rice",
            Some("brings the rice"),
        ),
        (
            json!([date, name]),
            "Benjamin brings the rice",
            Some("Ben brings the rice"),
        ),
        (json!([name, date]), "on Friday", Some("on Fridey")),
        (json!([fix("15", "20")]), "20", None),
        (json!([fix("15", "150")]), "50 trays", None),
    ] {
        let mut agent = Live::new(text);
        let opened = agent.board(json!([
            {"op":"create_topic","title":"Food","ref":"food"},
            {"op":"open_question","topic_id":"food","text":"Who?","intent":"owner","turn_ids":[1]}
        ]));
        let topic = &opened["results"][0]["topic_id"];
        let question = &opened["results"][1]["question_id"];
        let mut live = agent.topics.clone();
        let reply = json!({"phase":"discussion","corrections":edits,"changes":[
            {"id":topic,"intent":"owner","state":"answered","known":"Confirmed","turn_id":2,"quote":quote}
        ]});
        merge_memory(
            &mut live,
            text,
            &agent.rows,
            &reply.to_string(),
            1..2,
            MemoryContext {
                live: None,
                active: &[],
                before: &agent.topics.topics,
                notes: Some(""),
            },
        )
        .unwrap();
        let base = agent.rev("transcript_rev");
        let patch = agent.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":edits}));
        assert_eq!(patch["status"], "ok", "{patch}");
        let result = agent.board(json!([{"op":"update_question","question_id":question,
            "state":"answered","known":"Confirmed","answer_turn_id":2,"answer_quote":quote}]));
        for (path, board) in [("Live", live), ("Agent", agent.topics)] {
            let answer = &board.topics[0].questions[0].answer;
            assert_eq!(
                answer.as_ref().and_then(|a| a["quote"].as_str()),
                expected,
                "{path}: {reply} {result}"
            );
        }
    }
}

#[test]
fn delta_transcript_corrections_can_be_refined_but_never_override_people() {
    let text = "[00:01] Ada · We cook with Wasabi and soja souce today\n\
[00:03] Ada · My own words\n[00:05] Ja (muted) · Secret souce\n[00:07] Ada · Repaired souce";
    let mut live = Live::new(text);
    live.rows[1].manual_edit = Some("My own words".into());
    let repair = Correction {
        vocabulary: false,
        heard: "Repared".into(),
        likely: "Repaired".into(),
        reason: "audio".into(),
        confidence: 1.,
        source: "repair".into(),
    };
    live.rows[3].correction = Some(repair);
    let fix = |turn: u64, heard: &str, likely: &str| {
        json!({"op":"correct","turn_id":turn,"heard":heard,"likely":likely,
            "reason":"Heard in the clip","confidence":0.98,"vocabulary":false})
    };
    let base = live.rev("transcript_rev");
    let board = live.rev("board_rev");
    let mut unsure = fix(1, "Wasabi", "wasabi");
    unsure["confidence"] = json!(0.6);
    let reply = live.call(
        spec::TRANSCRIPT,
        json!({"base_rev":base,"ops":[
            fix(1, "souce", "sauce"),
            fix(2, "own", "old"),
            fix(3, "souce", "sauce"),
            fix(4, "souce", "sauce"),
            fix(9, "souce", "sauce"),
            fix(1, "a", "the"),
            unsure,
            {"op":"resegment","turn_id":1}
        ]}),
    );
    assert_eq!(
        statuses(&reply),
        [
            "ok", "locked", "locked", "locked", "invalid", "invalid", "invalid", "invalid"
        ]
    );
    let code = |i: usize| reply["results"][i]["code"].as_str().unwrap();
    assert_eq!(code(1), "manual_edit");
    assert_eq!(code(2), "muted_turn");
    assert_eq!(code(3), "reviewed_audio");
    assert_eq!(code(5), "heard_not_unique");
    assert_eq!(code(6), "low_confidence");
    assert_eq!(code(7), "invalid_params");
    assert_eq!(reply["new_rev"], base + 1);
    assert_eq!(
        live.rows[0].visible(),
        "We cook with Wasabi and soja sauce today"
    );

    // A second genuine correction builds on the first.
    let reply = live.call(
        spec::TRANSCRIPT,
        json!({"base_rev":base + 1,"ops":[fix(1, "soja", "soy")]}),
    );
    assert_eq!(reply["status"], "ok", "{reply}");
    let row = &live.rows[0];
    assert_eq!(row.visible(), "We cook with Wasabi and soy sauce today");
    assert_eq!(row.raw_text, "We cook with Wasabi and soja souce today");
    let edit = row.correction.as_ref().unwrap();
    assert_eq!((&*edit.heard, &*edit.likely), ("soja souce", "soy sauce"));
    assert!(
        live.transcript
            .contains("Ada · We cook with Wasabi and soy sauce")
    );
    // Evidence still quotes the recognized words.
    assert_eq!(row.evidence_text(), row.raw_text);
    // Restoring the recognized text clears the correction.
    let rev = live.rev("transcript_rev");
    let reply = live.call(
        spec::TRANSCRIPT,
        json!({"base_rev":rev,"ops":[fix(1, "soy sauce", "soja souce")]}),
    );
    assert_eq!(reply["status"], "ok");
    assert!(live.rows[0].correction.is_none());
    // The user edits after the agent read the turn.
    live.rows[0].manual_edit = Some("Edited".into());
    live.transcript =
        live.transcript
            .replacen("We cook with Wasabi and soja souce today", "Edited", 1);
    let reply = live.call(
        spec::TRANSCRIPT,
        json!({"base_rev":rev + 1,"ops":[fix(1, "Edited", "Changed")]}),
    );
    assert_eq!(statuses(&reply), ["stale"]);
    let reply = live.call(
        spec::TRANSCRIPT,
        json!({"base_rev":rev + 2,"ops":[fix(1, "Edited", "Changed")]}),
    );
    assert_eq!(statuses(&reply), ["locked"]);
    assert_eq!(live.rows[0].visible(), "Edited");
    assert_eq!(live.rev("board_rev"), board);
}

#[test]
fn delta_edits_by_others_are_reported_once_delivered() {
    let mut live = Live::new(TALK);
    let (text, rows) = (live.transcript.clone(), live.rows.clone());
    assert!(live.engine.edited(&text, &rows).is_empty());
    live.engine.deliver(&text, &rows);
    let rev = live.rev("transcript_rev");
    live.call(
        spec::TRANSCRIPT,
        json!({"base_rev":rev,"ops":[{"op":"correct","turn_id":1,"heard":"trays","likely":"boxes","reason":"clip","confidence":1.0}]}),
    );
    assert!(live.engine.edited(&live.transcript, &live.rows).is_empty());
    live.rows[4].manual_edit = Some("Delivery costs 130 euro".into());
    let edited = live.engine.edited(&live.transcript, &live.rows);
    assert_eq!(edited.len(), 1);
    assert_eq!(edited[0]["turn_id"], 5);
    assert_eq!(edited[0]["display_text"], "Delivery costs 130 euro");
}

#[test]
fn delta_hints_are_shown_revised_and_resolved_by_stable_id() {
    let mut live = Live::new(TALK);
    let id = live.board(json!([{"op":"create_topic","title":"Rice"}]))["results"][0]["topic_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let hint = |live: &mut Live, ops: Value| {
        let rev = live.rev("hint_rev");
        live.call(spec::HINT, json!({"base_rev":rev,"ops":ops}))
    };
    let cue = |intent: &str, text: &str| json!({"op":"show","kind":"ask","text":text,"why":"No owner","topic_id":id,"intent":intent,"importance":"high"});
    let reply = hint(
        &mut live,
        json!([
            cue("owner", "Who brings the rice?!"),
            cue("day", "Which day suits you?")
        ]),
    );
    // The first cue repeats a sentence that was already spoken.
    assert_eq!(statuses(&reply), ["invalid", "ok"], "{reply}");
    assert_eq!(reply["results"][0]["code"], "echo");
    let day = reply["results"][1]["hint_id"].as_str().unwrap().to_owned();
    let reply = hint(&mut live, json!([cue("cost", "What is the budget?")]));
    let cost = reply["results"][0]["hint_id"].as_str().unwrap().to_owned();
    assert_eq!(reply["active_hint_ids"], json!([day, cost]));
    // A revision has its own address. The old one still leads to it.
    let reply = hint(&mut live, json!([cue("day", "Does Friday suit you?")]));
    let next = reply["results"][0]["hint_id"].as_str().unwrap().to_owned();
    assert_ne!(next, day, "{reply}");
    assert_eq!(reply["results"][0]["replaced_hint_id"], day.as_str());
    assert_eq!(live.hints.iter().filter(|h| !h.hidden).count(), 2);
    let settle = |id: &str, turn: u64, quote: &str| json!({"op":"resolve","hint_id":id,"turn_id":turn,"quote":quote,"resolution":"answered"});
    let reply = hint(
        &mut live,
        json!([
            settle(&day, 3, "on Friday"),
            settle(&cost, 4, "Private"),
            settle(&cost, 5, "130 euro"),
            settle("h-99", 5, "120 euro")
        ]),
    );
    assert_eq!(statuses(&reply), ["ok", "locked", "invalid", "invalid"]);
    assert_eq!(reply["results"][0]["hint_id"], next.as_str());
    assert_eq!(reply["active_hint_ids"], json!([cost]));
    let rows = opportunities::history(&live.topics);
    let resolved = rows
        .iter()
        .find(|r| r["text"] == "Does Friday suit you?")
        .unwrap();
    assert_eq!(resolved["state"], "addressed");
    assert_eq!(resolved["resolution"]["quote"], "on Friday");
    // Resolving works without a hint request, and twice is harmless.
    live.run = None;
    let reply = hint(
        &mut live,
        json!([settle(&next, 3, "on Friday"), cue("new", "Shall we start?")]),
    );
    assert_eq!(reply["results"][0]["already_resolved"], true);
    assert_eq!(reply["results"][1]["code"], "hints_off");
    // A pinned card belongs to the user.
    live.hints.iter_mut().find(|h| !h.hidden).unwrap().pinned = true;
    let reply = hint(&mut live, json!([settle(&cost, 5, "120 euro")]));
    assert_eq!(reply["results"][0]["code"], "pinned");
}

#[test]
fn delta_hints_wait_while_the_user_reads() {
    let mut live = Live::new(TALK);
    let show = |live: &mut Live, intent: &str, text: &str| {
        let rev = live.rev("hint_rev");
        live.call(
            spec::HINT,
            json!({"base_rev":rev,"ops":[{"op":"show","kind":"suggest","text":text,"why":"Now","subject":"Party","intent":intent}]}),
        )
    };
    show(&mut live, "a", "Confirm the address");
    live.hold = true;
    let reply = show(&mut live, "a", "Confirm the new address");
    assert_eq!(reply["results"][0]["code"], "user_reading");
    let reply = show(&mut live, "b", "Mention the budget");
    assert_eq!(reply["results"][0]["queued"], true);
    let visible = live.hints.iter().filter(|h| !h.hidden).collect::<Vec<_>>();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].text, "Confirm the address");
}

#[test]
fn delta_replayed_calls_return_the_first_receipt() {
    let mut live = Live::new(TALK);
    let calls = [
        (
            spec::BOARD,
            json!({"base_rev":0,"ops":[{"op":"create_topic","title":"Rice"}]}),
        ),
        (
            spec::NOTE,
            json!({"base_rev":0,"ops":[{"op":"upsert_section","section_id":"a","heading":"A","markdown":"B"}]}),
        ),
        (
            spec::TRANSCRIPT,
            json!({"base_rev":1,"ops":[{"op":"correct","turn_id":1,"heard":"trays","likely":"boxes","reason":"clip","confidence":1.0}]}),
        ),
        (
            spec::HINT,
            json!({"base_rev":0,"ops":[{"op":"show","kind":"suggest","text":"Confirm it","why":"Now","intent":"x"}]}),
        ),
        (spec::GET_STATE, json!({})),
    ];
    let first = calls
        .iter()
        .map(|(tool, args)| live.call_as(tool, tool, args.clone()))
        .collect::<Vec<_>>();
    assert!(first.iter().all(|r| r["status"] == "ok"), "{first:?}");
    let topics = json!(live.topics);
    let rows = live.rows.clone();
    let hints = live.hints.len();
    for ((tool, args), reply) in calls.iter().zip(&first) {
        assert_eq!(live.call_as(tool, tool, args.clone()), *reply);
    }
    assert_eq!(json!(live.topics), topics);
    assert_eq!((&live.rows, live.hints.len()), (&rows, hints));
    assert_eq!(live.engine.calls[spec::BOARD], 1);
    // The same call ID in another turn is a new call.
    let reply = live.serve(&ToolCall {
        thread_id: "thread".into(),
        turn_id: "next".into(),
        call_id: spec::NOTE.into(),
        namespace: Some(NAMESPACE.into()),
        tool: spec::NOTE.into(),
        arguments: calls[1].1.clone(),
        supported_result_format: None,
    });
    assert_eq!(statuses(&reply), ["stale"]);
}

#[test]
fn delta_conflicts_and_malformed_calls_are_isolated() {
    let mut live = Live::new(TALK);
    let ids = live.board(json!([
        {"op":"create_topic","title":"Rice"},{"op":"create_topic","title":"Fish"}
    ]));
    let ids = [0, 1].map(|i| ids["results"][i]["topic_id"].as_str().unwrap().to_owned());
    let base = live.rev("board_rev");
    let note = live.rev("note_rev");
    // The user renames one topic while the agent is thinking.
    let at = live
        .topics
        .topics
        .iter()
        .position(|t| topic_key(t) == ids[0])
        .unwrap();
    live.topics.topics[at].title = "Basmati".into();
    let reply = live.call(
        spec::BOARD,
        json!({"base_rev":base,"ops":[
            {"op":"update_topic","topic_id":ids[0],"summary":"Old view"},
            {"op":"update_topic","topic_id":ids[1],"summary":"Fresh"},
            {"op":"add_fact","topic_id":ids[0],"kind":"observation","text":"Ben brings it","turn_id":3,"quote":"Ben brings"}
        ]}),
    );
    // Additions never conflict. Overwriting an unseen change does.
    assert_eq!(statuses(&reply), ["stale", "ok", "ok"]);
    assert_eq!(reply["new_rev"], base + 2);
    assert_eq!(live.rev("note_rev"), note);
    assert!(!live.topic(&ids[0]).fields.contains_key("summary"));
    for (args, code) in [
        (json!({"ops":[]}), "invalid_params"),
        (json!({"base_rev":0,"ops":[]}), "op_count"),
        (
            json!({"base_rev":999,"ops":[{"op":"create_topic","title":"X"}]}),
            "future_revision",
        ),
    ] {
        let reply = live.call(spec::BOARD, args);
        assert_eq!(reply["status"], "error");
        assert_eq!(reply["code"], code);
    }
    assert_eq!(live.call("shell", json!({}))["code"], "unknown_tool");
    let mut foreign = ToolCall {
        thread_id: "thread".into(),
        turn_id: "turn".into(),
        call_id: "foreign".into(),
        namespace: None,
        tool: spec::GET_STATE.into(),
        arguments: json!({}),
        supported_result_format: None,
    };
    assert_eq!(live.serve(&foreign)["status"], "ok");
    foreign.namespace = Some("other".into());
    foreign.call_id = "other".into();
    assert_eq!(live.serve(&foreign)["code"], "unknown_tool");
}

#[test]
fn delta_state_is_compact_and_bounds_turns() {
    let mut live = Live::new(TALK);
    let summary = live.call(spec::GET_STATE, Value::Null);
    assert!(summary["turns"].is_null());
    let slice = live.call(spec::GET_STATE, json!({"from_turn_id":3,"limit":2}));
    let turns = slice["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0]["turn_id"], 3);
    // Private speech is masked.
    assert_eq!(
        (&turns[1]["muted"], &turns[1]["text"]),
        (&json!(true), &json!(""))
    );
    assert_eq!(slice["more_turns"], true);
    assert_eq!(
        live.call(spec::GET_STATE, json!({"from_turn_id":77}))["code"],
        "unknown_turn"
    );
    assert_eq!(
        live.call(spec::GET_STATE, json!({"topic_id":"x"}))["code"],
        "unknown_topic"
    );
}

#[test]
fn delta_specs_define_one_namespace_with_valid_schemas() {
    let specs = json!(spec::tools());
    assert_eq!(specs.as_array().unwrap().len(), 1);
    assert_eq!(specs[0]["type"], "namespace");
    assert_eq!(specs[0]["name"], NAMESPACE);
    let names = specs[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "get_state",
            "board_apply",
            "note_patch",
            "transcript_patch",
            "hint"
        ]
    );
    // Isolated threads receive the same definitions without the namespace.
    assert_eq!(json!(functions()), specs[0]["tools"]);
    for tool in specs[0]["tools"].as_array().unwrap() {
        assert_eq!(tool["type"], "function");
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["additionalProperties"], false);
        if tool["name"] != "get_state" {
            assert_eq!(schema["required"], json!(["base_rev", "ops"]));
            let op = &schema["properties"]["ops"]["items"];
            assert!(op["properties"]["op"]["enum"].as_array().unwrap().len() >= 2);
        }
    }
}

fn section(id: &str, text: &str) -> Value {
    json!({"op":"upsert_section","section_id":id,"heading":id,"markdown":text})
}

fn note(live: &mut Live, base: u64, ops: Value) -> Value {
    live.call(spec::NOTE, json!({"base_rev":base,"ops":ops}))
}

#[test]
fn three_note_layers_round_trip_with_independent_order_and_tombstones() {
    let mut live = Live::new(TALK);
    let first = note(
        &mut live,
        0,
        json!([
            {"op":"set_tldr","markdown":"The order is confirmed."},
            section("order", "40 trays."),
            {"op":"upsert_section","layer":"details","section_id":"order","heading":"Order","markdown":"#### Evidence\n00:01 · Ada confirmed the quantity."},
            section("rice", "Ben brings rice."),
            {"op":"upsert_section","layer":"details","section_id":"rice","heading":"Rice","markdown":"00:09 · Ada said Friday."}
        ]),
    );
    assert_eq!(first["status"], "ok", "{first}");
    let summary = live.engine.note.summary();
    let (overview, details) = crate::store::note_parts(&summary);
    let (short, body) = crate::store::note_layers(overview);
    assert_eq!(short, "## TL;DR\n\nThe order is confirmed.");
    assert_eq!(
        body,
        "### order\n\n40 trays.\n\n### rice\n\nBen brings rice."
    );
    assert_eq!(
        details,
        "### Order\n\n#### Evidence\n00:01 · Ada confirmed the quantity.\n\n### Rice\n\n00:09 · Ada said Friday."
    );
    let base = first["new_rev"].as_u64().unwrap();
    let ambiguous = note(
        &mut live,
        base,
        json!([{"op":"remove_section","section_id":"order"}]),
    );
    assert_eq!(ambiguous["results"][0]["code"], "ambiguous_layer");
    assert_eq!(live.engine.note.summary(), summary);
    let moved = note(
        &mut live,
        base,
        json!([
            {"op":"upsert_section","layer":"details","section_id":"rice","heading":"Rice","markdown":"00:09 · Ada said Friday.","after_section_id":""}
        ]),
    );
    assert_eq!(moved["section_ids"], json!(["order", "rice"]));
    assert_eq!(moved["detail_section_ids"], json!(["rice", "order"]));
    let next = note(
        &mut live,
        base,
        json!([
            {"op":"upsert_section","layer":"note","section_id":"rice","heading":"Rice","markdown":"Ben brings rice.","after_section_id":""},
            {"op":"upsert_section","layer":"details","section_id":"order","heading":"Order","markdown":"old","after_section_id":""}
        ]),
    );
    assert_eq!(statuses(&next), ["ok", "stale"]);
    let rev = next["new_rev"].as_u64().unwrap();
    note(
        &mut live,
        rev,
        json!([{"op":"remove_section","layer":"details","section_id":"order"}]),
    );
    let reply = note(
        &mut live,
        rev,
        json!([
            section("order", "41 trays."),
            {"op":"upsert_section","layer":"details","section_id":"order","heading":"Order","markdown":"old"}
        ]),
    );
    assert_eq!(statuses(&reply), ["ok", "stale"]);
    let state = live.call(spec::GET_STATE, json!({"what":["note"]}));
    assert_eq!(state["note"]["sections"][1]["layer"], "note");
    assert_eq!(state["note"]["sections"][2]["layer"], "details");
    assert_eq!(state["note"]["sections"][2]["section_id"], "rice");
}

#[test]
fn delta_stale_patch_cannot_restore_a_deleted_section() {
    let mut live = Live::new(TALK);
    let first = note(
        &mut live,
        0,
        json!([section("order", "Trays"), section("rice", "Ben")]),
    );
    let read = first["new_rev"].as_u64().unwrap();
    let gone = note(
        &mut live,
        read,
        json!([{"op":"remove_section","section_id":"order"}]),
    );
    let reply = note(
        &mut live,
        read,
        json!([
            section("order", "Old trays"),
            section("rice", "Ben, Friday")
        ]),
    );
    assert_eq!(statuses(&reply), ["stale", "ok"], "{reply}");
    assert_eq!(reply["section_ids"], json!(["rice"]));
    // The deletion itself is not repeated in later revisions.
    let rev = reply["new_rev"].as_u64().unwrap();
    assert_eq!(rev, gone["new_rev"].as_u64().unwrap() + 1);
    assert_eq!(live.rev("note_rev"), rev);
    // Knowing about the deletion, the agent can add the section again.
    let reply = note(&mut live, rev, json!([section("order", "New trays")]));
    assert_eq!(statuses(&reply), ["ok"]);
    assert_eq!(reply["section_ids"], json!(["rice", "order"]));
}

#[test]
fn self_anchor_keeps_the_existing_section_in_its_current_layer_and_position() {
    let mut live = Live::new(TALK);
    let detail = |id: &str, text: &str, after: Option<&str>| {
        let mut op = section(id, text);
        op["layer"] = json!("details");
        op["after_section_id"] = json!(after);
        op
    };
    let first = note(
        &mut live,
        0,
        json!([
            section("overview", "Lunch."),
            detail("order", "Quantity.", None),
            detail("rice", "Supplier.", None),
            detail("cost", "Price.", None)
        ]),
    );
    let base = first["new_rev"].as_u64().unwrap();
    let moved = note(
        &mut live,
        base,
        json!([detail("cost", "Price.", Some("order"))]),
    );
    assert_eq!(
        moved["detail_section_ids"],
        json!(["order", "cost", "rice"])
    );
    // The order changed after this writer's read. A content-only edit
    // need not overwrite it or conflict with it.
    let revised = note(
        &mut live,
        base,
        json!([detail("cost", "00:09 · Ada quoted $30.", Some(" cost "))]),
    );
    assert_eq!(revised["status"], "ok", "{revised}");
    assert_eq!(revised["results"][0]["created"], false);
    assert_eq!(revised["detail_section_ids"], moved["detail_section_ids"]);
    let rev = revised["new_rev"].as_u64().unwrap();
    let mixed = note(
        &mut live,
        rev,
        json!([
            detail("order", "00:01 · Ada confirmed.", Some("order")),
            detail("new", "New.", Some("new")),
            detail("overview", "Wrong layer.", Some("overview")),
            detail("cost", "Wrong layer.", Some("overview")),
            detail("cost", "Missing.", Some("unknown"))
        ]),
    );
    assert_eq!(mixed["status"], "partial", "{mixed}");
    assert_eq!(
        statuses(&mixed),
        ["ok", "invalid", "invalid", "invalid", "invalid"]
    );
    for i in 1..=4 {
        assert_eq!(mixed["results"][i]["code"], "unknown_section");
    }
    assert_eq!(mixed["detail_section_ids"], moved["detail_section_ids"]);
    let summary = live.engine.note.summary();
    let (_, details) = crate::store::note_parts(&summary);
    assert!(details.contains("Ada confirmed.") && details.contains("Ada quoted $30."));
}

#[test]
fn delta_moving_a_section_is_a_revision_of_its_own() {
    let mut live = Live::new(TALK);
    let first = note(
        &mut live,
        0,
        json!([section("a", "1"), section("b", "2"), section("c", "3")]),
    );
    let read = first["new_rev"].as_u64().unwrap();
    let to = |id: &str, text: &str, after: &str| {
        let mut op = section(id, text);
        op["after_section_id"] = json!(after);
        op
    };
    let moved = note(&mut live, read, json!([to("c", "3", "")]));
    assert_eq!(moved["section_ids"], json!(["c", "a", "b"]));
    assert_eq!(moved["new_rev"], read + 1, "a move must be visible");
    // Another move based on the old order conflicts. Its sibling does not.
    let reply = note(
        &mut live,
        read,
        json!([to("b", "2", ""), section("a", "one"), to("a", "one", "c")]),
    );
    assert_eq!(statuses(&reply), ["stale", "ok", "ok"], "{reply}");
    assert_eq!(reply["section_ids"], json!(["c", "a", "b"]));
    let reply = note(&mut live, read + 2, json!([to("b", "2", "")]));
    assert_eq!(reply["section_ids"], json!(["b", "c", "a"]));
}

#[test]
fn delta_additions_that_match_an_existing_item_respect_its_revision() {
    let mut live = Live::new(TALK);
    let id = live.board(json!([{"op":"create_topic","title":"Party"}]))["results"][0]["topic_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let fact = |kind: &str, text: &str, turn: u64, quote: &str| json!({"op":"add_fact","topic_id":id,"kind":kind,"text":text,"turn_id":turn,"quote":quote});
    let ask = |intent: &str, turn: u64| json!({"op":"open_question","topic_id":id,"text":"Who brings rice?","intent":intent,"turn_ids":[turn]});
    let reply = live.board(json!([
        fact("observation", "Salmon ordered", 1, "40 trays"),
        ask("rice", 2)
    ]));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    let base = live.rev("board_rev");
    // Both items change after the agent read them.
    let reply = live.board(json!([
        {"op":"add_fact","topic_id":id,"replaces_entry_id":reply["results"][0]["entry_id"],
            "kind":"decision","text":"salmon ordered!","turn_id":1,"quote":"We ordered 40 trays"},
        {"op":"update_question","question_id":"q-1","state":"partial","known":"Ben","gaps":["day"],
            "answer_turn_id":3,"answer_quote":"Ben brings the rice"}
    ]));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    let before = json!(live.topics);
    let reply = live.call(
        spec::BOARD,
        json!({"base_rev":base,"ops":[
            // Equal wording addresses the revised fact without naming it.
            fact("observation", "Salmon ordered", 5, "Delivery costs"),
            // The intent addresses the updated question.
            ask("rice", 5)
        ]}),
    );
    assert_eq!(statuses(&reply), ["stale", "stale"], "{reply}");
    assert_eq!(json!(live.topics), before);
    // New items do not conflict with anything.
    let reply = live.call(
        spec::BOARD,
        json!({"base_rev":base,"ops":[
            fact("observation", "Delivery costs 120 euro", 5, "120 euro"),
            ask("rice-day", 2)
        ]}),
    );
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    // With the current revision the same matches are ordinary updates.
    let reply = live.board(json!([
        fact("observation", "Salmon ordered", 5, "Delivery costs"),
        ask("rice", 5)
    ]));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    assert_eq!(reply["results"][1]["question_id"], "q-1");
}

#[test]
fn delta_stale_question_cannot_replace_a_revised_fact() {
    let mut live = Live::new(TALK);
    let reply = live.board(json!([
        {"op":"create_topic","title":"Party"},
        {"op":"create_topic","title":"Food"}
    ]));
    let ids = [0, 1].map(|n: usize| {
        let id = reply["results"][n]["topic_id"].as_str().unwrap();
        id.to_owned()
    });
    let entry = live.fact(&ids[0], 2, "rice", "Rice is planned");
    let base = live.rev("board_rev");
    let revised = "Rice needs an owner";
    let reply = live.board(
        json!([{"op":"add_fact","topic_id":ids[0],"replaces_entry_id":entry,
        "kind":"issue","text":revised,"turn_id":2,"quote":"Who brings the rice?"}]),
    );
    assert_eq!(reply["status"], "ok", "{reply}");
    let before = json!(live.topics);
    let ask = json!([{"op":"open_question","topic_id":ids[0],"text":revised,
        "intent":"rice-owner","turn_ids":[2]}]);
    let reply = live.call(spec::BOARD, json!({"base_rev":base,"ops":ask}));
    assert_eq!(statuses(&reply), ["stale"], "{reply}");
    assert_eq!(json!(live.topics), before);
    assert_eq!(live.topic(&ids[0]).related[0].text, revised);

    // Moving the same fact changes nothing in it, so it is no conflict.
    let reply = live.call(
        spec::BOARD,
        json!({"base_rev":base,"ops":[
            {"op":"merge_topics","source_topic_ids":[ids[0]],"target_topic_id":ids[1]}
        ]}),
    );
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert_eq!(live.topic(&ids[1]).related[0].text, revised);
}

#[test]
fn delta_undo_after_merge_and_split_keeps_every_entry_once() {
    let mut live = Live::new(TALK);
    let made = live.board(json!([
        {"op":"create_topic","title":"Party"},{"op":"create_topic","title":"Rice"}
    ]));
    let [party, rice] = [0, 1].map(|i| made["results"][i]["topic_id"].as_str().unwrap().to_owned());
    live.fact(&party, 1, "40 trays", "Salmon ordered");
    live.fact(&rice, 3, "on Friday", "Rice on Friday");
    live.fact(&rice, 5, "120 euro", "Delivery costs 120 euro");
    let reply = live.board(json!([
        {"op":"open_question","topic_id":rice,"text":"Who brings the rice?","intent":"rice","turn_ids":[2]},
        {"op":"open_question","topic_id":rice,"text":"How much rice?","intent":"amount","turn_ids":[2]},
        {"op":"merge_topics","source_topic_ids":[rice],"target_topic_id":party}
    ]));
    assert_eq!(statuses(&reply), ["ok", "ok", "ok"], "{reply}");
    let moved = live
        .topic(&party)
        .related
        .iter()
        .find(|h| h.text == "Rice on Friday")
        .unwrap()
        .entry_id
        .clone();
    let reply = live.board(json!([{"op":"split_topic","source_topic_id":party,
        "new_title":"Friday","move_entry_ids":[moved,"q-1"]}]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    let friday = reply["results"][0]["topic_id"].as_str().unwrap().to_owned();
    // The journal survives storage.
    live.topics = serde_json::from_value(json!(live.topics)).unwrap();
    merge::undo(&mut live.topics, &live.rows).unwrap();

    let facts = |live: &Live, id: &str| {
        let topic = live.topic(id);
        let related = topic.related.iter();
        related
            .filter(|h| h.kind != crate::store::Kind::Question)
            .map(|h| h.text.clone())
            .collect::<Vec<_>>()
    };
    let asked = |live: &Live, id: &str| {
        let questions = live.topic(id).questions.iter();
        questions.map(|q| q.question_id.clone()).collect::<Vec<_>>()
    };
    assert_eq!(facts(&live, &party), ["Salmon ordered"]);
    assert_eq!(facts(&live, &rice), ["Delivery costs 120 euro"]);
    assert_eq!(facts(&live, &friday), ["Rice on Friday"]);
    assert_eq!(asked(&live, &party), Vec::<String>::new());
    assert_eq!(asked(&live, &rice), ["q-2"]);
    assert_eq!(asked(&live, &friday), ["q-1"]);
    // The ID still leads to the topic that holds the question.
    let reply = live.board(
        json!([{"op":"update_question","question_id":"q-1","state":"answered",
        "answer":"Ben","answer_turn_id":3,"answer_quote":"Ben brings the rice"}]),
    );
    assert_eq!(reply["results"][0]["topic_id"], friday.as_str());
}

#[test]
fn delta_undo_of_nested_merges_respects_a_split() {
    let mut live = Live::new(TALK);
    let made = live.board(json!([
        {"op":"create_topic","title":"A"},{"op":"create_topic","title":"B"},{"op":"create_topic","title":"C"}
    ]));
    let [a, b, c] = [0, 1, 2].map(|i| made["results"][i]["topic_id"].as_str().unwrap().to_owned());
    live.fact(&a, 1, "40 trays", "Salmon");
    live.fact(&b, 5, "120 euro", "Delivery");
    live.fact(&c, 3, "on Friday", "Friday");
    live.board(
        json!([{"op":"open_question","topic_id":c,"text":"Who?","intent":"who","turn_ids":[2]}]),
    );
    for (from, to) in [(&c, &b), (&b, &a)] {
        let reply = live
            .board(json!([{"op":"merge_topics","source_topic_ids":[from],"target_topic_id":to}]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
    }
    let id = live
        .topic(&a)
        .related
        .iter()
        .find(|h| h.text == "Friday")
        .unwrap()
        .entry_id
        .clone();
    let reply = live.board(json!([{"op":"split_topic","source_topic_id":a,"new_title":"D","move_entry_ids":[id,"q-1"]}]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    merge::undo(&mut live.topics, &live.rows).unwrap();
    merge::undo(&mut live.topics, &live.rows).unwrap();
    let all = live.topics.topics.iter();
    let count = |text: &str| {
        let facts = live.topics.topics.iter().flat_map(|t| &t.related);
        facts.filter(|h| h.text == text).count()
    };
    assert_eq!(["Salmon", "Delivery", "Friday"].map(count), [1, 1, 1]);
    assert_eq!(all.flat_map(|t| &t.questions).count(), 1);
    assert!(live.topic(&c).questions.is_empty());
}

#[test]
fn delta_note_without_content_is_no_note() {
    let mut live = Live::new(TALK);
    note(&mut live, 0, json!([{"op":"set_title","title":"Party"}]));
    assert!(live.engine.note.is_empty());
    assert_eq!(live.engine.note.summary(), "");
    let rev = live.rev("note_rev");
    note(&mut live, rev, json!([section("rice", "Ben")]));
    assert!(live.engine.note.summary().contains("Ben"));
    let rev = live.rev("note_rev");
    note(
        &mut live,
        rev,
        json!([{"op":"remove_section","section_id":"rice"}]),
    );
    assert!(live.engine.note.is_empty());
    assert_eq!(live.engine.note.summary(), "");
    assert_eq!(live.engine.note.title(), "Party");
}

#[test]
fn delta_headings_cannot_forge_note_layers() {
    let mut live = Live::new(TALK);
    let titled = |heading: &str| json!({"op":"upsert_section","section_id":"x","heading":heading,"markdown":"Text"});
    let reply = note(
        &mut live,
        0,
        json!([
            titled("Costs <!-- minuta:details -->"),
            titled("<!-- minuta:note -->"),
            titled("<!--minuta-topic:x-->"),
            titled("## Transcript"),
            {"op":"set_title","title":"Party <!-- minuta:note -->"},
            {"op":"set_tldr","markdown":"Short"},
            titled("## Costs & <b>rice</b>"),
        ]),
    );
    assert_eq!(
        statuses(&reply),
        [
            "invalid", "invalid", "invalid", "invalid", "invalid", "ok", "ok"
        ]
    );
    assert_eq!(reply["results"][0]["code"], "note_structure");
    // The saved layers and the export contain exactly what was accepted.
    let summary = live.engine.note.summary();
    let (overview, details) = crate::store::note_parts(&summary);
    assert_eq!((overview, details), (summary.as_str(), ""));
    let (short, body) = crate::store::note_layers(overview);
    assert_eq!(short, "## TL;DR\n\nShort");
    assert_eq!(body, "### Costs & <b>rice</b>\n\nText");
    let dir = tempfile::tempdir().unwrap();
    let file = crate::store::export_overview(dir.path(), &summary).unwrap();
    let exported = std::fs::read_to_string(file).unwrap();
    assert!(exported.contains(short) && exported.contains(body));
    assert!(!exported.contains("<!--"));
}

#[test]
fn delta_reads_never_displace_a_write_receipt() {
    let mut live = Live::new(TALK);
    let write = json!({"base_rev":0,"ops":[{"op":"create_topic","title":"Rice"}]});
    let first = live.call_as("write", spec::BOARD, write.clone());
    for i in 0..MAX_RECEIPTS + 10 {
        live.call_as(
            &format!("read-{i}"),
            spec::GET_STATE,
            json!({"what":["note"]}),
        );
    }
    assert_eq!(live.engine.receipts.order.len(), 1);
    assert_eq!(live.call_as("write", spec::BOARD, write), first);
    assert_eq!(live.topics.topics.len(), 1);
    // A repeated read reports the current state.
    let read =
        |live: &mut Live| live.call_as("again", spec::GET_STATE, json!({}))["board_rev"].clone();
    let before = read(&mut live);
    live.board(json!([{"op":"create_topic","title":"Fish"}]));
    assert_ne!(read(&mut live), before);
    // Writes are bounded.
    for i in 0..MAX_RECEIPTS + 10 {
        live.call_as(&format!("write-{i}"), spec::NOTE, json!({}));
    }
    assert_eq!(live.engine.receipts.order.len(), MAX_RECEIPTS);
    assert_eq!(live.engine.receipts.replies.len(), MAX_RECEIPTS);
}

#[test]
fn delta_hints_need_a_recording_but_can_be_resolved_after_stop() {
    let mut live = Live::new(TALK);
    let show = |intent: &str, text: &str| json!({"op":"show","kind":"suggest","text":text,"why":"Now","subject":"Party","intent":intent});
    let reply = live.call(
        spec::HINT,
        json!({"base_rev":0,"ops":[show("a", "Confirm the address")]}),
    );
    let id = reply["results"][0]["hint_id"].clone();
    live.stopping = true;
    let base = reply["new_rev"].clone();
    let reply = live.call(
        spec::HINT,
        json!({"base_rev":base,"ops":[
            show("b", "Mention the budget"),
            {"op":"resolve","hint_id":id,"turn_id":5,"quote":"120 euro","resolution":"completed"}
        ]}),
    );
    assert_eq!(statuses(&reply), ["locked", "ok"], "{reply}");
    assert_eq!(reply["results"][0]["code"], "recording_stopped");
    assert_eq!(live.hints.len(), 1);
    // The board and the note still accept the final changes.
    let reply = live.board(json!([{"op":"create_topic","title":"Rice"}]));
    assert_eq!(reply["status"], "ok");
    let reply = note(&mut live, 0, json!([section("rice", "Ben")]));
    assert_eq!(reply["status"], "ok");
}

#[test]
fn delta_resegment_matches_the_published_schema() {
    let schemas = json!(functions());
    let schema = schemas
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == spec::TRANSCRIPT)
        .unwrap()["inputSchema"]["properties"]["ops"]["items"]
        .clone();
    let op = json!({"op":"resegment","turn_ids":[1,2],"rows":[{"turn_id":2,"text":"A B"}]});
    assert_eq!(schema["additionalProperties"], false);
    for key in schema["required"].as_array().unwrap() {
        assert!(!op[key.as_str().unwrap()].is_null());
    }
    let props = &schema["properties"];
    assert_eq!(props["parts"]["items"]["additionalProperties"], false);
    assert_eq!(
        props["parts"]["items"]["required"],
        json!(["speaker", "text"])
    );
    assert_eq!(props["turn_ids"]["items"]["type"], "integer");
    assert_eq!(props["rows"]["items"]["additionalProperties"], false);
    assert_eq!(
        props["rows"]["items"]["required"],
        json!(["turn_id", "text"])
    );
    let namespace = json!(spec::tools());
    let tool = namespace[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == spec::TRANSCRIPT)
        .unwrap();
    assert_eq!(tool["inputSchema"]["properties"]["ops"]["items"], schema);
    assert!(
        schema["properties"]["op"]["enum"]
            .as_array()
            .unwrap()
            .contains(&op["op"])
    );
    let mut live = aligned(&["A", "B"]);
    let rev = live.rev("transcript_rev");
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert!(live.rows[0].hidden());
    assert_eq!(live.rows[1].visible(), "A B");
    let state = live.call(spec::GET_STATE, json!({"what":["turns"]}));
    assert_eq!(state["turns"].as_array().unwrap().len(), 1);
    assert_eq!(state["turns"][0]["text"], "A B");
    assert_eq!(state["turns"][0]["index"], 1);
}

fn aligned(words: &[&str]) -> Live {
    let text = words
        .iter()
        .enumerate()
        .map(|(i, w)| format!("[00:{i:02}] Ada · {w}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut live = Live::new(&text);
    for (i, r) in live.rows.iter_mut().enumerate() {
        r.audio_file = "audio.wav".into();
        let start = i as u64 * 1000;
        r.span = Some(crate::store::TurnSpan {
            start,
            end: start + 800,
            source: 1,
        });
    }
    live
}

fn attribute(id: u64, speaker: &str) -> Value {
    json!({"op":"attribute","turn_id":id,"speaker":speaker,"reason":"Voice in clip"})
}

fn split_turn(id: u64, left: &str, right: &str) -> Value {
    json!({"op":"attribute","turn_id":id,"reason":"Two voices","parts":[
        {"speaker":"Arnoud","text":left},{"speaker":"Speaker 2 (?)","text":right}]})
}

fn patch_captions(c: &mut crate::live::Captions, dir: &std::path::Path, ops: Value) -> Value {
    let mut live = Live::new(&c.transcript());
    live.rows = c.turns();
    live.voice_choices = json!(c.voice_choices());
    let base = live.rev("transcript_rev");
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":ops}));
    if reply["status"] == "ok" {
        c.correct_words(dir, &live.rows).unwrap();
        assert_eq!(c.transcript(), live.transcript);
    }
    reply
}

#[test]
fn batched_corrections_preserve_each_staged_part_and_replacement_split() {
    let fix = |heard: &str, likely: &str| {
        json!({"op":"correct","turn_id":1,
        "heard":heard,"likely":likely,"reason":"Audio","confidence":0.99})
    };
    for replace_split in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let feed = crate::live::Feed::default();
        crate::live::complete(&feed, dir, 1, 0, "One too. Three fore.").unwrap();
        let mut c = feed.lock().unwrap();
        c.spans.insert((0, 1), (4000, 4000));
        c.voices
            .extend(4000, vec![(0, 2000, 1), (2000, 4000, 2)])
            .unwrap();
        let split = split_turn(1, "One too.", "Three fore.");
        let reply = patch_captions(&mut c, dir, json!([split]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        let (second, expected) = if replace_split {
            (
                split_turn(1, "One", "two. Three fore."),
                ["One ", "two. Three fore."],
            )
        } else {
            c.name_voice(dir, 2, "Bob").unwrap();
            (fix("fore", "four"), ["One two. ", "Three four."])
        };
        let reply = patch_captions(&mut c, dir, json!([fix("too", "two"), second]));
        assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
        let raw = &c.turns[&(0, 1)];
        assert_eq!(raw.dialogue[1].speaker, "Speaker 2 (?)");
        c.name_voice(dir, 2, "Robert").unwrap();
        let doc = crate::store::document(dir).unwrap();
        assert_eq!(doc.turns, c.turns());
        let row = &doc.turns[0];
        assert!(row.attribution.is_some());
        let parts = row.parts(&doc.transcript);
        assert_eq!(parts.len(), 2);
        assert_eq!([parts[0].text.as_str(), parts[1].text.as_str()], expected);
        assert_eq!(parts[1].speaker, "Robert");
        assert!(row.supports("One too. Three fore."));
    }
}

#[test]
fn astra_can_revise_its_named_split_until_a_voice_is_confirmed() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let feed = crate::live::Feed::default();
    crate::live::complete(&feed, dir, 1, 0, "Who? I will.").unwrap();
    let mut c = feed.lock().unwrap();
    c.spans.insert((0, 1), (2000, 2000));
    c.voices
        .extend(2000, vec![(0, 1000, 1), (1000, 2000, 2)])
        .unwrap();
    let mut split = split_turn(1, "Who?", "I will.");
    for name in ["Arnoud", "Arnaud"] {
        split["parts"][0]["speaker"] = json!(name);
        let reply = patch_captions(&mut c, dir, json!([split]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        assert_eq!(c.turns()[0].dialogue[0].speaker, name);
    }
    c.name_voice(dir, 2, "Bob").unwrap();
    let before = c.turns();
    assert!(before[0].speaker_locked);
    assert_eq!(before[0].dialogue[1].speaker, "Bob");
    let reply = patch_captions(&mut c, dir, json!([split, attribute(1, "Sam")]));
    for result in reply["results"].as_array().unwrap() {
        assert_eq!(result["code"], "protected_speaker", "{reply}");
    }
    assert_eq!(c.turns(), before);
}

#[test]
fn attributed_split_survives_rescore_and_correct_uses_raw_voice_ids() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let feed = crate::live::Feed::default();
    crate::live::complete(&feed, dir, 1, 0, "One two. Three fore.").unwrap();
    let mut c = feed.lock().unwrap();
    c.spans.insert((0, 1), (4000, 4000));
    c.voices.separate = true;
    c.voices.status = Some("ready");
    c.voices
        .extend(4000, vec![(0, 1000, 1), (1000, 4000, 2)])
        .unwrap();
    assert!(!crate::voices::reusable(&c, 4000));
    let mut split = split_turn(1, "One two.", "Three fore.");
    split["parts"][0]["speaker"] = json!("Speaker 1");
    let reply = patch_captions(&mut c, dir, json!([split]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    let before = c.turns();
    assert_eq!(before[0].dialogue.len(), 2);
    assert!(!crate::voices::rescore_twice(&mut c, vec![2; 50]));
    assert_eq!(c.turns(), before);
    let fix = |heard: &str, likely: &str| {
        json!([{"op":"correct","turn_id":1,
        "heard":heard,"likely":likely,"reason":"Audio","confidence":0.99}])
    };
    let crossed = patch_captions(&mut c, dir, fix("two. Three", "too. Tree"));
    assert_eq!(
        crossed["results"][0]["code"], "speaker_boundary",
        "{crossed}"
    );
    assert_eq!(c.turns(), before);
    c.name_voice(dir, 2, "Bob").unwrap();
    assert_eq!(c.turns()[0].dialogue[1].speaker, "Bob");
    let reply = patch_captions(&mut c, dir, fix("fore", "four"));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    c.name_voice(dir, 2, "Robert").unwrap();
    let row = &c.turns()[0];
    assert_eq!(row.dialogue[1].speaker, "Robert");
    assert_eq!(row.dialogue[1].text, "Three four.");
    assert!(row.supports("One two. Three fore."));
}

#[test]
fn whole_attribution_skips_alignment_and_accepts_only_known_numbers() {
    let temp = tempfile::tempdir().unwrap();
    let feed = crate::live::Feed::default();
    crate::live::complete(&feed, temp.path(), 1, 0, "One two").unwrap();
    let mut c = feed.lock().unwrap();
    c.spans.insert((0, 1), (2000, 2000));
    c.voices.separate = true;
    c.voices.status = Some("ready");
    c.voices
        .extend(2000, vec![(0, 1000, 1), (1000, 2000, 2)])
        .unwrap();
    assert!(!crate::voices::reusable(&c, 2000));
    for label in ["Speaker 99 (?)", "Speaker 99", "Mówca 99"] {
        let reply = patch_captions(&mut c, temp.path(), json!([attribute(1, label)]));
        assert_eq!(reply["results"][0]["code"], "unknown_voice", "{reply}");
    }
    let reply = patch_captions(&mut c, temp.path(), json!([attribute(1, "Speaker 1")]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert!(c.transcript().contains("Speaker 1 (?) · One two"));
    assert!(crate::voices::reusable(&c, 2000));
}

#[test]
fn naming_an_attributed_voice_keeps_recovery_original_and_stop_undo() {
    use crate::{
        quality::{Action, Archive, capture},
        store,
    };
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let feed = crate::live::Feed::default();
    crate::live::complete(&feed, dir, 1, 0, "First").unwrap();
    crate::live::complete(&feed, dir, 1, 1000, "Next").unwrap();
    let mut c = feed.lock().unwrap();
    c.audio_file = "audio.wav".into();
    c.spans.insert((0, 1), (1000, 1000));
    c.spans.insert((1000, 1), (2000, 1000));
    c.voices
        .extend(2000, vec![(0, 1000, 1), (1000, 2000, 2)])
        .unwrap();
    let reply = patch_captions(&mut c, dir, json!([attribute(2, "Speaker 1 (?)")]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    c.name_voice(dir, 1, "Ada").unwrap();
    let text = c.transcript();
    assert_eq!(text, "[00:00] Ada · First\n[00:01] Ada · Next");
    let original = "[00:00] Ada · First\n[00:01] Speaker 2 (?) · Next";
    let mut recovered = Archive::load(dir, &text, 2000, "en").unwrap();
    recovered.edit(Action::Undo).unwrap();
    assert_eq!(recovered.replay_document().0, original);
    let settings = serde_json::from_value(json!({"account":"test","model":"whisper","languages":["en"],"delay":"medium","keywords":[],"context":""})).unwrap();
    capture(dir, &c, "audio.wav", &settings).unwrap();
    assert_eq!(
        std::fs::read(dir.join("transcript-original.txt")).unwrap(),
        original.as_bytes()
    );
    let mut archive = Archive::load(dir, &text, 2000, "en").unwrap();
    let before = archive.clone();
    archive.edit(Action::Undo).unwrap();
    archive.commit(dir, &before, &text).unwrap();
    let doc = store::document(dir).unwrap();
    assert_eq!(doc.transcript, original);
    assert!(doc.turns[1].attribution.is_none());
}

#[test]
fn naming_a_voice_in_an_attributed_split_keeps_recovery_original_and_stop_undo() {
    use crate::{
        quality::{Action, Archive, capture},
        store,
    };
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let feed = crate::live::Feed::default();
    crate::live::complete(&feed, dir, 1, 0, "First half Second half").unwrap();
    crate::live::complete(&feed, dir, 1, 1000, "Other").unwrap();
    let mut c = feed.lock().unwrap();
    c.audio_file = "audio.wav".into();
    c.spans.insert((0, 1), (1000, 1000));
    c.spans.insert((1000, 1), (2000, 1000));
    c.voices
        .extend(2000, vec![(0, 1000, 1), (1000, 2000, 2)])
        .unwrap();
    let reply = patch_captions(
        &mut c,
        dir,
        json!([split_turn(1, "First half", "Second half")]),
    );
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    c.name_voice(dir, 2, "Bob").unwrap();
    let text = c.transcript();
    assert_eq!(
        text,
        "[00:00] Rozmówcy · First half Second half\n[00:01] Bob · Other"
    );
    assert_eq!(c.turns()[0].dialogue[1].speaker, "Bob");
    let original = "[00:00] Speaker 1 (?) · First half Second half\n[00:01] Bob · Other";
    let mut recovered = Archive::load(dir, &text, 2000, "en").unwrap();
    recovered.edit(Action::Undo).unwrap();
    assert_eq!(recovered.replay_document().0, original);
    let settings = serde_json::from_value(json!({"account":"test","model":"whisper","languages":["en"],"delay":"medium","keywords":[],"context":""})).unwrap();
    capture(dir, &c, "audio.wav", &settings).unwrap();
    assert_eq!(
        std::fs::read(dir.join("transcript-original.txt")).unwrap(),
        original.as_bytes()
    );
    let mut archive = Archive::load(dir, &text, 2000, "en").unwrap();
    let before = archive.clone();
    archive.edit(Action::Undo).unwrap();
    archive.commit(dir, &before, &text).unwrap();
    let doc = store::document(dir).unwrap();
    assert_eq!(doc.transcript, original);
    assert!(doc.turns[0].attribution.is_none());
    assert!(doc.turns[0].dialogue.is_empty());
}

#[test]
fn naming_the_attributed_voice_preserves_a_join() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let feed = crate::live::Feed::default();
    crate::live::complete(&feed, dir, 1, 0, "We leave").unwrap();
    crate::live::complete(&feed, dir, 1, 1000, "on Friday").unwrap();
    let mut c = feed.lock().unwrap();
    c.audio_file = "audio.wav".into();
    c.spans.insert((0, 1), (1000, 1000));
    c.spans.insert((1000, 1), (2000, 1000));
    c.turns.get_mut(&(0, 1)).unwrap().turn_id = 29;
    c.turns.get_mut(&(1000, 1)).unwrap().turn_id = 30;
    c.voices
        .extend(2000, vec![(0, 1000, 1), (1000, 2000, 2)])
        .unwrap();
    assert!(c.transcript().contains("Speaker 2 (?) · on Friday"));
    let ops = json!([
        attribute(30, "Speaker 1"),
        boundary(&[29, 30], &["We leave on Friday"])
    ]);
    let reply = patch_captions(&mut c, dir, ops);
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    for (number, name, expected) in [(2, "Bob", "Speaker 1 (?)"), (1, "Ada", "Ada")] {
        c.name_voice(dir, number, name).unwrap();
        assert!(c.turns()[1].hidden());
        assert_eq!(
            c.transcript(),
            format!("[00:00] {expected} · We leave on Friday\n[00:01] {expected} · ")
        );
        assert_eq!(
            crate::store::document(dir).unwrap().transcript,
            c.transcript()
        );
    }
}

#[test]
fn astra_can_revise_its_name_until_someone_confirms_it() {
    let mut live = aligned(&["Hello"]);
    live.transcript = live.transcript.replace("Ada", "Rozmówcy");
    for name in ["Arnoud", "Arnaud"] {
        let base = live.rev("transcript_rev");
        let reply = live.call(
            spec::TRANSCRIPT,
            json!({"base_rev":base,"ops":[attribute(1,name)]}),
        );
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        assert_eq!(live.transcript, format!("[00:00] {name} · Hello"));
    }
    assert_eq!(
        live.rows[0].attribution.as_ref().unwrap().previous,
        "Rozmówcy"
    );
    live.rows[0].speaker_locked = true;
    let base = live.rev("transcript_rev");
    let reply = live.call(
        spec::TRANSCRIPT,
        json!({"base_rev":base,"ops":[attribute(1,"Ben")]}),
    );
    assert_eq!(statuses(&reply), ["locked"]);
}

#[test]
fn attribute_remote_speaker_and_join_share_a_revision() {
    let mut live = aligned(&["We leave", "on Friday"]);
    live.transcript = live.transcript.replace("Ada", "Speaker 1 (?)");
    live.voice_choices = json!([[1, null], [2, null]]);
    live.rows[0].turn_id = 29;
    live.rows[1].turn_id = 30;
    let base = live.rev("transcript_rev");
    live.engine.deliver(&live.transcript, &live.rows);
    let change = attribute(30, "Speaker 2 (?)");
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":[change]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert!(live.transcript.contains("Speaker 2 (?) · on Friday"));
    assert_eq!(live.rev("transcript_rev"), base + 1);
    assert!(live.engine.edited(&live.transcript, &live.rows).is_empty());
    let edit = attribute(30, "Speaker 1 (?)");
    let stale = live.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":[edit]}));
    assert_eq!(statuses(&stale), ["stale"]);
    let join = boundary(&[29, 30], &["We leave on Friday"]);
    let reply = live.call(
        spec::TRANSCRIPT,
        json!({"base_rev":base+1,"ops":[edit,join]}),
    );
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    assert!(live.rows[1].hidden());
    assert_eq!(live.rows[0].visible(), "We leave on Friday");
    assert_eq!(live.rev("transcript_rev"), base + 2);
    assert!(!live.transcript.contains("Speaker 2"));
    let split = split_turn(29, "We leave", "on Friday");
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":base+2,"ops":[split]}));
    assert_eq!(statuses(&reply), ["locked"]);
}

#[test]
fn attribute_rejects_protected_sources_and_lossy_splits() {
    for case in [
        "mic",
        "Ja",
        "muted",
        "command",
        "private",
        "manual",
        "renamed",
        "teams",
        "named split",
        "no span",
    ] {
        let mut live = aligned(&["Who? I will."]);
        let row = &mut live.rows[0];
        let name = match case {
            "Ja" => "Ja",
            "muted" => crate::live::MUTED,
            "command" => crate::live::COMMAND,
            "teams" => "Ada",
            _ => "Speaker 1 (?)",
        };
        live.transcript = live.transcript.replace("Ada", name);
        match case {
            "mic" => row.span.as_mut().unwrap().source = 0,
            "private" => row.private_audio = true,
            "manual" => row.manual_edit = Some(row.raw_text.clone()),
            "renamed" => row.speaker_locked = true,
            "no span" => row.span = None,
            "named split" => row.dialogue.push(crate::store::SpeakerPart {
                start: 0,
                speaker: "Sam".into(),
                text: "Who?".into(),
            }),
            _ => {}
        }
        let base = live.rev("transcript_rev");
        let before = live.rows.clone();
        let reply = live.call(
            spec::TRANSCRIPT,
            json!({"base_rev":base,"ops":[attribute(1,"Arnoud"),split_turn(1,"Who?","I will.")]}),
        );
        assert_eq!(statuses(&reply), ["locked", "locked"], "{case}: {reply}");
        assert_eq!(live.rows, before);
    }
    let mut live = aligned(&["Who? I will."]);
    live.transcript = live.transcript.replace("Ada", "Rozmówcy");
    let base = live.rev("transcript_rev");
    let mut same = split_turn(1, "Who?", "I will.");
    same["parts"][1]["speaker"] = json!("Arnoud");
    let mut both = split_turn(1, "Who?", "I will.");
    both["speaker"] = json!("Ben");
    let ops = json!([
        attribute(1, "Ja"),
        attribute(1, "Ada · Ben"),
        same,
        both,
        split_turn(1, "Who?", "I won't."),
        split_turn(1, "Who? I wi", "ll."),
        split_turn(1, "", "Who? I will.")
    ]);
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":ops}));
    assert_eq!(statuses(&reply), ["invalid"; 7], "{reply}");
    assert_eq!(live.rev("transcript_rev"), base);
}

#[test]
fn attribute_survives_disk_failure_stop_reload_and_undo_with_evidence() {
    use crate::{
        live,
        quality::{Action, Archive, capture},
        store,
    };
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let feed = live::Captions::resume(String::new(), 0);
    {
        let mut c = feed.lock().unwrap();
        c.audio_file = "audio.wav".into();
        c.spans.insert((0, 1), (980, 800));
        c.spans.insert((1000, 1), (1002, 2));
    }
    live::complete(&feed, dir, 1, 0, "Who pays?").unwrap();
    live::complete(&feed, dir, 1, 1000, "I will.  Thanks!").unwrap();
    let mut c = feed.lock().unwrap();
    let original = c.transcript();
    let rows = c.turns();
    let mut live = Live::new(&original);
    live.rows.clone_from(&rows);
    live.voice_choices = json!([[1, null], [2, null]]);
    let topic =
        live.board(json!([{"op":"create_topic","title":"Order"}]))["results"][0]["topic_id"]
            .clone();
    let fact = live.fact(topic.as_str().unwrap(), 2, "I will.  Thanks!", "Payment");
    let q = live.board(json!([{"op":"open_question","topic_id":topic,"text":"Who pays?","intent":"payment","turn_ids":[1]}]));
    assert_eq!(statuses(&q), ["ok"]);
    store::save_topics(dir, &live.topics).unwrap();
    let base = live.rev("transcript_rev");
    let reply = live.call(
        spec::TRANSCRIPT,
        json!({"base_rev":base,"ops":[attribute(1,"Arnoud"),split_turn(2,"I will.","Thanks!")]}),
    );
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    let blocker = dir.join("turns.tmp");
    std::fs::create_dir(&blocker).unwrap();
    assert!(c.correct_words(dir, &live.rows).is_err());
    assert_eq!(c.transcript(), original);
    assert_eq!(c.turns(), rows);
    assert_eq!(store::document(dir).unwrap().transcript, original);
    std::fs::remove_dir(blocker).unwrap();
    c.correct_words(dir, &live.rows).unwrap();
    assert_eq!(c.transcript(), live.transcript);
    assert_eq!(c.turns(), live.rows);
    // Recovery can reconstruct the same Undo even before Stop wrote quality.json.
    let mut recovered = Archive::load(dir, &live.transcript, 2000, "en").unwrap();
    recovered.edit(Action::Undo).unwrap();
    assert_eq!(
        recovered.replay_document(),
        (original.clone(), rows.clone())
    );
    let settings = serde_json::from_value(json!({"account":"test","model":"whisper","languages":["en"],"delay":"medium","keywords":[],"context":""})).unwrap();
    capture(dir, &c, "audio.wav", &settings).unwrap();
    for undo in [false, true] {
        let doc = store::document(dir).unwrap();
        assert_eq!(
            std::fs::read(dir.join("transcript-original.txt")).unwrap(),
            original.as_bytes()
        );
        let mut topics = store::topics(dir).unwrap();
        conversation::reconcile_turns(&mut topics, &doc.transcript, &doc.turns);
        assert!(topics.topics[0].related.iter().any(|r| r.entry_id == fact));
        assert_eq!(topics.topics[0].questions.len(), 1);
        assert!(doc.turns[1].supports("I will.  Thanks!"));
        if undo {
            assert_eq!(doc.transcript, original);
            assert_eq!(doc.turns, rows);
            break;
        }
        assert_eq!(doc.turns, live.rows);
        assert_eq!(doc.turns.len(), 2);
        let row = &doc.turns[1];
        assert_eq!(row.span, rows[1].span);
        assert_eq!(row.raw_text, rows[1].raw_text);
        assert_eq!(row.turn_id, rows[1].turn_id);
        assert!(row.dialogue.iter().all(|p| (1000..1002).contains(&p.start)));
        assert_eq!(
            store::dialogue(&doc.transcript, &doc.turns),
            "[00:00] Arnoud · Who pays?\n[00:01] Arnoud · I will.\n[00:01] Speaker 2 (?) · Thanks!"
        );
        let mut archive = Archive::load(dir, &doc.transcript, 2000, "en").unwrap();
        let before = archive.clone();
        archive.edit(Action::Undo).unwrap();
        archive.commit(dir, &before, &doc.transcript).unwrap();
    }
}

fn boundary(ids: &[u64], words: &[&str]) -> Value {
    let rows = ids
        .iter()
        .zip(words)
        .map(|(id, text)| json!({"turn_id":id,"text":text}))
        .collect::<Vec<_>>();
    json!({"op":"resegment","turn_ids":ids,"rows":rows})
}

#[test]
fn delta_resegment_conserves_unicode_and_physical_evidence() {
    for (before, after) in [
        (
            ["...ale kluczowe: dalsza", "krawędź, ta od nas pozostaje..."],
            ["...ale kluczowe:", "dalsza krawędź, ta od nas pozostaje..."],
        ),
        (
            ["...ale kluczowe: dalsza", "krawędź, ta od nas pozostaje..."],
            ["...ale kluczowe.", "Dalsza krawędź, ta od nas pozostaje..."],
        ),
        (["Straße über", "Öl"], ["STRAẞE!", "Über Öl"]),
        (["Příliš žluťoučký", "kůň"], ["Příliš", "Žluťoučký kůň"]),
        (["Привет мир", "再見"], ["ПРИВЕТ", "Мир。再見"]),
        (["寿司三", "つください"], ["寿司", "三つください。"]),
    ] {
        let mut live = aligned(&before);
        let original = live.rows.clone();
        let base = live.rev("transcript_rev");
        let args = json!({"base_rev":base,"ops":[boundary(&[1,2], &after)]});
        let reply = live.call_as("join", spec::TRANSCRIPT, args.clone());
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        assert_eq!(live.call_as("join", spec::TRANSCRIPT, args), reply);
        assert_eq!(live.rev("transcript_rev"), base + 1);
        for (i, row) in live.rows.iter().enumerate() {
            assert_eq!(row.visible(), after[i]);
            assert_eq!(row.evidence_text(), after[i]);
            assert!(row.supports(before[i]));
            let mut underlying = row.clone();
            assert_eq!(underlying.resegment.take().unwrap().group, [1, 2]);
            assert_eq!(underlying, original[i]);
        }
    }
}

#[test]
fn delta_resegment_rejects_invalid_groups_without_side_effects() {
    for case in 0..18 {
        let mut live = aligned(&["A", "ß", "C", "D", "E"]);
        let mut op = boundary(&[1, 2], &["A ß"]);
        match case {
            0 => op = boundary(&[1, 2], &["A ss"]),
            1 => op = boundary(&[1, 3], &["A C"]),
            2 => live.transcript = live.transcript.replacen("Ada", "Ben", 1),
            3 => live.rows[1].span.as_mut().unwrap().source = 0,
            4 => live.rows[1].audio_file = "audio-0002.wav".into(),
            5 => live.rows[1].manual_edit = Some("ß".into()),
            6 => live.transcript = live.transcript.replace("Ada", crate::live::MUTED),
            7 => live.transcript = live.transcript.replace("Ada", crate::live::COMMAND),
            8 => live.rows[1].private_audio = true,
            9 => live.rows[1].dialogue.push(crate::store::SpeakerPart {
                start: 0,
                speaker: "Bob".into(),
                text: "ß".into(),
            }),
            10 => op["rows"] = json!([{"turn_id":1,"text":"A"},{"turn_id":1,"text":"ß"}]),
            11 => op["rows"] = json!([{"turn_id":2,"text":"A"},{"turn_id":1,"text":"ß"}]),
            12 => op["rows"][0]["turn_id"] = json!(3),
            13 => op = boundary(&[1, 2], &["A\nß"]),
            14 => op = boundary(&[1, 2, 3, 4, 5], &["A ß C D E"]),
            15 => op = boundary(&[1], &["A"]),
            16 => live.rows[0].span = None,
            _ => {
                live = aligned(&["!", "."]);
                op = boundary(&[1, 2], &["", ""]);
            }
        }
        let original = live.rows.clone();
        let base = live.rev("transcript_rev");
        let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":[op]}));
        assert_eq!(reply["status"], "rejected", "case {case}: {reply}");
        assert_eq!(live.rows, original);
        assert_eq!(reply["new_rev"], base);
    }
}

#[test]
fn delta_resegment_checks_every_revision_and_composes_with_correct() {
    let mut live = aligned(&["A", "B", "C", "D", "Rice", "and", "soja", "souce"]);
    let base = live.rev("transcript_rev");
    live.rows[3].span.as_mut().unwrap().end += 10;
    let fix = json!({"op":"correct","turn_id":8,"heard":"souce","likely":"sauce","reason":"Audio","confidence":0.99});
    let args = json!({"base_rev":base,"ops":[
        boundary(&[1,2,3,4],&["A B C D"]),
        boundary(&[1,2],&["wrong"]),
        fix,
        boundary(&[5,6,7,8],&["Rice and","soja sauce"])
    ]});
    let reply = live.call_as("mix", spec::TRANSCRIPT, args.clone());
    assert_eq!(
        statuses(&reply),
        ["stale", "invalid", "ok", "ok"],
        "{reply}"
    );
    assert_eq!(reply["status"], "partial");
    assert_eq!(live.call_as("mix", spec::TRANSCRIPT, args), reply);
    assert_eq!(live.rows[5].visible(), "soja sauce");
    assert!(live.rows[6].hidden() && live.rows[7].hidden());
    let state = live.call(spec::GET_STATE, json!({"what":["turns"],"limit":2}));
    assert_eq!(state["turns"][0]["text"], "Rice and");
    let base = live.rev("transcript_rev");
    let fix = json!({"op":"correct","turn_id":6,"heard":"soja","likely":"soy","reason":"Audio","confidence":0.99});
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":[fix]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert_eq!(live.rows[5].visible(), "soy sauce");
    assert_eq!(live.rows[5].raw_text, "and");
}

/// Captions read before edit number `seen` that a correction changed.
fn changed(live: &Live, seen: usize) -> Vec<u64> {
    let read = live.rows.iter().map(|r| (r.turn_id, seen)).collect();
    live.edits.corrected(0, &read).into_iter().collect()
}

#[test]
fn corrections_count_for_the_caption_that_held_the_words_when_it_was_read() {
    let fix = |id: u64, heard: &str, likely: &str| json!({"op":"correct","turn_id":id,"heard":heard,"likely":likely,"reason":"Audio","confidence":0.99});
    let patch = |live: &mut Live, op: Value| {
        live.engine.separate_editor = true;
        let rev = live.rev("transcript_rev");
        let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
    };
    // Both captions survive and hold independent facts, with the same figure.
    let before = ["We pay 20 euro. The launch", "is on 20 March"];
    let moved = || boundary(&[1, 2], &["We pay 20 euro.", "The launch is on 20 March"]);

    let mut live = aligned(&before);
    patch(&mut live, moved());
    assert!(changed(&live, 0).is_empty());
    patch(&mut live, fix(2, "20", "12"));
    assert_eq!(changed(&live, 0), [2]);
    assert_eq!(changed(&live, 1), [2]);
    // Read again after the correction, both are right.
    assert!(changed(&live, 2).is_empty());

    let mut live = aligned(&before);
    patch(&mut live, moved());
    // A longer and a shorter correction shift what follows them.
    patch(&mut live, fix(1, "euro", "Swiss francs"));
    patch(&mut live, fix(2, "launch", "gig"));
    assert_eq!(changed(&live, 0), [1]);
    assert_eq!(changed(&live, 1), [1, 2]);
    patch(&mut live, fix(2, "March", "May"));
    assert_eq!(changed(&live, 0), [1, 2]);

    // The date itself moved. Its old caption is gone.
    let mut live = aligned(&["The launch is on", "20 March"]);
    patch(&mut live, boundary(&[1, 2], &["The launch is on 20 March"]));
    patch(&mut live, fix(1, "20", "12"));
    assert_eq!(changed(&live, 0), [2]);
    assert_eq!(changed(&live, 1), [1]);
    // One correction can span the former boundary.
    let mut live = aligned(&["The launch is on", "20 March"]);
    patch(&mut live, boundary(&[1, 2], &["The launch is on 20 March"]));
    patch(&mut live, fix(1, "on 20", "after 12"));
    assert_eq!(changed(&live, 0), [1, 2]);

    let mut live = aligned(&before);
    let mut spelling = fix(2, "March", "Marsh");
    spelling["spelling_only"] = json!(true);
    patch(&mut live, spelling);
    assert!(changed(&live, 0).is_empty());
    // The agent's own corrections are no news to it.
    live.engine.separate_editor = false;
    let rev = live.rev("transcript_rev");
    let reply = live.call(
        spec::TRANSCRIPT,
        json!({"base_rev":rev,"ops":[fix(2, "20", "12")]}),
    );
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert!(changed(&live, 0).is_empty());
}

#[test]
fn a_correction_across_joined_captions_changes_only_the_words_it_replaces() {
    // Captions, spelling fix, correction that matters, captions it changed.
    type Case<'a> = ([&'a str; 2], Option<[&'a str; 2]>, [&'a str; 2], &'a [u64]);
    let cases: [Case; 30] = [
        (
            ["budżeeet", "20 zł"],
            Some(["budżeeet 20", "budżet 20"]),
            ["20", "12"],
            &[2],
        ),
        // Both words are respelled, or one becomes two.
        (
            ["budżeeet", "dwadzieśca zł"],
            Some(["budżeeet dwadzieśca", "budżet dwadzieścia"]),
            ["dwadzieścia", "dwanaście"],
            &[2],
        ),
        (
            ["budżeeet", "dwadzieścia zł"],
            Some(["budżeeet dwadzieścia", "budżet dwa dzieścia"]),
            ["dwa", "trzy"],
            &[2],
        ),
        // The correction quotes words that it leaves alone.
        (["budżet", "20 zł"], None, ["budżet 20", "budżet 12"], &[2]),
        (["budżet 20", "zł"], None, ["20 zł", "12 zł"], &[1]),
        (["budżet", "20 zł"], None, ["budżet 20", "budżet 120"], &[2]),
        // New words say something about the words on both sides.
        (["budżet", "20 zł"], None, ["20", "nie 20"], &[1, 2]),
        (
            ["budżet", "20 zł"],
            None,
            ["budżet", "budżet wynosi"],
            &[1, 2],
        ),
        (
            ["we will", "ship Friday"],
            None,
            ["will ship", "can not ship"],
            &[1, 2],
        ),
        (
            ["we will", "ship Friday"],
            None,
            ["will", "can not"],
            &[1, 2],
        ),
        (
            ["we will", "ship Friday"],
            None,
            ["we will", "we can"],
            &[1],
        ),
        (
            ["budżet", "20 zł"],
            None,
            ["budżet 20", "budżet nie 20"],
            &[1, 2],
        ),
        // Different words can share letters.
        // It does not matter which letters the new words share with the old.
        (
            ["we will", "ship Friday"],
            None,
            ["will ship", "do not ship"],
            &[1, 2],
        ),
        (
            ["we will", "ship Friday"],
            None,
            ["will", "will not"],
            &[1, 2],
        ),
        (
            ["for", "forty people"],
            None,
            ["for forty", "forty four"],
            &[1, 2],
        ),
        (["not", "20 zł"], None, ["not 20", "20"], &[1]),
        // The same word follows in the next caption, or comes before.
        (
            ["we need seats for", "for four"],
            None,
            ["seats for", "seats"],
            &[1],
        ),
        (["ten or", "or so"], None, ["or so", "so"], &[2]),
        // Words are joined and shortened together.
        (
            ["Micro sofft", "bee"],
            Some(["Micro sofft bee", "Microsoft B"]),
            ["B", "C"],
            &[2],
        ),
        (
            ["Micro sofft", "bee"],
            Some(["Micro sofft bee", "Microsoft B"]),
            ["Microsoft", "Google"],
            &[1],
        ),
        (
            ["the bi", "wait here"],
            Some(["bi wait", "bee await"]),
            ["await", "stay"],
            &[2],
        ),
        // Only the case, the spaces or the punctuation changes.
        (["we have 20", "MB left"], None, ["20 MB", "20 Mb"], &[2]),
        (["we have 20", "MB left"], None, ["20 MB", "12 Mb"], &[1, 2]),
        (
            ["it goes a", "part now"],
            None,
            ["a part", "apart"],
            &[1, 2],
        ),
        (["we go", "on Friday"], None, ["Friday", "Friday?"], &[2]),
        // Punctuation and wording change together.
        (
            ["We can ship.", "Friday morning"],
            None,
            ["ship. Friday", "ship? Monday"],
            &[1, 2],
        ),
        (
            ["We can ship.", "Friday morning"],
            None,
            ["ship. Friday", "ship. Monday"],
            &[2],
        ),
        // Unspaced text joins two captions in one word.
        (["预算", "20元"], None, ["预算20元", "预算12元"], &[2]),
        (["预算", "20元"], None, ["预算20元", "预算210元"], &[2]),
        (["预算", "20元"], None, ["预算20元", "预算约20元"], &[1, 2]),
    ];
    for (before, spelling, [heard, likely], expected) in cases {
        let mut live = aligned(&before);
        live.engine.separate_editor = true;
        let patch = |live: &mut Live, op: Value| {
            let rev = live.rev("transcript_rev");
            let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
            assert_eq!(statuses(&reply), ["ok"], "{before:?} {reply}");
        };
        let fix = |heard: &str, likely: &str, spelling: bool| json!({"op":"correct","turn_id":1,"heard":heard,"likely":likely,"reason":"Audio","confidence":0.99,"spelling_only":spelling});
        let space = if before[0] == "预算" { "" } else { " " };
        patch(&mut live, boundary(&[1, 2], &[&before.join(space)]));
        if let Some([heard, likely]) = spelling {
            patch(&mut live, fix(heard, likely, true));
            assert!(changed(&live, 0).is_empty());
        }
        patch(&mut live, fix(heard, likely, false));
        assert_eq!(changed(&live, 0), expected, "{before:?} {heard} {likely}");
        // A hint that is still being written depends on the same captions.
        let read = live.rows.iter().map(|r| (r.turn_id, 0)).collect();
        let found = live.edits.outdated(&read, &live.rows);
        let found = found.into_iter().collect::<Vec<_>>();
        assert_eq!(found, expected, "in flight: {before:?} {heard} {likely}");
    }
}

#[test]
fn a_correction_that_was_taken_back_after_a_join_is_recognized() {
    // Captions, corrections after joining them, captions that read differently.
    type Case<'a> = ([&'a str; 2], &'a [[&'a str; 2]], &'a [u64]);
    let cases: [Case; 16] = [
        (
            ["the launch is on", "20 March"],
            &[["20", "12"], ["12", "20"]],
            &[],
        ),
        (
            ["the launch is on", "20 March"],
            &[["20", "12"], ["12 March", "20 March"]],
            &[],
        ),
        (
            ["the launch is on", "20 March"],
            &[["20", "12"], ["12", "13"]],
            &[2],
        ),
        (
            ["the launch is on", "20 March"],
            &[["20", "12"], ["launch", "gig"], ["12", "20"]],
            &[1],
        ),
        (
            ["预算", "20元"],
            &[["预算20元", "预算12元"], ["预算12元", "预算20元"]],
            &[],
        ),
        // What normalization hides still counts.
        (["we have 20", "MB left"], &[["MB", "Mb"]], &[2]),
        (
            ["we have 20", "MB left"],
            &[["MB", "Mb"], ["Mb", "MB"]],
            &[],
        ),
        (["we go", "on Friday"], &[["Friday", "Friday?"]], &[2]),
        // A word between both captions concerns both.
        (
            ["the price is", "20 zł"],
            &[["is 20", "is not 20"]],
            &[1, 2],
        ),
        (
            ["the price is", "20 zł"],
            &[["is 20", "is not 20"], ["not 20", "20"]],
            &[],
        ),
        (
            ["the price is not", "20 zł"],
            &[["not 20", "20"], ["20", "not 20"]],
            &[],
        ),
        // The space between both captions was removed, then put back.
        (["it goes a", "part now"], &[["a part", "apart"]], &[1, 2]),
        (
            ["it goes a", "part now"],
            &[["a part", "apart"], ["apart", "a part"]],
            &[],
        ),
        // Each caption is restored on its own.
        (
            ["the launch in March", "for ten people"],
            &[["March for ten", "April for twelve"], ["April", "March"]],
            &[2],
        ),
        (
            ["the launch in March", "for ten people"],
            &[["March for ten", "April for twelve"], ["twelve", "ten"]],
            &[1],
        ),
        (
            ["We can ship.", "Friday"],
            &[["ship. Friday", "ship? Monday"], ["Monday", "Friday"]],
            &[1],
        ),
    ];
    for (before, corrections, expected) in cases {
        let mut live = aligned(&before);
        live.engine.separate_editor = true;
        let read = live.rows.iter().map(|r| (r.turn_id, 0)).collect();
        let space = if before[0].is_ascii() { " " } else { "" };
        let mut ops = vec![boundary(&[1, 2], &[&before.join(space)])];
        ops.extend(corrections.iter().map(|[heard, likely]| json!({"op":"correct","turn_id":1,"heard":heard,"likely":likely,"reason":"Audio","confidence":0.99})));
        for op in ops {
            let rev = live.rev("transcript_rev");
            let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
            assert_eq!(statuses(&reply), ["ok"], "{before:?} {reply}");
        }
        let found = live.edits.outdated(&read, &live.rows);
        let found = found.into_iter().collect::<Vec<_>>();
        assert_eq!(found, expected, "{before:?} {corrections:?}");
    }
}

#[test]
fn added_words_concern_the_captions_on_both_sides() {
    let join = |words: &[&str]| boundary(&[1, 2], words);
    let fix = |heard: &str, likely: &str| json!({"op":"correct","turn_id":1,"heard":heard,"likely":likely,"reason":"Audio","confidence":0.99});
    // Captions, edits, then captions that a hint in flight and a hint that was
    // shown before the last edit can no longer rely on.
    type Case<'a> = ([&'a str; 2], Vec<Value>, &'a [u64], &'a [u64]);
    let cases: [Case; 17] = [
        // The added word moves to the next caption.
        (
            ["we can", "ship Friday"],
            vec![
                join(&["we can ship", "Friday"]),
                fix("can ship", "can not ship"),
                join(&["we can", "not ship Friday"]),
            ],
            &[1, 2],
            &[],
        ),
        (
            ["we can", "ship Friday"],
            vec![
                join(&["we can ship", "Friday"]),
                fix("can ship", "can not ship"),
                fix("can not", "can"),
                join(&["we can", "ship Friday"]),
            ],
            &[],
            &[],
        ),
        // A word is replaced by two, next to a caption that keeps its own words.
        (
            ["we will", "ship Friday"],
            vec![
                join(&["we will ship", "Friday"]),
                fix("will ship", "do not ship"),
            ],
            &[1, 2],
            &[1, 2],
        ),
        (
            ["we will", "ship Friday"],
            vec![
                join(&["we will ship", "Friday"]),
                fix("will ship", "can not ship"),
            ],
            &[1, 2],
            &[1, 2],
        ),
        (
            ["we will", "ship Friday"],
            vec![
                join(&["we will ship", "Friday"]),
                fix("will ship", "do not ship"),
                fix("do not ship", "will ship"),
            ],
            &[],
            &[1, 2],
        ),
        (
            ["we will", "ship Friday"],
            vec![
                join(&["we will ship", "Friday"]),
                fix("will ship", "do not ship"),
                join(&["we do not", "ship Friday"]),
            ],
            &[1, 2],
            &[],
        ),
        // A removed word comes back, with or without words after it.
        (
            ["we pay", "20 dollars"],
            vec![
                join(&["we pay 20 dollars"]),
                fix("pay 20", "pay"),
                fix("pay", "pay 20"),
            ],
            &[],
            &[1, 2],
        ),
        (
            ["we pay", "20 dollars"],
            vec![
                join(&["we pay 20 dollars"]),
                fix("pay 20", "pay"),
                fix("pay", "pay 20"),
                fix("20", "12"),
            ],
            &[1, 2],
            &[1, 2],
        ),
        (
            ["we pay", "20"],
            vec![
                join(&["we pay 20"]),
                fix("pay 20", "pay"),
                fix("we", "they"),
                fix("pay", "pay 20"),
                fix("20", "12"),
            ],
            &[1, 2],
            &[1, 2],
        ),
        (
            ["we pay", "20 dollars now"],
            vec![
                join(&["we pay 20 dollars", "now"]),
                fix("pay 20", "pay"),
                join(&["we pay", "dollars now"]),
                fix("pay", "pay 20"),
                fix("20", "12"),
            ],
            &[1, 2],
            &[1, 2],
        ),
        // So does a removed part of a word.
        (
            ["we need twenty-", "five seats"],
            vec![
                join(&["we need twenty-five seats"]),
                fix("twenty-five", "twenty"),
                fix("twenty", "twenty-five"),
            ],
            &[],
            &[1],
        ),
        (
            ["we need twenty-", "five seats"],
            vec![
                join(&["we need twenty-five seats"]),
                fix("twenty-five", "twenty"),
                fix("twenty", "twenty-five"),
                fix("twenty-five", "twenty-six"),
            ],
            &[1, 2],
            &[1, 2],
        ),
        (
            ["we use GPT-", "4"],
            vec![
                join(&["we use GPT-4"]),
                fix("GPT-4", "GPT"),
                fix("GPT", "GPT-4"),
                fix("GPT-4", "GPT-5"),
            ],
            &[1, 2],
            &[1, 2],
        ),
        // The text is back, but with the added word instead of the original.
        (
            ["it is", "can we"],
            vec![
                fix("is", "is can"),
                join(&["it is", "can can we"]),
                json!({"op":"correct","turn_id":2,"heard":"can can","likely":"can","reason":"Audio","confidence":0.99}),
            ],
            &[2],
            &[2],
        ),
        // Two words become one and come back.
        (
            ["we pay", "20 dollars"],
            vec![
                join(&["we pay 20 dollars"]),
                fix("pay 20", "salary"),
                fix("salary", "pay 20"),
            ],
            &[],
            &[1, 2],
        ),
        (
            ["we pay", "20 dollars"],
            vec![
                join(&["we pay 20 dollars"]),
                fix("pay 20", "salary"),
                fix("salary", "pay 20"),
                fix("20", "12"),
            ],
            &[1, 2],
            &[1, 2],
        ),
        // Without a removed or added word, only the corrected one counts.
        (
            ["we pay", "20 dollars"],
            vec![
                join(&["we pay 20 dollars"]),
                fix("pay 20", "owe 12"),
                fix("owe 12", "pay 20"),
                fix("20", "15"),
            ],
            &[2],
            &[2],
        ),
    ];
    for (before, ops, in_flight, shown) in cases {
        let mut live = aligned(&before);
        live.engine.separate_editor = true;
        let read = live.rows.iter().map(|r| (r.turn_id, 0)).collect();
        let case = format!("{before:?} {}", json!(ops));
        let mut last = 0;
        for op in ops {
            last = live.edits.len();
            let rev = live.rev("transcript_rev");
            let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
            assert_eq!(statuses(&reply), ["ok"], "{case} {reply}");
        }
        let found = live.edits.outdated(&read, &live.rows);
        assert_eq!(found.into_iter().collect::<Vec<_>>(), in_flight, "{case}");
        let found = live.edits.corrected(last, &read);
        assert_eq!(found.into_iter().collect::<Vec<_>>(), shown, "{case}");
    }
}

#[test]
fn moving_a_boundary_back_and_forth_does_not_add_up() {
    let rows = |a: &str, b: &str| vec![(1, a.to_owned()), (2, b.to_owned())];
    let (x, y) = (
        rows("we will", "ship Friday"),
        rows("we will ship", "Friday"),
    );
    let mut edits = Edits::default();
    for _ in 0..200 {
        edits.extend(vec![Edit::moved(x.clone(), &y), Edit::moved(y.clone(), &x)]);
    }
    edits.extend(vec![Edit::moved(x, &y)]);
    let from = edits.len();
    let quote = "we will ship";
    // Each letter of the new word stands for all three, across the boundary.
    edits.extend(
        Edit::corrected(1, quote.into(), "delivery", quote, true)
            .into_iter()
            .collect(),
    );
    edits.extend(
        Edit::corrected(1, "delivery".into(), "sale", "delivery", true)
            .into_iter()
            .collect(),
    );
    let found = edits.corrected(from + 1, &[(1, 0), (2, 0)].into());
    assert_eq!(found.into_iter().collect::<Vec<_>>(), [1, 2]);
}

#[test]
fn delta_resegment_moves_sentence_punctuation_to_the_real_boundary() {
    for (before, after) in [
        (
            [
                "While the service sector has gained more than one million, Germany, the industrial heart of Europe, is following the same path as all the world's wealthiest.",
                "Countries deindustrialization. I mean, even China is deindustrializing.",
            ],
            [
                "While the service sector has gained more than one million.",
                "Germany, the industrial heart of Europe, is following the same path as all the world's wealthiest countries. Deindustrialization. I mean, even China is deindustrializing.",
            ],
        ),
        (["我们去。超市", "买米"], ["我们去超市。", "买米"]),
        (["我们去。超市买", "米"], ["我们", "去超市。买米"]),
        (["我用Rust。写代码", "吧"], ["我用Rust写代码。", "吧"]),
        (["Use .NET", "now"], ["Use", ".NET now."]),
        (["Open .env.", "Then stop"], ["Open", ".env then. Stop"]),
        (
            ["visit 例子.com. It", "works"],
            ["visit", "例子.com it. Works"],
        ),
    ] {
        let mut live = aligned(&before);
        let rev = live.rev("transcript_rev");
        let op = boundary(&[1, 2], &after);
        let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
        assert_eq!(statuses(&reply), ["ok"], "{before:?} -> {after:?}: {reply}");
        assert_eq!([live.rows[0].visible(), live.rows[1].visible()], after);
    }
    // Punctuation inside a word or number is wording. So is a swapped word.
    for (before, after) in [
        ("see example.com now", "see example com now"),
        ("see example.com now", "see examplecom now"),
        ("costs 1.5 now", "costs 1. 5 now"),
        ("in 20. The", "in 20 the"),
        ("now here", "here now"),
        ("gained one, million", "gained onemillion"),
        ("Use .NET", "Use NET"),
        ("Open .env", "Open env"),
        (".NET works", "NET works"),
        ("visit 例子.com", "visit 例子com"),
        ("visit example.ไทย", "visit exampleไทย"),
        ("visit 例子.中国", "visit 例子中国"),
        ("visit 例子:com", "visit 例子com"),
    ] {
        let mut live = aligned(&[before, "end"]);
        let rev = live.rev("transcript_rev");
        let op = boundary(&[1, 2], &[&format!("{after} end")]);
        let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
        assert_eq!(
            reply["results"][0]["code"], "wording_changed",
            "{before} -> {after}: {reply}"
        );
    }
}

#[test]
fn delta_resegment_keeps_a_leading_dot_at_a_cut() {
    for (before, after) in [
        (["Use", ".NET"], ["Use NET", ""]),
        (["Use", ".NET"], ["Use.NET", ""]),
        (["Use .NET", "now"], ["Use", "NET now"]),
        (["example.com", "now"], ["example", ".com now"]),
        (["visit 例子.com", "now"], ["visit 例子.", "com now"]),
    ] {
        let mut live = aligned(&before);
        let rev = live.rev("transcript_rev");
        let op = boundary(&[1, 2], &after);
        let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
        assert_eq!(
            reply["results"][0]["code"], "wording_changed",
            "{before:?} -> {after:?}: {reply}"
        );
    }
}

#[test]
fn delta_mixed_turns_keep_their_named_speaker() {
    // Both rows change from Ada to Ben, with and without settling on one voice.
    for mixed in [true, false] {
        let mut live = aligned(&["We leave", "on Fryday"]);
        live.rows[0].mixed_voices = true;
        live.rows[1].mixed_voices = true;
        let rev = live.rev("transcript_rev");
        live.transcript = live.transcript.replace("Ada", "Ben");
        for row in &mut live.rows {
            row.mixed_voices = mixed;
        }
        let rows = live.rows.clone();
        let fix = json!({"op":"correct","turn_id":2,"heard":"Fryday","likely":"Friday",
            "reason":"Spelling","confidence":0.99});
        let join = boundary(&[1, 2], &["We leave on Fryday"]);
        let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[fix, join]}));
        assert_eq!(statuses(&reply), ["stale", "stale"], "{mixed}: {reply}");
        assert_eq!(live.rows, rows);
    }
}

#[test]
fn delta_correct_and_resegment_share_one_call() {
    for (before, heard, likely, after) in [
        (
            [
                "That is the question. We'll see in.",
                "inflation, which will start to rise.",
            ],
            "We'll see in.",
            "We'll see",
            [
                "That is the question.",
                "We'll see inflation, which will start to rise.",
            ],
        ),
        (
            ["We'll see in.", "inflation, which will start to rise."],
            "We'll see in.",
            "We'll see",
            ["", "We'll see inflation, which will start to rise."],
        ),
        (
            ["Will we see prices like those in 20?", "2022 again?"],
            "in 20?",
            "in",
            ["Will we see prices like those in 2022 again?", ""],
        ),
    ] {
        // The speakers can also settle while the agent prepares this call.
        for settles in [false, true] {
            let mut live = aligned(&before);
            let named = live.transcript.clone();
            if settles {
                live.transcript = named.replace("Ada", "Rozmówcy");
            }
            let rev = live.rev("transcript_rev");
            live.transcript = named;
            let fix = json!({"op":"correct","turn_id":1,"heard":heard,"likely":likely,
                "reason":"Repeated at the split","confidence":0.99});
            let reply = live.call(
                spec::TRANSCRIPT,
                json!({"base_rev":rev,"ops":[fix, boundary(&[1, 2], &after)]}),
            );
            assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
            assert_eq!([live.rows[0].visible(), live.rows[1].visible()], after);
            assert_eq!(live.rows[0].raw_text, before[0]);
            assert_eq!(live.rows[0].correction.as_ref().unwrap().source, "memory");
        }
    }
}

#[test]
fn delta_resegment_survives_a_first_speaker_label() {
    let start = |labels: [&str; 2]| {
        let mut live = aligned(&["We leave", "on Friday"]);
        live.transcript = format!(
            "[00:00] {} · We leave\n[00:01] {} · on Friday",
            labels[0], labels[1]
        );
        live
    };
    let label = |live: &mut Live, names: [&str; 2]| {
        live.transcript = start(names).transcript;
    };
    let join = |live: &mut Live, rev: u64| {
        let op = boundary(&[1, 2], &["We leave on Friday"]);
        live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}))
    };
    let voice = "Speaker 1 (?)";
    for before in [["Rozmówcy"; 2], ["Others"; 2], [voice, "Rozmówcy"]] {
        let mut live = start(before);
        let rev = live.rev("transcript_rev");
        label(&mut live, [voice; 2]);
        // The agent can still see that something moved.
        assert_eq!(live.rev("transcript_rev"), rev + 1);
        let reply = join(&mut live, rev);
        assert_eq!(statuses(&reply), ["ok"], "{before:?}: {reply}");
        assert_eq!(live.rows[0].visible(), "We leave on Friday");
    }
    // Mixed speech that settles on one voice behaves the same.
    let mut live = start(["Rozmówcy"; 2]);
    live.rows[0].mixed_voices = true;
    let rev = live.rev("transcript_rev");
    live.rows[0].mixed_voices = false;
    label(&mut live, [voice; 2]);
    assert_eq!(statuses(&join(&mut live, rev)), ["ok"]);

    let other = "Speaker 2 (?)";
    for (case, before, after, code) in [
        (
            "diverged",
            ["Rozmówcy"; 2],
            [voice, other],
            "different_source",
        ),
        (
            "partial",
            ["Rozmówcy"; 2],
            [voice, "Rozmówcy"],
            "unattributed",
        ),
        ("renamed", [voice; 2], [other; 2], "target_changed"),
        ("text", ["Rozmówcy"; 2], [voice; 2], "target_changed"),
        ("edit", ["Rozmówcy"; 2], [voice; 2], "target_changed"),
        ("dialogue", ["Rozmówcy"; 2], [voice; 2], "target_changed"),
    ] {
        let mut live = start(before);
        let rev = live.rev("transcript_rev");
        label(&mut live, after);
        match case {
            "text" => {
                live.rows[1] = TranscriptTurn {
                    raw_text: "on Monday".into(),
                    display_text: "on Monday".into(),
                    ..live.rows[1].clone()
                }
            }
            "edit" => live.rows[1].manual_edit = Some("on Friday".into()),
            "dialogue" => live.rows[1].dialogue.push(crate::store::SpeakerPart {
                start: 0,
                speaker: voice.into(),
                text: "on Friday".into(),
            }),
            _ => {}
        }
        let rows = live.rows.clone();
        let reply = join(&mut live, rev);
        assert_eq!(reply["results"][0]["code"], code, "{case}: {reply}");
        assert_eq!(live.rows, rows, "{case}");
        // Astra Agent has no get_state tool.
        assert!(!reply.to_string().contains("get_state"), "{reply}");
    }
    // A name that changed twice is no longer a first attribution.
    let mut live = start(["Rozmówcy"; 2]);
    let rev = live.rev("transcript_rev");
    for name in [voice, other] {
        label(&mut live, [name; 2]);
        live.header();
    }
    assert_eq!(statuses(&join(&mut live, rev)), ["stale"]);
}

#[test]
fn delta_first_join_keeps_citations_of_reviewed_audio() {
    for source in ["repair", "reinterpret", "proofread"] {
        let mut live = aligned(&["Three volts", "was measured"]);
        let row = &mut live.rows[0];
        row.raw_text = "Free bolts".into();
        row.correction = Some(Correction {
            heard: row.raw_text.clone(),
            likely: row.display_text.clone(),
            source: source.into(),
            reason: "Audio review".into(),
            confidence: 1.,
            vocabulary: false,
        });
        let topic = live.board(json!([{"op":"create_topic","title":"Measurements"}]))["results"][0]
            ["topic_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let fact = live.fact(&topic, 1, "Three volts", "Voltage measured");
        let rev = live.rev("transcript_rev");
        let join = boundary(&[1, 2], &["", "Three volts was measured"]);
        let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[join]}));
        assert_eq!(statuses(&reply), ["ok"], "{source}: {reply}");
        assert!(live.rows[0].hidden());
        assert_eq!(live.rows[0].prior_evidence, ["Three volts"]);
        let temp = tempfile::tempdir().unwrap();
        crate::store::save_turns(temp.path(), &live.rows).unwrap();
        let rows = crate::store::load_turns(temp.path(), &live.transcript).unwrap();
        conversation::reconcile_turns(&mut live.topics, &live.transcript, &rows);
        assert!(
            live.topic(&topic)
                .related
                .iter()
                .any(|r| r.entry_id == fact),
            "{source}"
        );
    }
}

#[test]
fn delta_resegment_respects_word_and_number_boundaries_at_cuts() {
    for (before, after) in [
        (["1", "5"], ["15", ""]),
        (["Version 1.", "5"], ["Version 1.5", ""]),
        (["Version 1", ".5"], ["Version 1.5", ""]),
        (["Ada brings", "rice"], ["Ada bringsrice", ""]),
        (["go", "nowhere"], ["go now", "here"]),
        (["café", "bar"], ["cafébar", ""]),
        (["๑", "๕"], ["๑๕", ""]),
    ] {
        for (input, output) in [(before, after), (after, before)] {
            if input.contains(&"") {
                continue;
            }
            let mut live = aligned(&input);
            let rev = live.rev("transcript_rev");
            let op = boundary(&[1, 2], &output);
            let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
            assert_eq!(
                reply["results"][0]["code"], "wording_changed",
                "{input:?} -> {output:?}: {reply}"
            );
        }
    }
    for (before, after) in [
        (["Ada brings", "rice"], ["Ada", "brings rice"]),
        (["Version 1.", "5"], ["Version", "1. 5"]),
        (["寿司", "三つ"], ["寿司三つ", ""]),
        (["カタ", "カナ"], ["カタカナ", ""]),
        (["สวัสดี", "ครับ"], ["สวัสดีครับ", ""]),
    ] {
        let mut live = aligned(&before);
        let rev = live.rev("transcript_rev");
        let op = boundary(&[1, 2], &after);
        let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
        assert_eq!(statuses(&reply), ["ok"], "{before:?} -> {after:?}: {reply}");
    }
}

#[test]
fn details_recording_ranges_preserve_redaction() {
    let text = "[00:00] Ada · Public\n[00:02] Ja (muted) · Hidden\n[00:04] Ja → Minuta · Command\n[00:06] Ja · I will send it.";
    let mut rows = TranscriptTurn::legacy(text);
    for (i, row) in rows.iter_mut().enumerate() {
        let start = i as u64 * 2_000;
        row.span = Some(crate::store::TurnSpan {
            start,
            end: start + 1_500,
            source: 0,
        });
    }
    rows[3].private_audio = true;
    let live = turns(text, &rows, 0);
    assert_eq!(live[3]["text"], "I will send it.");
    assert_eq!(live[3]["range"], "00:06–00:08");
    assert!(
        live[1..3]
            .iter()
            .all(|t| t["muted"] == true && t["text"] == "")
    );
    let batch = crate::desktop::assistant::agent_turns(text, &rows);
    assert_eq!(batch[0]["range"], "00:00–00:02");
    assert!(
        batch[1..]
            .iter()
            .all(|t| t["range"].is_null() && t["text"].as_str().unwrap_or_default().is_empty())
    );
    assert_eq!(
        crate::notes::timed_speech(text, &rows, 0),
        "[00:00–00:02] Ada · Public\n[00:06–00:08] Ja · I will send it."
    );
    assert_eq!(
        crate::notes::timed_speech(text, &rows, 1),
        "[00:06–00:08] Ja · I will send it."
    );
}

#[test]
fn details_recording_ranges_time_each_speaker_and_the_draft_tail() {
    use crate::store::{SpeakerPart, TurnSpan};
    let line = "[00:48] Rozmówcy · Plan. Grobowiec.";
    let mut rows = TranscriptTurn::legacy(line);
    rows[0].span = Some(TurnSpan {
        start: 48_000,
        end: 63_200,
        source: 1,
    });
    rows[0].dialogue = vec![
        SpeakerPart {
            start: 48_000,
            speaker: "Ada".into(),
            text: "Plan. ".into(),
        },
        SpeakerPart {
            start: 58_000,
            speaker: "Ben".into(),
            text: "Grobowiec.".into(),
        },
    ];
    let tail = "[00:58–01:04] Ben · Grobowiec.";
    assert_eq!(
        crate::notes::timed_speech(line, &rows, 0),
        format!("[00:48–00:58] Ada · Plan.\n{tail}")
    );
    assert_eq!(crate::notes::timed_speech(line, &rows, 1), tail);
    assert_eq!(
        crate::notes::speech(line, &rows),
        "[00:48] Ada · Plan.\n[00:58] Ben · Grobowiec."
    );
}

#[test]
fn details_recording_ranges_keep_unchanged_words_after_a_join_edit() {
    use crate::desktop::citations::Citations;
    let mut live = aligned(&["Plan.", "Pomiar.", "20 m²."]);
    let rev = live.rev("transcript_rev");
    let op = boundary(&[1, 2, 3], &["Plan. Pomiar. 20 m²."]);
    let result = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
    assert_eq!(statuses(&result), ["ok"], "{result}");
    live.rows[0].edit_wording("Plany. Pomiar. 20 m².".into());
    let sources = Citations::new(&live.rows);
    for id in [3, 1] {
        let i = sources.resolve(id, "20 m²").unwrap();
        assert_eq!(sources.span(i, id, "20 m²"), live.rows[2].span);
    }
}

#[test]
fn details_recording_ranges_keep_corrected_tokens_whole() {
    let both = "00:00–00:02";
    let second = "00:01–00:02";
    for (before, edited, token, range) in [
        (
            ["Kowalksi", "Cena 120 euro"],
            "Kowalski Cena 150 euro",
            "150",
            both,
        ),
        (["grobo", "wiec"], "grobowiec", "grobowiec", both),
        (["1.", "5"], "1.5", "1.5", both),
        // The inserted word overlaps both possible alignments at the cut.
        (["Plan.", "Pomiar."], "Plan. Pan Pomiar.", "Pan", both),
        (["Żółć", "120 zł"], "Żółw 150 zł", "Żółw", both),
        (
            ["Plan.", "Pomiar."],
            "Plan. \u{2003}…Pomiar.",
            "…Pomiar.",
            second,
        ),
        (["東京", "駅"], "東京駅", "東京駅", both),
    ] {
        let mut live = aligned(&before);
        let rev = live.rev("transcript_rev");
        let join = boundary(&[1, 2], &[&before.join(" ")]);
        let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[join]}));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        live.rows[0].edit_wording(edited.into());
        let row = &live.rows[0];
        let parts = row.timed_parts(&live.rows);
        assert_eq!(
            parts.iter().map(|(s, _)| *s).collect::<String>(),
            row.visible()
        );
        for pair in parts.windows(2) {
            assert!(
                pair[0].0.ends_with(char::is_whitespace)
                    || pair[1].0.starts_with(char::is_whitespace),
                "{parts:?}"
            );
            assert_ne!(pair[0].1, pair[1].1);
        }
        let line = format!("[00:00] Ada · {edited}");
        let timed = crate::notes::timed_speech(&line, &live.rows, 0);
        assert!(
            timed
                .lines()
                .any(|line| line.starts_with(&format!("[{range}]")) && line.contains(token)),
            "{timed}"
        );
        let batch = turns(&line, &live.rows, 0);
        if parts.len() == 1 {
            assert_eq!(batch[0]["range"], range);
        } else {
            assert!(
                batch[0]["recording_parts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p[0] == range && p[1].as_str().unwrap().contains(token))
            );
        }
    }
}

#[test]
fn details_recording_ranges_cover_repeated_words_in_a_join() {
    let mut live = aligned(&["Yes.", "No.", "Yes.", "Next."]);
    let rev = live.rev("transcript_rev");
    let op = boundary(&[1, 2, 3, 4], &["Yes. No. Yes. Next."]);
    let result = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
    assert_eq!(statuses(&result), ["ok"], "{result}");
    let sources = crate::desktop::citations::Citations::new(&live.rows);
    assert_eq!(sources.span(0, 1, "Yes.").unwrap().range(), "00:00–00:03");
}

fn citation(live: &Live, id: u64, quote: &str) -> (usize, Option<String>) {
    let sources = crate::desktop::citations::Citations::new(&live.rows);
    let at = sources.resolve(id, quote).unwrap();
    (at, sources.span(at, id, quote).map(|s| s.range()))
}

#[test]
fn joined_quote_keeps_its_recording_range_across_a_later_cut() {
    let mut live = aligned(&["Plan is", "ready on Friday", "at noon", "Thanks"]);
    let quote = "Friday at noon";
    resegment(&mut live, &[2, 3], &["ready on Friday at noon", ""]);
    assert_eq!(citation(&live, 2, quote), (1, Some("00:01–00:03".into())));
    resegment(&mut live, &[1, 2], &["Plan is ready on Friday", "at noon"]);
    assert_eq!(citation(&live, 2, quote), (0, Some("00:01–00:03".into())));
}

#[test]
fn joined_quote_excludes_an_earlier_caption_repeating_one_word() {
    let mut live = aligned(&["Friday works", "We meet on", "Friday at noon", "Thanks"]);
    let ids = &[1, 2, 3];
    resegment(
        &mut live,
        ids,
        &["Friday works", "We", "meet on Friday at noon"],
    );
    resegment(
        &mut live,
        ids,
        &["Friday works We meet", "on Friday", "at noon"],
    );
    assert_eq!(
        citation(&live, 3, "meet on Friday at"),
        (0, Some("00:01–00:03".into()))
    );
}

#[test]
fn joined_quote_ignores_a_repeated_first_word_in_another_caption() {
    let mut live = aligned(&["Friday works", "for Friday", "at noon", "Thanks"]);
    let ids = &[1, 2, 3];
    resegment(&mut live, ids, &["Friday works", "for", "Friday at noon"]);
    resegment(&mut live, ids, &["Friday works", "for Friday", "at noon"]);
    let expected = (1, Some("00:01–00:03".into()));
    assert_eq!(citation(&live, 3, "Friday at noon"), expected);
    live.rows.iter_mut().for_each(TranscriptTurn::unjoin);
    assert_eq!(citation(&live, 3, "Friday at noon"), expected);
}

#[test]
fn joined_quote_ignores_a_repeated_last_word_in_another_caption() {
    let mut live = aligned(&["We meet", "for Friday", "at noon", "before noon"]);
    let ids = &[2, 3, 4];
    resegment(&mut live, ids, &["for", "Friday at noon", "before noon"]);
    resegment(&mut live, ids, &["for Friday", "at noon", "before noon"]);
    let expected = (1, Some("00:01–00:03".into()));
    assert_eq!(citation(&live, 3, "Friday at noon"), expected);
    live.rows.iter_mut().for_each(TranscriptTurn::unjoin);
    assert_eq!(citation(&live, 3, "Friday at noon"), expected);
}

#[test]
fn archived_quote_uses_the_whole_reading_to_locate_an_excerpt() {
    let from = super::transcript::quoted_from;
    let rows = ["Friday works", "Friday at noon", "Friday at", "noon"];
    // Both complete readings can account for the excerpt.
    assert_eq!(from(&rows, &["Friday at noon"], 0, "Friday"), (1, 2));
    // An edited reading still uses the words around the correction.
    assert_eq!(
        from(&["on", "Friday", "at noon"], &["on Monday at"], 0, "Monday"),
        (1, 1)
    );
    // A full join can lose words to edits, so its original ambiguity remains.
    assert_eq!(
        from(&rows, &["Friday at noon", "", "", ""], 0, "Friday"),
        (0, 2)
    );
}

#[test]
fn joined_quote_requires_timing_for_every_contributor_after_unjoin() {
    let mut live = aligned(&["We meet", "for Friday", "at noon", "Thanks"]);
    for cut in [
        ["for Friday at", "noon"],
        ["for", "Friday at noon"],
        ["for Friday", "at noon"],
    ] {
        resegment(&mut live, &[2, 3], &cut);
    }
    live.rows.iter_mut().for_each(TranscriptTurn::unjoin);
    let quote = "Friday at noon";
    assert_eq!(citation(&live, 3, quote), (1, Some("00:01–00:03".into())));
    live.rows[2].span = None;
    live.rows = serde_json::from_value(json!(live.rows)).unwrap();
    assert_eq!(citation(&live, 3, quote), (1, None));
}

#[test]
fn details_recording_ranges_preserve_joined_evidence() {
    use crate::{desktop::citations::Citations, store};
    let mut live = aligned(&["Plan.", "Pomiar.", "Powierzchnia 20 m²."]);
    for (row, (start, end)) in
        live.rows
            .iter_mut()
            .zip([(111_200, 125_000), (125_000, 130_000), (130_100, 136_900)])
    {
        row.span = Some(crate::store::TurnSpan {
            start,
            end,
            source: 1,
        });
    }
    let rev = live.rev("transcript_rev");
    let op = boundary(&[1, 2, 3], &["Plan. Pomiar. Powierzchnia 20 m²."]);
    let result = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
    assert_eq!(statuses(&result), ["ok"], "{result}");
    let batch = turns(&live.transcript, &live.rows, 0);
    assert_eq!(batch[0]["range"], "01:51–02:17");
    // Both the draft and the editor can stop after the visible row, before
    // the hidden contributors. The cutoff controls output, not provenance.
    let prefix = live.transcript.lines().next().unwrap();
    let window = crate::desktop::assistant::turns_in(&live.transcript, &live.rows, 0..1);
    assert_eq!(window, batch[..1]);
    assert_eq!(
        crate::notes::timed_speech(prefix, &live.rows, 0),
        "[01:51–02:05] Ada · Plan.\n[02:05–02:10] Ada · Pomiar.\n[02:10–02:17] Ada · Powierzchnia 20 m²."
    );
    assert_eq!(
        batch[0]["recording_parts"][2],
        json!(["02:10–02:17", "Powierzchnia 20 m²."])
    );
    let interval = batch[0]["recording_parts"][2][0].as_str().unwrap();
    let reply = note(
        &mut live,
        0,
        json!([
            {"op":"set_tldr","markdown":"Pomiar zakończony."},
            section("plan", "Zbadano teren."),
            {"op":"upsert_section","layer":"details","section_id":"pomiar","heading":"Pomiar",
             "markdown":format!("{interval} · Ada · 20 m²")}
        ]),
    );
    assert_eq!(reply["status"], "ok", "{reply}");
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    store::save(
        dir,
        &store::Meeting {
            id: "20250102030405006".into(),
            ..Default::default()
        },
    )
    .unwrap();
    store::save_turns(dir, &live.rows).unwrap();
    std::fs::write(dir.join("transcript.txt"), &live.transcript).unwrap();
    std::fs::write(dir.join("summary.md"), live.engine.note.summary()).unwrap();
    let doc = store::export(dir).unwrap();
    let (overview, details) = store::note_parts(&doc.summary);
    assert_eq!(
        store::note_layers(overview),
        (
            "## TL;DR\n\nPomiar zakończony.",
            "### plan\n\nZbadano teren."
        )
    );
    assert_eq!(details, "### Pomiar\n\n02:10–02:17 · Ada · 20 m²");
    assert!(
        std::fs::read_to_string(dir.join("Minuta.md"))
            .unwrap()
            .contains(details)
    );
    assert!(
        store::final_material(dir, &doc, &[])
            .unwrap()
            .contains("[02:10–02:17] Ada · Powierzchnia 20 m².")
    );
    let sources = Citations::new(&doc.turns);
    for (quote, expected) in [
        ("20 m²", "02:10–02:17"),
        ("Pomiar. Powierzchnia", "02:05–02:17"),
    ] {
        let i = sources.resolve(1, quote).unwrap();
        assert_eq!(i, 0);
        assert_eq!(sources.span(i, 1, quote).unwrap().range(), expected);
    }
    // A replacement may no longer align. Only the public edit goes back to Astra.
    live.rows[0].edit_wording("Plan. Pomiar.".into());
    let edited = live.transcript.replace(" Powierzchnia 20 m².", "");
    let batch = turns(&edited, &live.rows, 0);
    assert_eq!(batch[0]["range"], "01:51–02:10");
    assert!(!json!(batch).to_string().contains("20 m²"));
    assert_eq!(
        crate::notes::timed_speech(&edited, &live.rows, 0),
        "[01:51–02:05] Ada · Plan.\n[02:05–02:10] Ada · Pomiar."
    );
}

#[test]
fn timeline_citations_follow_cuts_while_analysis_is_in_flight_and_after_undo() {
    use crate::{
        desktop::citations::Citations,
        quality::{Action, Archive},
        store,
    };
    let mut live = aligned(&["Review", "Friday. Ship", "on Monday", "on Monday"]);
    let before = live.rows.clone();
    let delayed = json!({"turn_id":2,"index":1,"time":"00:01","speaker":"Ada","quote":"Friday."});
    let rev = live.rev("transcript_rev");
    let op = boundary(&[1, 2, 3], &["Review friday.", "Ship on Monday"]);
    let result = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
    assert_eq!(statuses(&result), ["ok"], "{result}");
    let joined = json!({"turn_id":2,"index":1,"time":"00:01","speaker":"Ada","quote":"on Monday"});
    let timeline = json!([delayed, joined]);
    live.topics = serde_json::from_value(json!({"topics":[{
        "title":"Release","status":"open","timeline":timeline
    }]}))
    .unwrap();
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
    assert_eq!(live.topics.topics[0].fields["timeline"], timeline);
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    store::save_topics(dir, &live.topics).unwrap();
    std::fs::write(dir.join("transcript.txt"), &live.transcript).unwrap();
    store::save_turns(dir, &live.rows).unwrap();
    let rows = store::document(dir).unwrap().turns;
    let targets = Citations::new(&rows);
    assert_eq!(targets.proof(&delayed), Some(0));
    assert_eq!(targets.proof(&joined), Some(1));
    assert_eq!(targets.proof_span(1, &joined), rows[2].span);
    assert_eq!(targets.resolve(3, "Monday"), Some(1));
    assert_eq!(targets.resolve(2, "Friday. Ship"), Some(0));
    assert_eq!(targets.resolve(2, "Review"), None);
    let mut archive = Archive::load(dir, &live.transcript, 4000, "en").unwrap();
    let saved = archive.clone();
    archive.edit(Action::Undo).unwrap();
    archive.commit(dir, &saved, &live.transcript).unwrap();
    let doc = store::document(dir).unwrap();
    let mut topics = store::topics(dir).unwrap();
    conversation::reconcile_turns(&mut topics, &doc.transcript, &doc.turns);
    assert_eq!(topics.topics[0].fields["timeline"], timeline);
    let targets = Citations::new(&doc.turns);
    assert_eq!(targets.proof(&delayed), Some(1));
    assert_eq!(targets.proof(&joined), Some(2));
    assert_eq!(targets.proof_span(2, &joined), doc.turns[2].span);
    assert_eq!(
        targets.span(1, 2, "Ship on Monday").unwrap().range(),
        "00:01–00:03"
    );
    assert_eq!(targets.resolve(2, "Ship on Monday"), Some(1));
    assert_eq!(targets.resolve(1, "friday."), Some(1));
    for (row, old) in doc.turns.iter().zip(&before) {
        assert_eq!(
            (row.turn_id, row.span, row.visible()),
            (old.turn_id, old.span, old.visible())
        );
    }
}

#[test]
fn timeline_citations_keep_corrected_quotes_on_the_only_visible_caption() {
    use crate::desktop::citations::Citations;
    for correct_first in [true, false] {
        let mut live = aligned(&["Ship Fridy", "after lunch"]);
        let rev = live.rev("transcript_rev");
        let ops = if correct_first {
            json!([
                {"op":"correct","turn_id":1,"heard":"Fridy","likely":"Friday",
                    "reason":"Spelling","confidence":0.99},
                boundary(&[1, 2], &["Ship Friday after lunch"])
            ])
        } else {
            json!([boundary(&[1, 2], &["Ship Fridy after lunch"])])
        };
        let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":ops}));
        assert_eq!(reply["status"], "ok", "{reply}");
        if !correct_first {
            live.rows[0].edit_wording("Ship Friday after lunch".into());
        }
        assert!(live.rows[1].hidden());
        assert_eq!(live.rows[0].visible(), "Ship Friday after lunch");
        let targets = Citations::new(&live.rows);
        assert_eq!(targets.resolve(1, "Ship Fridy"), Some(0), "{correct_first}");
        assert_eq!(targets.resolve(1, "unrelated"), None);
        if !correct_first {
            assert_eq!(targets.resolve(1, "Ship Fridy after lunch"), Some(0));
        }
    }
}

fn corrected_cut(first: &str, last: &str, corrected: &str) -> Live {
    let mut live = aligned(&[first, "Review by", last]);
    let rev = live.rev("transcript_rev");
    let fix = json!({"op":"correct","turn_id":3,"heard":"Fridy","likely":"Friday",
        "reason":"Spelling","confidence":0.99});
    let cut = boundary(
        &[1, 2, 3],
        &[&format!("{first} Review"), &format!("by {corrected}")],
    );
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[fix, cut]}));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    assert!(live.rows[2].hidden());
    live
}

#[test]
fn timeline_citations_follow_physical_corrections_across_a_cut_and_undo() {
    use crate::desktop::citations::Citations;
    let mut live = corrected_cut("Plan.", "noon Fridy after lunch", "noon Friday after lunch");
    let proof = json!({"turn_id":3,"quote":"noon Fridy","index":2});
    let before = live.rows.clone();
    let targets = Citations::new(&live.rows);
    assert_eq!(targets.proof(&proof), Some(1));
    assert_eq!(targets.resolve(3, "Fridy after lunch"), Some(1));
    assert_eq!(targets.resolve(3, "noon Friday"), Some(1));
    assert_eq!(targets.resolve(3, "Fridy at noon"), None);
    assert_eq!(live.rows, before);
    for row in &mut live.rows {
        row.unjoin();
    }
    assert_eq!(Citations::new(&live.rows).proof(&proof), Some(2));
    assert_eq!(live.rows[2].visible(), "noon Friday after lunch");
    assert_eq!(live.rows[2].raw_text, "noon Fridy after lunch");
}

#[test]
fn timeline_citations_reject_conflicting_or_unverified_corrections() {
    use crate::desktop::citations::Citations;
    for first in ["Fridy", "Friday", "friday"] {
        let live = corrected_cut(first, "Fridy", "Friday");
        assert_eq!(Citations::new(&live.rows).resolve(3, "Fridy"), None);
    }
    let live = corrected_cut("Plan.", "Fridy Friday", "Friday Friday");
    assert_eq!(Citations::new(&live.rows).resolve(3, "Fridy"), None);
    let mut live = corrected_cut("Plan.", "Fridy", "Friday");
    assert_eq!(Citations::new(&live.rows).resolve(3, "Fridy"), Some(1));
    live.rows[1].edit_wording("by Monday".into());
    assert_eq!(Citations::new(&live.rows).resolve(3, "Fridy"), None);
    live.rows[1].manual_edit = None;
    live.rows[2].prior_evidence.push("Fridy Review".into());
    let k = live.rows[2].prior_evidence.len() - 1;
    live.rows[2].prior_groups.insert(k, vec![1, 2, 3]);
    assert_eq!(Citations::new(&live.rows).resolve(3, "Fridy"), None);
}

#[test]
fn timeline_citations_require_the_recorded_edit_to_explain_the_physical_change() {
    use crate::desktop::citations::Citations;
    let mut live = corrected_cut("Plan.", "Fridy", "Friday");
    let original = live.rows[2].clone();
    live.rows[2].correction.as_mut().unwrap().likely = "Monday".into();
    assert_eq!(Citations::new(&live.rows).resolve(3, "Fridy"), None);
    live.rows[2] = original;
    // A previous manual reading isn't a reversible correction of raw_text.
    live.rows[2].prior_evidence.push("Thursday".into());
    assert_eq!(Citations::new(&live.rows).resolve(3, "Thursday"), None);
    assert_eq!(Citations::new(&live.rows).resolve(3, "Fridy"), Some(1));
}

fn repeated_agreement(first: &str) -> Live {
    let mut live = aligned(&[first, "Agreed. Ship", "it. Agreed."]);
    let rev = live.rev("transcript_rev");
    let op = boundary(
        &[1, 2, 3],
        &[&format!("{first} Agreed."), "Ship it. Agreed."],
    );
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    live
}

#[test]
fn timeline_citations_new_quote_after_a_join_can_repeat_on_another_caption() {
    let live = repeated_agreement("Yes.");
    let targets = crate::desktop::citations::Citations::new(&live.rows);
    // Turn 1 only gained these words in the join. Turn 2 held a different
    // occurrence before the join, so its citation is still ambiguous.
    assert_eq!(targets.resolve(2, "Agreed."), None);
    assert_eq!(targets.resolve(1, "Agreed."), Some(0));
}

#[test]
fn timeline_citations_new_quote_after_a_correction_can_repeat_on_another_caption() {
    let mut live = aligned(&["Ship Fridy.", "Budget review", "Friday."]);
    let rev = live.rev("transcript_rev");
    let join = boundary(&[1, 2, 3], &["Ship Fridy.", "Budget review Friday."]);
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[join]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    let rev = live.rev("transcript_rev");
    let fix = json!({"op":"correct","turn_id":1,"heard":"Fridy","likely":"Friday",
        "reason":"Spelling","confidence":0.99});
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[fix]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert_eq!(live.rows[0].visible(), "Ship Friday.");
    assert_eq!(live.rows[1].visible(), "Budget review Friday.");
    let targets = crate::desktop::citations::Citations::new(&live.rows);
    assert_eq!(targets.resolve(1, "Friday."), Some(0));
    assert_eq!(targets.resolve(2, "Friday."), Some(1));
}

#[test]
fn timeline_citations_leave_conflicting_occurrences_unlinked() {
    use crate::desktop::citations::Citations;
    let live = repeated_agreement("Yes.");
    let targets = Citations::new(&live.rows);
    assert_eq!(targets.resolve(2, "Agreed."), None);
    assert_eq!(targets.resolve(2, "Ship"), Some(1));
    assert_eq!(targets.resolve(3, "Agreed."), Some(1));
}

fn check_edited_agreement(rows: &[TranscriptTurn]) {
    let targets = crate::desktop::citations::Citations::new(rows);
    assert_eq!(targets.resolve(2, "Ship"), Some(1));
    assert_eq!(targets.resolve(3, "it"), Some(1));
    assert_eq!(targets.resolve(2, "Agreed."), None);
}

#[test]
fn timeline_citations_after_editing_another_caption() {
    let mut live = repeated_agreement("Yes.");
    live.rows[0].edit_wording("Yes, Bob. Agreed.".into());
    check_edited_agreement(&live.rows);
}

#[test]
fn timeline_citations_after_editing_the_cited_caption() {
    let mut live = repeated_agreement("Yes.");
    live.rows[1].edit_wording("Ship it now. Agreed.".into());
    check_edited_agreement(&live.rows);
}

#[test]
fn timeline_citations_after_astra_corrects_a_join() {
    let mut live = repeated_agreement("Yse.");
    let rev = live.rev("transcript_rev");
    let fix = json!({"op":"correct","turn_id":1,"heard":"Yse","likely":"Yes",
        "reason":"Spelling","confidence":0.99});
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[fix]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert_eq!(live.rows[0].visible(), "Yes. Agreed.");
    check_edited_agreement(&live.rows);
}

#[test]
fn timeline_citations_after_undo_of_a_repeated_quote() {
    let mut live = repeated_agreement("Yes.");
    for row in &mut live.rows {
        row.unjoin();
    }
    let targets = crate::desktop::citations::Citations::new(&live.rows);
    assert_eq!(targets.resolve(2, "Ship"), Some(1));
    assert_eq!(targets.resolve(2, "it."), Some(2));
    assert_eq!(targets.resolve(2, "Agreed."), None);
}

#[test]
fn timeline_citations_keep_unique_destinations_after_a_later_edit() {
    let mut live = aligned(&["Due", "Friday. Budget", "ten"]);
    let rev = live.rev("transcript_rev");
    let op = boundary(&[1, 2, 3], &["Due Friday.", "Budget ten"]);
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    live.rows[0].edit_wording("Due by Friday.".into());
    let targets = crate::desktop::citations::Citations::new(&live.rows);
    assert_eq!(targets.resolve(2, "Friday."), Some(0));
    assert_eq!(targets.resolve(2, "Budget"), Some(1));
    assert_eq!(targets.resolve(3, "ten"), Some(1));
}

#[test]
fn timeline_citations_disambiguate_by_position_or_stay_unlinked() {
    use crate::desktop::citations::Citations;
    let mut live = aligned(&["Wait", "go", "go again", "go"]);
    let rev = live.rev("transcript_rev");
    let op = boundary(&[1, 2, 3], &["Wait go", "", "go again"]);
    let result = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
    assert_eq!(statuses(&result), ["ok"], "{result}");
    let targets = Citations::new(&live.rows);
    assert_eq!(targets.resolve(2, "go"), Some(0));
    assert_eq!(targets.resolve(3, "go"), Some(2));
    assert_eq!(targets.resolve(7, "go"), None);
    live.rows[0].edit_wording("Please go".into());
    assert_eq!(Citations::new(&live.rows).resolve(2, "go"), None);
    live.rows[0].edit_wording("Please wait".into());
    assert_eq!(Citations::new(&live.rows).resolve(2, "go"), None);
    live.rows[2].edit_wording("again".into());
    assert_eq!(Citations::new(&live.rows).resolve(2, "go"), None);
}

#[test]
fn delta_resegment_preserves_facts_questions_and_answers_after_changes() {
    use crate::{
        quality::{Action, Archive},
        store,
    };
    for action in ["correct", "resegment", "undo"] {
        let mut live = aligned(&["Who brings", "rice? Ada", "brings rice"]);
        let original = live.transcript.clone();
        let join = boundary(&[1, 2, 3], &["Who brings rice?", "Ada brings rice"]);
        let rev = live.rev("transcript_rev");
        let result = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[join]}));
        assert_eq!(statuses(&result), ["ok"], "{result}");
        let topic =
            live.board(json!([{"op":"create_topic","title":"Order"}]))["results"][0]["topic_id"]
                .as_str()
                .unwrap()
                .to_owned();
        let fact = live.fact(&topic, 2, "Ada brings rice", "Rice delivery");
        let question = live.board(
            json!([{"op":"open_question","topic_id":topic,"text":"Who brings rice?",
            "intent":"delivery","turn_ids":[1]}]),
        );
        let id = &question["results"][0]["question_id"];
        let answer = live.board(
            json!([{"op":"update_question","question_id":id,"state":"answered",
            "answer":"Ada","answer_turn_id":2,"answer_quote":"Ada brings rice"}]),
        );
        assert_eq!(statuses(&answer), ["ok"], "{answer}");
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        store::save_topics(dir, &live.topics).unwrap();
        if action != "undo" {
            let ops = if action == "correct" {
                json!([{"op":"correct","turn_id":1,"heard":"rice","likely":"fish","reason":"Audio","confidence":0.99},
                    {"op":"correct","turn_id":2,"heard":"rice","likely":"fish","reason":"Audio","confidence":0.99}])
            } else {
                json!([boundary(&[1, 2], &["Who", "brings rice? Ada brings rice"])])
            };
            let rev = live.rev("transcript_rev");
            let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":ops}));
            assert_eq!(reply["status"], "ok", "{reply}");
        }
        std::fs::write(dir.join("transcript.txt"), &live.transcript).unwrap();
        store::save_turns(dir, &live.rows).unwrap();
        if action == "undo" {
            // Reopen an interrupted recording before capture made quality.json.
            let mut archive = Archive::load(dir, &live.transcript, 3000, "en").unwrap();
            let before = archive.clone();
            archive.edit(Action::Undo).unwrap();
            archive.commit(dir, &before, &live.transcript).unwrap();
            assert_eq!(
                std::fs::read(dir.join("transcript-original.txt")).unwrap(),
                original.as_bytes()
            );
            assert_eq!(store::document(dir).unwrap().transcript, original);
        }
        let doc = store::document(dir).unwrap();
        let mut topics = store::topics(dir).unwrap();
        conversation::reconcile_turns(&mut topics, &doc.transcript, &doc.turns);
        let item = &topics.topics[0];
        assert!(item.related.iter().any(|r| r.entry_id == fact), "{action}");
        assert_eq!(item.questions.len(), 1, "{action}");
        assert_eq!(
            item.questions[0].answer.as_ref().unwrap()["quote"],
            "Ada brings rice",
            "{action}"
        );
    }
}

#[test]
fn delta_resegment_protects_symbols_combining_marks_and_internal_boundaries() {
    for (before, after) in [
        ("1.5", "15"),
        ("-5", "5"),
        ("10%", "10"),
        ("C#", "C"),
        ("$3", "3"),
        ("now here", "nowhere"),
        ("nowhere", "now here"),
        ("ku\u{30a}n\u{30c}", "kun"),
        ("क्या", "कया"),
        ("1,500", "1500"),
        ("12:45", "1245"),
        ("a,b c", "ab c"),
    ] {
        let mut live = aligned(&[before, "end"]);
        let rev = live.rev("transcript_rev");
        let op = boundary(&[1, 2], &[&format!("{after} end")]);
        let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
        assert_eq!(
            reply["results"][0]["code"], "wording_changed",
            "{before} -> {after}: {reply}"
        );
    }
    let mut live = aligned(&["ku\u{30a}n\u{30c}", "běží"]);
    let rev = live.rev("transcript_rev");
    let op = boundary(&[1, 2], &["Kůň běží"]);
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
}

#[test]
fn delta_resegment_uses_visible_order_and_rejects_stray_fields() {
    let mut live = aligned(&["A B", "C"]);
    live.rows[0].turn_id = 7;
    let rev = live.rev("transcript_rev");
    let op = boundary(&[7, 2], &["A", "B C"]);
    let mut stray = op.clone();
    stray["bogus"] = json!(true);
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[stray,op]}));
    assert_eq!(statuses(&reply), ["invalid", "ok"], "{reply}");
    assert_eq!(live.rows[1].visible(), "B C");
    let mut observer = Engine::default();
    observer.deliver(&live.transcript, &live.rows);
    let op = boundary(&[7, 2], &["", "A B C"]);
    let rev = live.rev("transcript_rev");
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    let edits = observer.edited(&live.transcript, &live.rows);
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0]["turn_id"], 2);
    assert_eq!(TranscriptTurn::presentation_index(&live.rows, 7), Some(1));
}

#[test]
fn delta_resegment_requires_attribution() {
    for label in ["Rozmówcy", "Others", "Ada"] {
        let mut live = aligned(&["A", "B"]);
        live.transcript = live.transcript.replace("Ada", label);
        live.rows[0].mixed_voices = label == "Ada";
        let rev = live.rev("transcript_rev");
        let op = boundary(&[1, 2], &["A B"]);
        let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
        assert_eq!(
            reply["results"][0]["code"], "unattributed",
            "{label}: {reply}"
        );
    }
}

#[test]
fn delta_resegment_tracks_hidden_sources_across_later_joins() {
    let mut live = aligned(&["A", "B", "C", "D"]);
    for op in [
        boundary(&[1, 2], &["A B"]),
        boundary(&[1, 3, 4], &["A", "B C D"]),
    ] {
        let base = live.rev("transcript_rev");
        let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":[op]}));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
    }
    assert!(live.rows[1].hidden() && live.rows[3].hidden());
    for row in &live.rows {
        assert_eq!(row.resegment.as_ref().unwrap().group, [1, 2, 3, 4]);
    }
    let base = live.rev("transcript_rev");
    live.rows[1].private_audio = true;
    let op = boundary(&[1, 3], &["A B C D"]);
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":[op]}));
    assert_eq!(statuses(&reply), ["stale"]);
}

#[test]
fn agent_board_refs_survive_an_editor_patch_only_for_the_original_turn() {
    for (thread, turn) in [("thread", "next"), ("other", "turn")] {
        let mut live = Live::new(TALK);
        let board = live.board(json!([{"op":"create_topic","title":"Rice","ref":"new-1"}]));
        let mut call = ToolCall {
            thread_id: "editor".into(),
            turn_id: "audio".into(),
            call_id: "patch".into(),
            namespace: None,
            tool: spec::TRANSCRIPT.into(),
            arguments: json!({"base_rev":live.rev("transcript_rev"),"ops":[
                {"op":"correct","turn_id":1,"heard":"40","likely":"14","reason":"clip","confidence":0.99}
            ]}),
            supported_result_format: None,
        };
        live.engine.separate_editor = true;
        let patch = live.serve(&call);
        assert_eq!(statuses(&patch), ["ok"], "{patch}");
        call.call_id = "hint_ops".into();
        call.tool = spec::HINT.into();
        call.arguments = json!({"base_rev":live.rev("hint_rev"),"ops":[
            {"op":"show","kind":"ask","text":"Which day suits you?","why":"No date","topic_id":"new-1","intent":"day"}
        ]});
        assert_eq!(live.serve(&call)["code"], "unknown_tool");
        live.engine.separate_editor = false;
        call.thread_id = "thread".into();
        call.turn_id = "turn".into();
        let hint = live.serve(&call);
        assert_eq!(statuses(&hint), ["ok"], "{hint}");
        assert_eq!(live.hints[0].topic, board["results"][0]["topic_id"]);

        call.thread_id = thread.into();
        call.turn_id = turn.into();
        call.arguments["base_rev"] = json!(live.rev("hint_rev"));
        let stale = live.serve(&call);
        assert_eq!(stale["results"][0]["code"], "unknown_topic", "{stale}");
    }
}

#[test]
fn agent_refs_never_take_over_an_existing_id() {
    let mut live = Live::new(TALK);
    let reply = live.board(json!([{"op":"create_topic","title":"Budget","ref":"new-1"}]));
    let old = reply["results"][0]["topic_id"].as_str().unwrap().to_owned();
    let entry = live.fact(&old, 5, "120 euro", "Delivery costs 120 euro");
    let fact = |topic: &str| {
        json!({"op":"add_fact","topic_id":topic,"kind":"decision","text":"40 trays ordered",
            "turn_id":1,"quote":"40 trays of salmon"})
    };
    // Whatever the new topic was meant to be, nothing lands in the old one.
    for taken in [&old, &entry] {
        let reply = live.board(json!([
            {"op":"create_topic","title":"Food","ref":taken},
            fact(taken)
        ]));
        assert_eq!(reply["results"][0]["code"], "reserved_ref", "{reply}");
        assert_eq!(reply["results"][1]["code"], "unclear_ref", "{reply}");
        assert_eq!(live.topics.topics.len(), 1);
        assert_eq!(live.topic(&old).related.len(), 1);
    }
    let reply = live.board(json!([
        {"op":"create_topic","title":"Food","ref":"new-1"},
        fact("new-1"),
        {"op":"create_topic","title":"Travel","ref":"new-1"},
        fact("new-1"),
        {"op":"open_question","topic_id":&old,"text":"Who pays?","intent":"payer","turn_ids":[5],"ref":"new-2"},
        {"op":"update_question","question_id":"new-2","state":"open","known":"It costs 120 euro"}
    ]));
    let codes = reply["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["code"].clone())
        .collect::<Vec<_>>();
    assert_eq!(
        json!(codes),
        json!([null, null, "duplicate_ref", "unclear_ref", null, null]),
        "{reply}"
    );
    assert_eq!(live.topics.topics.len(), 2);
    // A name is free again in the next call.
    let reply = live.board(json!([{"op":"create_topic","title":"Travel","ref":"new-1"}]));
    assert_eq!(reply["status"], "ok", "{reply}");
}

#[test]
fn details_alone_cannot_export_an_empty_overview() {
    let mut live = Live::new(TALK);
    note(
        &mut live,
        0,
        json!([{"op":"upsert_section","layer":"details","section_id":"a","heading":"A","markdown":"00:01 · Ada"}]),
    );
    let dir = tempfile::tempdir().unwrap();
    let summary = live.engine.note.summary();
    assert!(crate::store::note_parts(&summary).1.contains("00:01"));
    assert!(crate::store::export_overview(dir.path(), &summary).is_err());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn revised_sources_replace_or_retract_only_the_cited_item_without_answering_it() {
    let mut live = Live::new(TALK);
    let topic =
        live.board(json!([{"op":"create_topic","title":"Order"}]))["results"][0]["topic_id"]
            .clone();
    let fact = live.fact(topic.as_str().unwrap(), 1, "40 trays", "40 trays ordered");
    let opened=live.board(json!([{"op":"open_question","topic_id":topic,"intent":"owner","text":"Who brings the rice?","turn_ids":[2]}]));
    let id = opened["results"][0]["question_id"].clone();
    let replace = |quote: &str, text: Value| json!({"op":"revise_source","topic_id":topic,"turn_id":2,"quote":quote,"text":text,"question_id":id});
    assert_eq!(
        statuses(&live.board(json!([replace("rice", Value::Null)]))),
        ["invalid"]
    );
    live.rows[1].edit_wording("Who brings the bread?".into());
    live.rows[0].edit_wording("We ordered 14 trays of salmon".into());
    let briefing = live.lend(|engine, m| engine.briefing(m));
    assert_eq!(briefing["revised_sources"][0]["question_id"], id);
    assert_eq!(
        briefing["revised_sources"][0]["caption"],
        "Who brings the bread?"
    );
    assert_eq!(briefing["revised_sources"][1]["entry_id"], fact);
    let before = json!(live.topics);
    assert_eq!(
        statuses(&live.board(json!([replace("rice", json!("Invalid"))]))),
        ["invalid"]
    );
    assert_eq!(json!(live.topics), before);
    let changes=live.board(json!([replace("bread",json!("Who brings bread?")),
        {"op":"revise_source","topic_id":topic,"entry_id":fact,"turn_id":1,"quote":"14 trays","text":"14 trays ordered"}]));
    assert_eq!(statuses(&changes), ["ok", "ok"], "{changes}");
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
    let saved: MeetingTopics = serde_json::from_value(json!(live.topics)).unwrap();
    let q = &saved.topics[0].questions[0];
    assert_eq!(q.question_id, id);
    assert_eq!(q.text, "Who brings bread?");
    assert_eq!(saved.topics[0].related[1].text, q.text);
    assert_eq!(q.sources[0]["quote"], "bread");
    assert!(q.pending() && q.answer.is_none());
    assert_eq!(saved.topics[0].related[0].entry_id, fact);
    assert_eq!(saved.topics[0].related[0].text, "14 trays ordered");
    live.rows[1].edit_wording("Rice arrived.".into());
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
    assert_eq!(live.topics.topics[0].questions.len(), 1);
    let mut op = replace("Rice arrived", Value::Null);
    assert_eq!(statuses(&live.board(json!([op]))), ["invalid"]);
    op["retract"] = json!(true);
    let reply = live.board(json!([op]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert!(live.topics.topics[0].questions.is_empty());
    assert_eq!(live.topics.topics[0].related.len(), 1);
}

#[test]
fn cosmetic_source_reanchors_preserve_progress_until_the_question_changes() {
    let mut live = Live::new(TALK);
    let topic =
        live.board(json!([{"op":"create_topic","title":"Delivery"}]))["results"][0]["topic_id"]
            .clone();
    let question=live.board(json!([{"op":"open_question","topic_id":topic,"intent":"owner","text":"Who brings the rice?","turn_ids":[2]}]))["results"][0]["question_id"].clone();
    let partial=live.board(json!([{"op":"update_question","question_id":question,"state":"partial","known":"Ben","gaps":["time"],"answer_turn_id":3,"answer_quote":"Ben brings the rice"}]));
    assert_eq!(statuses(&partial), ["ok"], "{partial}");
    let progress = live.topics.topics[0].questions[0].clone();
    assert_eq!(progress.state, AnswerState::Partial);
    assert!(progress.answer.is_some());
    let mut op = json!({"op":"revise_source","topic_id":topic,"turn_id":2,"question_id":question,"reanchor":true});
    for caption in ["Who brings the rice.", "Who brings the rice!"] {
        live.rows[1].edit_wording(caption.into());
        op["quote"] = json!(caption);
        let receipt = live.board(json!([op]));
        assert_eq!(receipt["results"][0]["reanchored"], true, "{receipt}");
        let q = &live.topics.topics[0].questions[0];
        assert_eq!(q.sources[0]["quote"], caption);
        assert_eq!(q.state, progress.state);
        assert_eq!(q.answer, progress.answer);
        assert_eq!(q.known, progress.known);
        assert_eq!(q.gaps, progress.gaps);
        op["reanchor"] = json!(false);
        op["text"] = json!(progress.text);
    }
    live.rows[1].edit_wording("Who orders fish?".into());
    op["quote"] = json!("orders fish");
    op["text"] = json!("Who orders fish?");
    assert_eq!(statuses(&live.board(json!([op]))), ["ok"]);
    let q = &live.topics.topics[0].questions[0];
    assert_eq!(q.state, AnswerState::Open);
    assert!(q.answer.is_none() && q.gaps.is_empty() && q.known.is_empty());
}

const FIRST_AID: &str = "[00:01] Ada · I will order the badges\n\
[00:05] Ada · Who covers first aid? Who chairs?\n\
[00:09] Ben · Let's come back to that. I will ask HR, and I will print the maps\n\
[00:20] Ada · Maria covers first aid\n\
[00:30] Ada · Actually nobody covers first aid\n\
[00:40] Speaker 1 (?) · I can cover first aid";

fn first_aid(topic: &str) -> Value {
    json!([
        {"op":"open_question","topic_id":topic,"text":"Who covers first aid?","intent":"first-aid","turn_ids":[2],"ref":"first-aid"},
        {"op":"update_question","question_id":"first-aid","state":"deferred","known":"Ask HR",
            "answer_turn_id":3,"answer_quote":"come back to that"},
        {"op":"add_fact","topic_id":topic,"kind":"action","text":"Ask HR about first aid","turn_id":3,
            "quote":"I will ask HR","follow_up_question_id":"first-aid"}
    ])
}

/// A parked question with three open tasks. Only the HR one follows it up.
struct Parked {
    live: Live,
    topic: String,
    badges: String,
    hr: String,
    maps: String,
}

impl Parked {
    fn new() -> Self {
        let mut live = Live::new(FIRST_AID);
        let mut ops = vec![json!({"op":"create_topic","title":"Safety","ref":"new-1"})];
        ops.extend(first_aid("new-1").as_array().unwrap().clone());
        ops.extend([
            // Nobody can follow up a question before it is asked.
            json!({"op":"add_fact","topic_id":"new-1","kind":"action","text":"Order badges","turn_id":1,
                "quote":"order the badges","follow_up_question_id":"first-aid"}),
            json!({"op":"add_fact","topic_id":"new-1","kind":"action","text":"Print maps","turn_id":3,"quote":"print the maps"}),
        ]);
        let reply = live.board(json!(ops));
        assert_eq!(statuses(&reply), ["ok"; 6], "{reply}");
        assert_eq!(reply["results"][3]["follow_up_question_id"], "q-1");
        assert!(reply["results"][4]["follow_up_question_id"].is_null());
        let topic = reply["results"][0]["topic_id"].as_str().unwrap().to_owned();
        let task = |i: usize| {
            let entry = reply["results"][i]["entry_id"].as_str().unwrap();
            format!("{topic}/{entry}")
        };
        let (hr, badges, maps) = (task(3), task(4), task(5));
        Self {
            live,
            topic,
            badges,
            hr,
            maps,
        }
    }

    fn answer(&mut self, state: &str) -> Value {
        let (turn, quote) = if state == "answered" {
            (4, "Maria covers first aid")
        } else {
            (5, "nobody covers first aid")
        };
        let reply = self
            .live
            .board(json!([{"op":"update_question","question_id":"q-1",
            "state":state,"answer":quote,"answer_turn_id":turn,"answer_quote":quote}]));
        reply["results"][0].clone()
    }

    fn outcome(&self, id: &str) -> Value {
        let rows = tasks::context(&self.live.topics);
        let found = rows.iter().filter(|r| r["id"] == id).collect::<Vec<_>>();
        assert_eq!(found.len(), 1, "{id}");
        found[0]["outcome"].clone()
    }

    /// Whether the follow-up is completed. The other commitments never are.
    fn done(&self) -> bool {
        assert!(self.outcome(&self.badges).is_null());
        assert!(self.outcome(&self.maps).is_null());
        self.outcome(&self.hr) == "completed"
    }

    fn status(&self) -> Value {
        json!(self.live.topic(&self.topic).status)
    }

    fn reload(&mut self) {
        self.live.topics = serde_json::from_value(json!(self.live.topics)).unwrap();
    }

    fn briefing(&mut self) -> Value {
        self.live.lend(|engine, m| engine.briefing(m))
    }
}

#[test]
fn a_later_answer_settles_a_deferred_question_and_only_its_follow_up() {
    for status in ["open", "deferred"] {
        for state in ["answered", "negative"] {
            let mut p = Parked::new();
            if status != "open" {
                let reply = p
                    .live
                    .board(json!([{"op":"update_topic","topic_id":p.topic,"status":status}]));
                assert_eq!(statuses(&reply), ["ok"], "{reply}");
            }
            p.reload();
            assert_eq!(
                p.briefing()["deferred_questions"],
                json!([{"question_id":"q-1","topic_id":p.topic,"text":"Who covers first aid?"}])
            );
            assert!(!p.done());
            let reply = p.answer(state);
            assert_eq!(reply["status"], "ok", "{status} {state} {reply}");
            p.reload();
            let q = &p.live.topic(&p.topic).questions[0];
            assert_eq!(json!(q.state), state);
            assert!(p.done());
            assert!(p.briefing()["deferred_questions"].is_null());
            // A topic parked for this question is settled with it.
            let expected = if status == "open" { "open" } else { "covered" };
            assert_eq!(p.status(), expected);
        }
    }
}

#[test]
fn a_topic_stays_parked_until_its_last_deferred_question_is_answered() {
    let mut p = Parked::new();
    let reply = p.live.board(json!([
        {"op":"open_question","topic_id":p.topic,"text":"Who chairs?","intent":"chair","turn_ids":[2]},
        {"op":"update_question","question_id":"q-2","state":"deferred","known":"Later",
            "answer_turn_id":3,"answer_quote":"come back to that"},
        {"op":"update_topic","topic_id":p.topic,"status":"covered"},
        {"op":"update_topic","topic_id":p.topic,"status":"deferred"}
    ]));
    assert_eq!(reply["results"][2]["code"], "questions_deferred", "{reply}");
    assert_eq!(p.status(), "deferred");
    assert_eq!(p.answer("answered")["status"], "ok");
    assert!(p.done());
    assert_eq!(p.status(), "deferred");
    let reply = p.live.board(
        json!([{"op":"update_question","question_id":"q-2","state":"negative","answer":"Nobody",
        "answer_turn_id":5,"answer_quote":"nobody"}]),
    );
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert_eq!(p.status(), "covered");
}

#[test]
fn only_a_deferred_question_on_the_same_topic_can_have_a_follow_up() {
    let mut live = Live::new(FIRST_AID);
    let reply = live.board(json!([
        {"op":"create_topic","title":"Safety","ref":"new-1"},
        {"op":"create_topic","title":"Venue","ref":"new-2"},
        {"op":"open_question","topic_id":"new-1","text":"Who covers first aid?","intent":"first-aid","turn_ids":[2]},
        {"op":"add_fact","topic_id":"new-1","kind":"action","text":"Print maps","turn_id":3,
            "quote":"print the maps","follow_up_question_id":"q-1"},
        {"op":"update_question","question_id":"q-1","state":"deferred","known":"Later",
            "answer_turn_id":3,"answer_quote":"come back to that"},
        {"op":"add_fact","topic_id":"new-2","kind":"action","text":"Ask HR","turn_id":3,
            "quote":"ask HR","follow_up_question_id":"q-1"},
        {"op":"update_question","question_id":"q-1","state":"answered","answer":"Maria",
            "answer_turn_id":4,"answer_quote":"Maria covers first aid"}
    ]));
    assert_eq!(statuses(&reply), ["ok"; 7], "{reply}");
    let rows = tasks::context(&live.topics);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r["outcome"].is_null()), "{rows:?}");
}

#[test]
fn a_follow_up_can_be_recorded_on_a_parked_topic_and_revised() {
    let mut p = Parked::new();
    let entry = p.hr.rsplit_once('/').unwrap().1.to_owned();
    let revise = |text: &str, link: Value| {
        json!({"op":"add_fact","kind":"action","text":text,"turn_id":3,"quote":"I will ask HR",
            "replaces_entry_id":entry,"follow_up_question_id":link})
    };
    let mut keep = revise("Ask HR by Friday", json!("q-1"));
    keep["topic_id"] = json!(p.topic);
    let reply = p.live.board(json!([
        {"op":"update_topic","topic_id":p.topic,"status":"deferred"}, keep
    ]));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    assert_eq!(p.status(), "deferred");
    p.answer("answered");
    assert!(p.done());
    // A detail added after the answer keeps the link. A new commitment drops it.
    for (text, link, done) in [
        ("Ask HR by Monday", json!("q-1"), true),
        ("Thank HR", Value::Null, false),
    ] {
        let mut op = revise(text, link);
        op["topic_id"] = json!(p.topic);
        let reply = p.live.board(json!([op]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        assert_eq!(p.done(), done, "{text}");
    }
}

#[test]
fn a_refused_answer_leaves_the_follow_up_open() {
    // The user's own deferral wins.
    let mut p = Parked::new();
    let _ = crate::desktop::A::Later(0).set_topic_status(&mut p.live.topics);
    assert!(p.briefing()["deferred_questions"].is_null());
    let reply = p.answer("answered");
    assert_eq!(reply["code"], "closed_by_user", "{reply}");
    assert!(!p.done());

    let mut p = Parked::new();
    let reply = p.live.board(
        json!([{"op":"update_question","question_id":"q-1","state":"answered",
        "answer":"Someone","answer_turn_id":6,"answer_quote":"I can cover first aid"}]),
    );
    assert_eq!(
        reply["results"][0]["code"], "speaker_unconfirmed",
        "{reply}"
    );
    assert!(!p.done());
}

#[test]
fn a_later_answer_keeps_task_results_the_user_set() {
    for clicks in [1, 2] {
        let mut p = Parked::new();
        for _ in 0..clicks {
            assert!(tasks::toggle(&mut p.live.topics, &p.hr));
        }
        let before = p.live.topics.memory["task_results"].clone();
        assert_eq!(p.answer("answered")["status"], "ok");
        assert_eq!(p.live.topics.memory["task_results"], before);
        p.live
            .board(json!([{"op":"update_question","question_id":"q-1","state":"open"}]));
        assert_eq!(p.live.topics.memory["task_results"], before);
    }
}

#[test]
fn a_follow_up_reopens_when_its_answer_is_withdrawn_or_loses_its_evidence() {
    let mut p = Parked::new();
    p.answer("answered");
    // A revised answer carries the follow-up along.
    assert_eq!(p.answer("negative")["status"], "ok");
    assert_eq!(p.live.topics.memory["task_results"][&p.hr]["turn_id"], 5);
    assert!(p.done());

    let mut edited = p.live.topics.clone();
    let mut rows = p.live.rows.clone();
    rows[4].manual_edit = Some("Maria does".into());
    conversation::reconcile_turns(&mut edited, &p.live.transcript, &rows);
    assert!(edited.memory["task_results"][&p.hr].is_null());
    tasks::sync_follow_ups(&mut edited);
    assert!(edited.memory["task_results"][&p.hr].is_null());
    // Undoing the edit brings the result back.
    conversation::reconcile_turns(&mut edited, &p.live.transcript, &p.live.rows);
    assert_eq!(edited.memory["task_results"][&p.hr]["turn_id"], 5);

    let reply = p
        .live
        .board(json!([{"op":"update_question","question_id":"q-1","state":"open"}]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert!(!p.done());
}

#[test]
fn a_reopened_follow_up_does_not_bring_back_a_stale_hint() {
    let mut p = Parked::new();
    let entry = p.hr.rsplit_once('/').unwrap().1.to_owned();
    let facts = p.live.topics.topics.iter_mut().flat_map(|t| &mut t.related);
    for fact in facts.filter(|h| h.entry_id == entry) {
        fact.intent = "ask-hr".into();
    }
    let cue = |stale: bool| json!({"id":p.topic,"kind":"remind","text":"Ask HR","intent":"ask-hr","state":"live","stale":stale});
    p.live.topics.memory["history"] = json!([cue(true), cue(false)]);
    let states = |board: &MeetingTopics| {
        let rows = board.memory["history"].as_array().unwrap().iter();
        rows.map(|r| r["state"].clone()).collect::<Vec<_>>()
    };
    p.answer("answered");
    assert_eq!(states(&p.live.topics), ["addressed", "addressed"]);

    // The answer loses its evidence, or the question is opened again.
    let mut edited = p.live.topics.clone();
    let mut rows = p.live.rows.clone();
    rows[3].manual_edit = Some("Maria left".into());
    conversation::reconcile_turns(&mut edited, &p.live.transcript, &rows);
    assert_eq!(states(&edited), ["withdrawn", "unaddressed"]);
    p.live
        .board(json!([{"op":"update_question","question_id":"q-1","state":"open"}]));
    assert_eq!(states(&p.live.topics), ["withdrawn", "unaddressed"]);
}

#[test]
fn asking_the_question_again_reopens_its_follow_up() {
    let mut p = Parked::new();
    p.answer("answered");
    assert!(p.done());
    let reply = p.live.board(
        json!([{"op":"open_question","topic_id":p.topic,"text":"Who covers first aid?",
        "intent":"first-aid","turn_ids":[6]}]),
    );
    assert_eq!(reply["results"][0]["state"], "open", "{reply}");
    assert_eq!(reply["results"][0]["question_id"], "q-1");
    assert!(!p.done());
}

#[test]
fn a_follow_up_keeps_its_identity_through_merge_split_and_undo() {
    // Split nothing, the question with its follow-up, or the question alone.
    for split in 0..3 {
        let mut p = Parked::new();
        // The target has an unrelated task with the same text.
        let reply = p.live.board(json!([
            {"op":"create_topic","title":"Venue","ref":"new-1"},
            {"op":"add_fact","topic_id":"new-1","kind":"action","text":"Ask HR about first aid","turn_id":1,"quote":"I will order"},
            {"op":"merge_topics","source_topic_ids":[p.topic],"target_topic_id":"new-1"}
        ]));
        assert_eq!(statuses(&reply), ["ok"; 3], "{reply}");
        let venue = reply["results"][0]["topic_id"].as_str().unwrap().to_owned();
        let other = format!(
            "{venue}/{}",
            reply["results"][1]["entry_id"].as_str().unwrap()
        );
        if split > 0 {
            let related = &p.live.topic(&venue).related;
            let hr = related.iter().find(|h| !h.follow_up.is_empty()).unwrap();
            let mut moved = vec![json!("q-1")];
            if split == 1 {
                moved.push(json!(hr.entry_id));
            }
            let reply = p
                .live
                .board(json!([{"op":"split_topic","source_topic_id":venue,
                "new_title":"First aid","move_entry_ids":moved}]));
            assert_eq!(statuses(&reply), ["ok"], "{reply}");
        }
        p.reload();
        assert_eq!(p.answer("answered")["status"], "ok");
        assert!(p.done());
        p.reload();
        merge::undo(&mut p.live.topics, &p.live.rows).unwrap();
        p.reload();
        assert!(p.done(), "{split}");
        assert!(p.outcome(&other).is_null());
    }
}

#[test]
fn undoing_a_merge_of_identical_deferred_questions_restores_each_follow_up() {
    for (source, target) in [(0, 1), (1, 0)] {
        let mut live = Live::new(FIRST_AID);
        let mut ids = Vec::new();
        let mut tasks = Vec::new();
        for (title, text) in [
            ("Safety", "Ask HR about first aid"),
            ("Venue", "Ask the venue"),
        ] {
            let made = live.board(json!([{"op":"create_topic","title":title}]));
            let id = made["results"][0]["topic_id"].as_str().unwrap().to_owned();
            let mut ops = first_aid(&id);
            ops[2]["text"] = json!(text);
            let reply = live.board(ops);
            assert_eq!(statuses(&reply), ["ok"; 3], "{reply}");
            tasks.push(format!(
                "{id}/{}",
                reply["results"][2]["entry_id"].as_str().unwrap()
            ));
            ids.push(id);
        }
        let done = |live: &Live| {
            let rows = tasks::context(&live.topics);
            [0, 1].map(|i| {
                let row = rows.iter().find(|r| r["id"] == tasks[i].as_str()).unwrap();
                row["outcome"] == "completed"
            })
        };
        let reply = live.board(
            json!([{"op":"merge_topics","source_topic_ids":[ids[source]],"target_topic_id":ids[target]},
            {"op":"update_question","question_id":format!("q-{}", source + 1),"state":"answered",
                "answer":"Maria","answer_turn_id":4,"answer_quote":"Maria covers first aid"}]),
        );
        assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
        assert_eq!(done(&live), [true, true]);
        live.topics = serde_json::from_value(json!(live.topics)).unwrap();
        merge::undo(&mut live.topics, &live.rows).unwrap();
        // The source question is deferred again, and so is its follow-up.
        assert_eq!(
            live.topic(&ids[source]).questions[0].state,
            AnswerState::Deferred
        );
        assert_eq!(done(&live), [target == 0, target == 1]);
        // Each question answers for its own follow-up again.
        let reply = live.board(
            json!([{"op":"update_question","question_id":format!("q-{}", source + 1),
            "state":"negative","answer":"Nobody","answer_turn_id":5,"answer_quote":"nobody"}]),
        );
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        assert_eq!(done(&live), [true, true]);
    }
}

#[test]
fn superseded_equal_follow_ups_keep_the_question_of_their_topic() {
    for same_question in [true, false] {
        let mut live = Live::new(FIRST_AID);
        let mut add = |title: &str, question: &str, intent: &str| {
            let made = live.board(json!([{"op":"create_topic","title":title}]));
            let id = made["results"][0]["topic_id"].as_str().unwrap().to_owned();
            let mut ops = first_aid(&id);
            ops[0]["text"] = json!(question);
            ops[0]["intent"] = json!(intent);
            let reply = live.board(ops);
            assert_eq!(statuses(&reply), ["ok"; 3], "{reply}");
            id
        };
        let safety = add("Safety", "Who covers first aid?", "first-aid");
        let venue = if same_question {
            add("Venue", "Who covers first aid?", "first-aid")
        } else {
            add("Venue", "Is there a first aid room?", "room")
        };
        let actions = |live: &Live, id: &str| {
            let rows = live.topic(id).related.iter();
            rows.filter(|h| h.kind == crate::store::Kind::Action)
                .cloned()
                .collect::<Vec<_>>()
        };
        let links = |live: &Live, id: &str| {
            let rows = actions(live, id);
            json!(rows.iter().map(|h| &h.follow_up).collect::<Vec<_>>())
        };
        let before = json!(live.topics.topics);
        merge::combine(&mut live.topics, &safety, &venue).unwrap();
        // One question needs one action. Two questions need both.
        let expected = if same_question {
            json!(["q-2"])
        } else {
            json!(["q-2", "q-1"])
        };
        assert_eq!(links(&live, &venue), expected);
        let merged = live.topics.clone();
        merge::undo(&mut live.topics, &live.rows).unwrap();
        for (now, old) in live.topics.topics.iter().zip(before.as_array().unwrap()) {
            assert_eq!(json!(now.related), old["related"]);
        }
        // A correction while merged leaves each topic its own question.
        live.topics = merged;
        let entry = actions(&live, &venue)[0].entry_id.clone();
        let reply = live.board(json!([{"op":"add_fact","topic_id":venue,"kind":"action",
            "text":"Ask HR about first aid today","turn_id":3,"quote":"I will ask HR",
            "replaces_entry_id":entry,"follow_up_question_id":"q-2"}]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        merge::undo(&mut live.topics, &live.rows).unwrap();
        assert_eq!(links(&live, &safety), json!(["q-1"]));
        assert_eq!(links(&live, &venue), json!(["q-2"]));
        assert_eq!(
            actions(&live, &safety)[0].text.ends_with("today"),
            same_question
        );
        let reply = live.board(json!([{"op":"update_question","question_id":"q-1",
            "state":"answered","answer":"Maria","answer_turn_id":4,
            "answer_quote":"Maria covers first aid"}]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        let rows = tasks::context(&live.topics);
        let done = |id: &str| {
            let task = format!("{id}/{}", actions(&live, id)[0].entry_id);
            rows.iter().find(|r| r["id"] == task.as_str()).unwrap()["outcome"] == "completed"
        };
        assert!(done(&safety));
        assert!(!done(&venue));
    }
}

#[test]
fn superseded_undo_keeps_a_changed_follow_up_link() {
    // The shared action loses its link, or follows up another question.
    for relinked in [false, true] {
        // The action can get new wording after that.
        for reworded in [false, true] {
            let mut live = Live::new(FIRST_AID);
            let mut ids = Vec::new();
            for title in ["Safety", "Venue"] {
                let made = live.board(json!([{"op":"create_topic","title":title}]));
                let id = made["results"][0]["topic_id"].as_str().unwrap().to_owned();
                let reply = live.board(first_aid(&id));
                assert_eq!(statuses(&reply), ["ok"; 3], "{reply}");
                ids.push(id);
            }
            let action = |live: &Live, id: &str| {
                let rows = &live.topic(id).related;
                let found = rows.iter().find(|h| h.kind == crate::store::Kind::Action);
                found.unwrap().clone()
            };
            merge::combine(&mut live.topics, &ids[0], &ids[1]).unwrap();
            let entry = action(&live, &ids[1]).entry_id;
            let mut change = json!({"op":"add_fact","topic_id":ids[1],"kind":"action",
                "text":"Ask HR about first aid","turn_id":3,"quote":"I will ask HR",
                "replaces_entry_id":entry});
            if relinked {
                let reply = live.board(json!([
                    {"op":"open_question","topic_id":ids[1],"text":"Who chairs?","intent":"chair","turn_ids":[2],"ref":"chair"},
                    {"op":"update_question","question_id":"chair","state":"deferred","known":"Ask HR",
                        "answer_turn_id":3,"answer_quote":"come back to that"}
                ]));
                assert_eq!(statuses(&reply), ["ok"; 2], "{reply}");
                change["follow_up_question_id"] = json!("q-3");
            }
            let link = if relinked { "q-3" } else { "" };
            let reply = live.board(json!([change]));
            assert_eq!(statuses(&reply), ["ok"], "{reply}");
            assert_eq!(action(&live, &ids[1]).follow_up, link);
            if reworded {
                change["text"] = json!("Ask HR about first aid today");
                let reply = live.board(json!([change]));
                assert_eq!(statuses(&reply), ["ok"], "{reply}");
            }
            live.topics = serde_json::from_value(json!(live.topics)).unwrap();
            merge::undo(&mut live.topics, &live.rows).unwrap();
            for id in &ids {
                let now = action(&live, id);
                assert_eq!(now.follow_up, link, "{id}");
                assert_eq!(now.superseded.len(), usize::from(reworded));
                assert!(now.superseded.iter().all(|h| h.follow_up == link));
            }
            // The restored question no longer completes the action.
            let reply = live.board(json!([{"op":"update_question","question_id":"q-1",
                "state":"answered","answer":"Maria","answer_turn_id":4,
                "answer_quote":"Maria covers first aid"}]));
            assert_eq!(statuses(&reply), ["ok"], "{reply}");
            let task = format!("{}/{}", ids[0], action(&live, &ids[0]).entry_id);
            let rows = tasks::context(&live.topics);
            let row = rows.iter().find(|r| r["id"] == task.as_str()).unwrap();
            assert!(row["outcome"].is_null(), "{row}");
        }
    }
}

#[test]
fn undoing_a_merge_that_parked_the_target_restores_its_status() {
    let mut p = Parked::new();
    let reply = p.live.board(json!([
        {"op":"create_topic","title":"Venue","ref":"new-1"},
        {"op":"add_fact","topic_id":"new-1","kind":"observation","text":"Badges","turn_id":1,"quote":"badges"},
        {"op":"update_topic","topic_id":"new-1","status":"covered"},
        {"op":"merge_topics","source_topic_ids":[p.topic],"target_topic_id":"new-1"}
    ]));
    assert_eq!(statuses(&reply), ["ok"; 4], "{reply}");
    let venue = reply["results"][0]["topic_id"].as_str().unwrap();
    assert_eq!(json!(p.live.topic(venue).status), "deferred");
    merge::undo(&mut p.live.topics, &p.live.rows).unwrap();
    assert_eq!(json!(p.live.topic(venue).status), "covered");
}

#[test]
fn correcting_a_follow_up_into_another_commitment_unlinks_it() {
    for answered in [false, true] {
        for (caption, op, linked) in [
            ("I will ask human resources", json!({"reanchor":true}), true),
            (
                "I will print posters",
                json!({"text":"Print the posters"}),
                false,
            ),
        ] {
            let mut p = Parked::new();
            if answered {
                p.answer("answered");
                assert!(p.done());
            }
            let text = p.live.rows[2].raw_text.replace("I will ask HR", caption);
            p.live.transcript = p.live.transcript.replace("I will ask HR", caption);
            p.live.rows[2].display_text = text;
            let mut op = op;
            op["op"] = json!("revise_source");
            op["topic_id"] = json!(p.topic);
            op["entry_id"] = json!(p.hr.rsplit_once('/').unwrap().1);
            op["turn_id"] = json!(3);
            op["quote"] = json!(caption);
            let reply = p.live.board(json!([op]));
            assert_eq!(statuses(&reply), ["ok"], "{reply}");
            if !answered {
                assert_eq!(p.answer("answered")["status"], "ok");
            }
            assert_eq!(p.done(), linked, "{answered} {caption}");
        }
    }
}

#[test]
fn a_changed_link_is_a_revision_of_the_task() {
    let mut p = Parked::new();
    let revise = |link: Value| {
        json!([{"op":"add_fact","topic_id":p.topic,"kind":"action","text":"Ask HR about first aid",
            "turn_id":3,"quote":"I will ask HR","replaces_entry_id":p.hr.rsplit_once('/').unwrap().1,
            "follow_up_question_id":link}])
    };
    let (drop, keep) = (revise(Value::Null), revise(json!("q-1")));
    let old = p.live.rev("board_rev");
    assert_eq!(statuses(&p.live.board(drop)), ["ok"]);
    // An update prepared before that cannot bring the link back.
    let reply = p
        .live
        .call(spec::BOARD, json!({"base_rev":old,"ops":keep.clone()}));
    assert_eq!(statuses(&reply), ["stale"], "{reply}");
    assert_eq!(statuses(&p.live.board(keep)), ["ok"]);
    p.answer("answered");
    assert!(p.done());
}

#[test]
fn only_words_after_the_deferral_settle_it() {
    let mut live = Live::new(
        "[00:01] Ada · Who covers first aid?\n\
[00:05] Ben · Maria might cover it\n\
[00:09] Ada · Let's park that. I will ask HR\n\
[00:20] Ben · Maria will cover it\n\
[00:30] Ada · I will still ask HR",
    );
    let reply = live.board(json!([
        {"op":"create_topic","title":"Safety","ref":"new-1"},
        {"op":"open_question","topic_id":"new-1","text":"Who covers first aid?","intent":"first-aid","turn_ids":[1]},
        {"op":"update_question","question_id":"q-1","state":"deferred","known":"Later",
            "answer_turn_id":3,"answer_quote":"park that"},
        {"op":"add_fact","topic_id":"new-1","kind":"action","text":"Ask HR","turn_id":3,
            "quote":"I will ask HR","follow_up_question_id":"q-1"},
        {"op":"add_fact","topic_id":"new-1","kind":"action","text":"Ask HR anyway","turn_id":5,
            "quote":"I will still ask HR","follow_up_question_id":"q-1"}
    ]));
    assert_eq!(statuses(&reply), ["ok"; 5], "{reply}");
    let outcomes = |live: &Live| {
        let rows = tasks::context(&live.topics);
        [0, 1].map(|i| rows[i]["outcome"].clone())
    };
    let answer = |turn: u64, quote: &str| {
        json!([{"op":"update_question","question_id":"q-1","state":"answered","answer":"Maria",
            "answer_turn_id":turn,"answer_quote":quote}])
    };
    let reply = live.board(answer(2, "Maria might cover it"));
    assert_eq!(reply["results"][0]["code"], "not_accepted", "{reply}");
    assert_eq!(
        live.topics.topics[0].questions[0].state,
        AnswerState::Deferred
    );
    assert_eq!(outcomes(&live), [Value::Null, Value::Null]);
    // A task taken on after the answer was not waiting for it.
    let reply = live.board(answer(4, "Maria will cover it"));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert_eq!(outcomes(&live), [json!("completed"), Value::Null]);
}

#[test]
fn a_follow_up_revised_after_chained_merges_stays_settled_through_undo() {
    let mut p = Parked::new();
    let mut from = p.topic.clone();
    for title in ["Venue", "Event"] {
        let reply = p.live.board(json!([
            {"op":"create_topic","title":title,"ref":"new-1"},
            {"op":"merge_topics","source_topic_ids":[from],"target_topic_id":"new-1"}
        ]));
        assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
        from = reply["results"][0]["topic_id"].as_str().unwrap().to_owned();
    }
    let related = &p.live.topic(&from).related;
    let entry = related.iter().find(|h| !h.follow_up.is_empty()).unwrap();
    let revise = json!([{"op":"add_fact","topic_id":from,"kind":"action","text":"Ask HR about Maria",
        "turn_id":4,"quote":"Maria covers","replaces_entry_id":entry.entry_id,
        "follow_up_question_id":"q-1"}]);
    assert_eq!(statuses(&p.live.board(revise)), ["ok"]);
    assert_eq!(p.answer("negative")["status"], "ok");
    assert!(p.done());
    for _ in 0..2 {
        p.reload();
        merge::undo(&mut p.live.topics, &p.live.rows).unwrap();
        assert!(p.done());
    }
    conversation::reconcile_turns(&mut p.live.topics, &p.live.transcript, &p.live.rows);
    assert!(p.done());
    let hr = p.live.topic(&p.topic).related.iter();
    assert_eq!(hr.filter(|h| h.text == "Ask HR about Maria").count(), 1);
}

/// Answer q-1 through the Agent's tools or an Astra Live update.
fn settle(live: &mut Live, agent: bool, turn: u64, quote: &str) {
    if agent {
        live.board(json!([{"op":"update_question","question_id":"q-1",
            "state":"answered","answer":"Maria","answer_turn_id":turn,"answer_quote":quote}]));
        return;
    }
    let before = live.topics.topics.clone();
    let reply = json!({"changes":[{"id":topic_key(&before[0]),"kind":"observation","turn_id":turn,
        "quote":quote,"intent":"cover","state":"answered","known":"Maria","gaps":[]}]});
    crate::desktop::assistant::merge_memory(
        &mut live.topics,
        &live.transcript,
        &live.rows,
        &reply.to_string(),
        0..live.rows.len(),
        crate::desktop::assistant::MemoryContext {
            live: None,
            active: &[],
            before: &before,
            notes: Some(""),
        },
    )
    .unwrap();
}

fn join(live: &mut Live, ids: &[u64], shown: u64) {
    let all = ids.iter().map(|id| live.rows[*id as usize - 1].visible());
    let all = all.collect::<Vec<_>>().join(" ");
    let words = ids
        .iter()
        .map(|id| if *id == shown { all.as_str() } else { "" })
        .collect::<Vec<_>>();
    let rev = live.rev("transcript_rev");
    let op = boundary(ids, &words);
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
}

/// Defer a question at one turn, with its follow-up from the same words.
fn put_off(live: &mut Live, asked: u64, turn: u64, park: bool) {
    let mut ops = vec![
        json!({"op":"create_topic","title":"Safety","ref":"new-1"}),
        json!({"op":"open_question","topic_id":"new-1","text":"Who covers it?","intent":"cover","turn_ids":[asked]}),
        json!({"op":"update_question","question_id":"q-1","state":"deferred","known":"Later",
            "answer_turn_id":turn,"answer_quote":"Park that"}),
        json!({"op":"add_fact","topic_id":"new-1","kind":"action","text":"Ask HR","turn_id":turn,
            "quote":"Ask HR","follow_up_question_id":"q-1"}),
    ];
    if park {
        ops.push(json!({"op":"update_topic","topic_id":"new-1","status":"deferred"}));
    }
    let reply = live.board(json!(ops));
    assert_eq!(reply["status"], "ok", "{reply}");
}

fn settled(live: &Live) -> [bool; 2] {
    [
        live.topics.topics[0].questions[0].state == AnswerState::Answered,
        tasks::context(&live.topics)[0]["outcome"] == "completed",
    ]
}

#[test]
fn joining_captions_keeps_the_order_in_which_words_were_said() {
    for (quote, accepted) in [
        ("Maria does it", false),
        // Words from two captions count from the first.
        ("HR Maria will", false),
        ("Maria will", true),
    ] {
        // Whichever caption shows the joined words, on both analysis paths.
        for shown in [2, 3, 4] {
            for (agent, park) in [(true, false), (true, true), (false, false), (false, true)] {
                let case = format!("{quote} {shown} {agent} {park}");
                let mut live = aligned(&[
                    "Who covers it?",
                    "Maria does it",
                    "Park that. Ask HR",
                    "Maria will",
                ]);
                let original = live.transcript.clone();
                put_off(&mut live, 1, 3, park);
                join(&mut live, &[2, 3, 4], shown);
                settle(&mut live, agent, shown, quote);
                assert_eq!(settled(&live), [accepted; 2], "{case}");
                conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
                assert_eq!(settled(&live), [accepted; 2], "{case}");

                // An answer that got on record is judged by the words it
                // cites, and still is after the join is undone.
                let mut turns = turns(&live.transcript, &live.rows, 0);
                conversation::trace_joins(&mut turns, &live.rows);
                let q = &mut live.topics.topics[0].questions[0];
                q.state = AnswerState::Answered;
                q.answer = Some(conversation::evidence(&turns[shown as usize - 1], quote));
                conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
                assert_eq!(settled(&live), [true, accepted], "{case}");
                live.rows.iter_mut().for_each(TranscriptTurn::unjoin);
                conversation::reconcile_turns(&mut live.topics, &original, &live.rows);
                assert_eq!(settled(&live), [true, accepted], "{case}");
            }
        }
    }
}

#[test]
fn a_verified_join_is_not_a_new_reading_of_its_deferral() {
    for (quote, accepted) in [("Maria does it", false), ("Maria will", true)] {
        for shown in [2, 3, 4] {
            for agent in [true, false] {
                for park in [true, false] {
                    let mut live = aligned(&[
                        "Who covers it?",
                        "Maria does it",
                        "Park that. Ask HR",
                        "Maria will",
                    ]);
                    join(&mut live, &[2, 3, 4], shown);
                    let row = &mut live.rows[shown as usize - 1];
                    row.correction = Some(Correction {
                        source: "repair".into(),
                        heard: String::new(),
                        likely: String::new(),
                        reason: String::new(),
                        confidence: 1.,
                        vocabulary: false,
                    });
                    let turns = turns(&live.transcript, &live.rows, 0);
                    assert_eq!(turns[shown as usize - 1]["audio_verified"], true);
                    put_off(&mut live, 1, shown, park);
                    settle(&mut live, agent, shown, quote);
                    assert_eq!(
                        settled(&live),
                        [accepted; 2],
                        "{quote} {shown} {agent} {park}"
                    );
                }
            }
        }
    }
}

#[test]
fn an_answer_can_show_on_a_caption_before_its_question() {
    for agent in [true, false] {
        let mut live = aligned(&["Fine.", "Who covers it?", "Park that. Ask HR", "Maria will"]);
        put_off(&mut live, 2, 3, false);
        join(&mut live, &[1, 2, 3, 4], 1);
        settle(&mut live, agent, 1, "Fine.");
        assert_eq!(settled(&live), [false; 2], "{agent}");
        settle(&mut live, agent, 1, "Maria will");
        assert_eq!(settled(&live), [true; 2], "{agent}");
    }
}

#[test]
fn undo_settles_a_restored_topic_whose_question_was_answered() {
    for merges in [1, 2] {
        for case in ["answered", "sibling", "manual", "moved"] {
            let mut p = Parked::new();
            let reply = p.live.board(json!([
                {"op":"open_question","topic_id":p.topic,"text":"Who chairs?","intent":"chair","turn_ids":[2]},
                {"op":"update_question","question_id":"q-2","state":"deferred","known":"Later",
                    "answer_turn_id":3,"answer_quote":"come back to that"}
            ]));
            assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
            if case != "sibling" {
                p.live.topics.topics[0].questions.remove(1);
            }
            let parked = json!([{"op":"update_topic","topic_id":p.topic,"status":"deferred"}]);
            assert_eq!(statuses(&p.live.board(parked)), ["ok"]);
            if case == "manual" {
                let _ = crate::desktop::A::Later(0).set_topic_status(&mut p.live.topics);
            }
            let mut from = p.topic.clone();
            for title in ["Venue", "Event"].iter().take(merges) {
                let reply = p.live.board(json!([
                    {"op":"create_topic","title":title,"ref":"new-1"},
                    {"op":"open_question","topic_id":"new-1","text":format!("When is the {title}?"),
                        "intent":title,"turn_ids":[2]}
                ]));
                let to = reply["results"][0]["topic_id"].as_str().unwrap().to_owned();
                merge::combine(&mut p.live.topics, &from, &to).unwrap();
                from = to;
            }
            if case == "moved" {
                let reply = p
                    .live
                    .board(json!([{"op":"split_topic","source_topic_id":from,
                    "new_title":"First aid","move_entry_ids":["q-1"]}]));
                assert_eq!(statuses(&reply), ["ok"], "{reply}");
            }
            assert_eq!(p.answer("answered")["status"], "ok");
            for _ in 0..merges {
                p.reload();
                merge::undo(&mut p.live.topics, &p.live.rows).unwrap();
            }
            conversation::reconcile_turns(&mut p.live.topics, &p.live.transcript, &p.live.rows);
            assert!(p.done(), "{merges} {case}");
            // Its own question came back answered only in the first case.
            let expected = if case == "answered" {
                "covered"
            } else {
                "deferred"
            };
            assert_eq!(p.status(), expected, "{merges} {case}");
        }
    }
}

fn resegment(live: &mut Live, ids: &[u64], words: &[&str]) {
    let rev = live.rev("transcript_rev");
    let op = boundary(ids, words);
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
}

/// Recheck, save and reopen, then undo every join. Nothing may change.
fn stays(mut live: Live, original: &str, expected: [bool; 2], case: &str) {
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
    assert_eq!(settled(&live), expected, "recheck {case}");
    let dir = tempfile::tempdir().unwrap();
    crate::store::save_topics(dir.path(), &live.topics).unwrap();
    live.topics = crate::store::topics(dir.path()).unwrap();
    live.rows = serde_json::from_value(json!(live.rows)).unwrap();
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
    assert_eq!(settled(&live), expected, "reopened {case}");
    live.rows.iter_mut().for_each(TranscriptTurn::unjoin);
    conversation::reconcile_turns(&mut live.topics, original, &live.rows);
    assert_eq!(settled(&live), expected, "undone {case}");
}

#[test]
fn a_quote_across_joined_captions_is_not_a_later_repetition() {
    let all = "Maria will Park that. Ask HR Maria will not";
    let split = ["Maria will", "", "Park that. Ask HR", "Maria will not"];
    for (ids, words, cited, quote, accepted) in [
        // The last caption stays out of the join, then is part of it.
        (&[2, 3][..], &split[..2], 2, "Maria will", false),
        (&[2, 3], &split[..2], 5, "Maria will", true),
        (&[2, 3, 4, 5], &split, 2, "Maria will", false),
        (&[2, 3, 4, 5], &split, 5, "Maria will", true),
        // One caption shows both. Only distinct words tell them apart.
        (&[2, 3, 4, 5], &[all, "", "", ""], 2, "Maria will", false),
        (&[2, 3, 4, 5], &[all, "", "", ""], 2, "Maria will not", true),
        (&[2, 3, 4, 5], &["", "", "", all], 5, "Maria will", false),
        (&[2, 3, 4, 5], &["", "", "", all], 5, "will not", true),
    ] {
        for (agent, park) in [(true, false), (true, true), (false, false), (false, true)] {
            let case = format!("{words:?} {cited} {quote} {agent} {park}");
            let mut live = aligned(&[
                "Who covers it?",
                "Maria",
                "will",
                "Park that. Ask HR",
                "Maria will not",
            ]);
            let original = live.transcript.clone();
            put_off(&mut live, 1, 4, park);
            resegment(&mut live, ids, words);
            settle(&mut live, agent, cited, quote);
            assert_eq!(settled(&live), [accepted; 2], "{case}");
            stays(live, &original, [accepted; 2], &case);
        }
    }
}

#[test]
fn joining_captions_later_keeps_a_recorded_answer_in_place() {
    let all = "Maria will Park that. Ask HR Maria will";
    for shown in 0..3 {
        for (agent, park) in [(true, false), (true, true), (false, false), (false, true)] {
            let case = format!("{shown} {agent} {park}");
            let mut live = aligned(&[
                "Who covers it?",
                "Maria will",
                "Park that. Ask HR",
                "Maria will",
            ]);
            let original = live.transcript.clone();
            put_off(&mut live, 1, 3, park);
            settle(&mut live, agent, 2, "Maria will");
            assert_eq!(settled(&live), [false; 2], "{case}");
            settle(&mut live, agent, 4, "Maria will");
            assert_eq!(settled(&live), [true; 2], "{case}");
            let mut words = [""; 3];
            words[shown] = all;
            resegment(&mut live, &[2, 3, 4], &words);
            assert_eq!(settled(&live), [true; 2], "{case}");
            // Citing the same words again adds no doubt, whichever caption
            // shows them now.
            settle(&mut live, agent, shown as u64 + 2, "Maria will");
            assert_eq!(settled(&live), [true; 2], "{case}");
            stays(live, &original, [true; 2], &case);
        }
    }
}

#[test]
fn a_corrected_join_keeps_each_quote_in_its_place() {
    let all = "Maira will Park that. Ask HR Maria will not";
    for (words, corrected, cited, quote, accepted) in [
        // The corrected words replace earlier ones. They are no repetition.
        (
            ["Maira will", "", "Park that. Ask HR", "Maria will not"],
            2,
            2,
            "Maria will",
            false,
        ),
        (
            ["Maira will", "", "Park that. Ask HR", "Maria will not"],
            2,
            5,
            "Maria will",
            true,
        ),
        ([all, "", "", ""], 2, 2, "Maria will", false),
        ([all, "", "", ""], 2, 2, "Maria will not", true),
        (["", "", "", all], 5, 5, "Maria will", false),
        (["", "", "", all], 5, 5, "will not", true),
    ] {
        for (agent, park) in [(true, false), (true, true), (false, false), (false, true)] {
            let case = format!("{words:?} {cited} {quote} {agent} {park}");
            let mut live = aligned(&[
                "Who covers it?",
                "Maira",
                "will",
                "Park that. Ask HR",
                "Maria will not",
            ]);
            let original = live.transcript.clone();
            put_off(&mut live, 1, 4, park);
            resegment(&mut live, &[2, 3, 4, 5], &words);
            let rev = live.rev("transcript_rev");
            let reply = live.call(
                spec::TRANSCRIPT,
                json!({"base_rev":rev,"ops":[{"op":"correct","turn_id":corrected,
                    "heard":"Maira","likely":"Maria","reason":"Audio","confidence":0.99}]}),
            );
            assert_eq!(statuses(&reply), ["ok"], "{reply}");
            conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
            settle(&mut live, agent, cited, quote);
            assert_eq!(settled(&live), [accepted; 2], "{case}");
            stays(live, &original, [accepted; 2], &case);
        }
    }
}

#[test]
fn a_short_answer_is_not_part_of_an_earlier_word() {
    for (first, quote, accepted) in [
        ("Yesterday", "Yes", true),
        ("Yesterday", "Yes.", true),
        // A real repetition leaves it open, also without a space after it.
        ("Yes", "Yes", false),
        ("Yes,but", "Yes", false),
    ] {
        for shown in 0..3 {
            for (agent, park) in [(true, false), (true, true), (false, false), (false, true)] {
                let case = format!("{first} {quote} {shown} {agent} {park}");
                let mut live = aligned(&["Who covers it?", first, "Park that. Ask HR", "Yes."]);
                let original = live.transcript.clone();
                put_off(&mut live, 1, 3, park);
                let all = format!("{first} Park that. Ask HR Yes.");
                let mut words = [""; 3];
                words[shown] = &all;
                resegment(&mut live, &[2, 3, 4], &words);
                settle(&mut live, agent, shown as u64 + 2, quote);
                assert_eq!(settled(&live), [accepted; 2], "{case}");
                stays(live, &original, [accepted; 2], &case);
            }
        }
    }
}

#[test]
fn quotes_map_to_captions_across_scripts_and_edits() {
    let from = super::transcript::quoted_from;
    // Scripts without spaces have no word edges to look for.
    assert_eq!(
        from(
            &["寿司三", "つください"],
            &["寿司三つください", ""],
            0,
            "三つ"
        ),
        (0, 1)
    );
    assert_eq!(
        from(
            &["はい", "後で", "はい"],
            &["はい後ではい", "", ""],
            0,
            "はい"
        ),
        (0, 2)
    );
    // Marks split off by normalization stay with their letter.
    assert_eq!(
        from(&["Žluťoučký", "kůň"], &["", "Žluťoučký kůň"], 1, "kůň"),
        (1, 1)
    );
    // The remaining one of two equal parts can be either.
    assert_eq!(
        from(&["Yes", "later", "Yes"], &["Yes", "", ""], 0, "Yes"),
        (0, 2)
    );
    // Words that replaced others cover all of them.
    assert_eq!(
        from(
            &["one", "two", "three"],
            &["one four three", "", ""],
            0,
            "four"
        ),
        (1, 1)
    );
    assert_eq!(from(&["a b", "c d"], &["a x y d", ""], 0, "x y"), (0, 1));
    // Punctuation next to a number, in and out of ASCII.
    let price = ["先等等", "好的，50元"];
    for quote in ["50", "50元", "好的，50", "，50", "的，"] {
        assert_eq!(
            from(&price, &["先等等 好的，50元", ""], 0, quote),
            (1, 1),
            "{quote}"
        );
    }
    for mark in [
        "，", "。", "：", "；", "！", "？", "…", "、", "٫", "٬", "·", "’", ".", ",",
    ] {
        let last = format!("x{mark}50{mark}7{mark}");
        let all = format!("wait {last}");
        assert_eq!(
            from(&["wait", &last], &["", &all], 1, "50"),
            (1, 1),
            "{mark}"
        );
    }
    assert_eq!(
        from(
            &["It is 1.5", "later", "5"],
            &["It is 1.5 later 5", "", ""],
            0,
            "5"
        ),
        (2, 2)
    );
}

#[test]
fn edits_to_a_join_leave_the_other_words_in_place() {
    let from = super::transcript::quoted_from;
    let lines = ["Alix", "Park that. Ask HR", "Maria will", "Jhon"];
    let all = "Alice Park that. Ask HR Maria will John";
    for (quote, rows) in [
        ("Maria will", (2, 2)),
        ("Ask HR", (1, 1)),
        ("Alice", (0, 0)),
        ("John", (3, 3)),
        ("HR Maria", (1, 2)),
    ] {
        assert_eq!(from(&lines, &[all, "", "", ""], 0, quote), rows, "{quote}");
    }
    // Added words can belong to either side, also next to a correction.
    let lines = ["Please", "Park that. Ask HR", "Jhon is next"];
    for text in [
        "Please Park that. Ask HR. Maria will Jhon is next",
        "Please Park that. Ask HR. Maria will John is next",
        "Please Park that. Ask her. Maria will Jhon is next",
    ] {
        assert_eq!(
            from(&lines, &[text, "", ""], 0, "Maria will"),
            (1, 2),
            "{text}"
        );
    }
    assert_eq!(from(&["a", "b"], &["new a b", ""], 0, "new"), (0, 0));
    assert_eq!(from(&["a", "b"], &["a b new", ""], 0, "new"), (1, 1));
    assert_eq!(from(&["", ""], &["new", ""], 0, "new"), (0, 1));
    // A correction at the start of a caption stays there.
    assert_eq!(
        from(
            &["Ask HR", "Mria will"],
            &["Ask HR Maria will", ""],
            0,
            "Maria will"
        ),
        (1, 1)
    );
    // Either I can be the one that stayed. One reading adds the answer.
    let lines = [
        "Please",
        "Park that. Ask HR",
        "I suppose that I can help",
        "Fine",
    ];
    let text = "Please Park that. Ask HR. Maria will. I can help Fine";
    assert_eq!(from(&lines, &[text, "", "", ""], 0, "Maria will"), (1, 2));
    // An added answer may be the later one moved up, or be new.
    let lines = ["Ask HR", "Maria will not"];
    let text = "Ask HR Maria will. Maria will not";
    assert_eq!(from(&lines, &[text, ""], 0, "Maria will."), (0, 1));
}

#[test]
fn any_quote_from_any_join_maps_to_valid_captions() {
    let from = super::transcript::quoted_from;
    let pool = "aBß ẞİıé e\u{301}\u{5d0}\u{5b0}0 5٣.,:;?!…。，！？、·'’-+#€ 好寿三つがカ\u{3099}ไท\u{e35}한\u{1112}\u{1161}👩\u{200d}🚀\u{fe0f}\u{a0}\u{200b}"
        .chars()
        .collect::<Vec<_>>();
    let mut seed = 7_u64;
    let mut next = |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let mut exact = 0;
    for round in 0..200 {
        let lines = (0..2 + next(3))
            .map(|_| {
                (0..1 + next(9))
                    .map(|_| pool[next(pool.len())])
                    .collect::<String>()
            })
            .collect::<Vec<_>>();
        let lines = lines.iter().map(String::as_str).collect::<Vec<_>>();
        let joined = lines.join(" ");
        let mut text = joined.chars().collect::<Vec<_>>();
        let edited = round % 2 == 1;
        for _ in 0..if edited { 1 + next(4) } else { 0 } {
            let at = next(text.len());
            match next(3) {
                0 if text.len() > 1 => drop(text.remove(at)),
                1 => text.insert(at, pool[next(pool.len())]),
                _ => text[at] = pool[next(pool.len())],
            }
        }
        let text = text.into_iter().collect::<String>();
        let at = next(lines.len());
        let mut shown = vec![""; lines.len()];
        shown[at] = &text;
        let edges = text.char_indices().map(|(i, _)| i).chain([text.len()]);
        let edges = edges.collect::<Vec<_>>();
        for (k, &start) in edges.iter().enumerate() {
            for &end in &edges[k + 1..] {
                let quote = &text[start..end];
                let (first, last) = from(&lines, &shown, at, quote);
                assert!(
                    first <= last && last < lines.len(),
                    "{lines:?} {text:?} {quote:?}"
                );
                // A single place in an unedited join is known exactly.
                let once = edges
                    .iter()
                    .filter(|&&i| text[i..].starts_with(quote))
                    .count()
                    == 1;
                let mut offset = 0;
                for (row, line) in lines.iter().enumerate() {
                    let inside = start >= offset && end <= offset + line.len();
                    if !edited && once && inside && quote.chars().any(char::is_alphanumeric) {
                        assert_eq!((first, last), (row, row), "{lines:?} {quote:?}");
                        exact += 1;
                    }
                    offset += line.len() + 1;
                }
            }
        }
    }
    assert!(exact > 1000, "{exact}");
}

/// Every way to match `shown` to `spoken` in order, as the matched pairs.
fn matchings(shown: &[char], spoken: &[char], at: (usize, usize)) -> Vec<Vec<(usize, usize)>> {
    let mut out = vec![Vec::new()];
    for i in at.0..shown.len() {
        for j in at.1..spoken.len() {
            if shown[i] == spoken[j] {
                for mut rest in matchings(shown, spoken, (i + 1, j + 1)) {
                    rest.insert(0, (i, j));
                    out.push(rest);
                }
            }
        }
    }
    out
}

#[test]
fn a_changed_word_covers_every_best_explanation_of_the_edit() {
    let from = super::transcript::quoted_from;
    let mut seed = 11_u64;
    let mut next = |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    for _ in 0..1000 {
        // One word per caption, so each place among them counts.
        let mut letters = |n: usize| (0..n).map(|_| ['a', 'b'][next(2)]).collect::<Vec<_>>();
        let (spoken, mut shown) = (letters(5), letters(4));
        let at = next(shown.len() + 1);
        shown.insert(at, 'x');
        let all = matchings(&shown, &spoken, (0, 0));
        let most = all.iter().map(Vec::len).max().unwrap();
        let (mut first, mut last) = (spoken.len(), 0);
        for kept in all.iter().filter(|kept| kept.len() == most) {
            let left = kept.iter().rev().find(|(i, _)| *i < at);
            let right = kept.iter().find(|(i, _)| *i > at);
            let (from, start) = left.map_or((0, 0), |(i, j)| (i + 1, j + 1));
            let (to, end) = right.copied().unwrap_or((shown.len(), spoken.len()));
            let replaced = end - start >= to - from;
            let (a, b) = if replaced {
                (start, end - 1)
            } else {
                (start.saturating_sub(1), end.min(spoken.len() - 1))
            };
            (first, last) = (first.min(a), last.max(b));
        }
        let lines = spoken.iter().map(char::to_string).collect::<Vec<_>>();
        let lines = lines.iter().map(String::as_str).collect::<Vec<_>>();
        let text = shown
            .iter()
            .map(char::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        let rows = from(&lines, &[&text, "", "", "", ""], 0, "x");
        assert_eq!(rows, (first, last), "{lines:?} {text}");
    }
}

#[test]
fn corrections_around_an_answer_keep_its_order() {
    for (lines, edits, cited, accepted) in [
        // The user's captions around it changed. The answer did not.
        (
            ["Alix", "Park that. Ask HR", "Maria will", "Jhon"],
            &[("Alix", "Alice"), ("Jhon", "John")][..],
            "Maria will",
            true,
        ),
        // Words added next to the deferral may belong to it.
        (
            ["Please", "Park that. Ask HR", "Next topic", "Fine"],
            &[("HR", "HR. Maria will")],
            "Maria will",
            false,
        ),
        // Also when a repeated word lets them pass for a replacement.
        (
            [
                "Please",
                "Park that. Ask HR",
                "I suppose that I can help",
                "Fine",
            ],
            &[("HR I suppose that", "HR. Maria will.")],
            "Maria will",
            false,
        ),
        (
            ["先等等", "Park that. Ask HR", "好的，50元", "Fine"],
            &[],
            "50",
            true,
        ),
    ] {
        for (agent, park) in [(true, false), (true, true), (false, false), (false, true)] {
            let case = format!("{lines:?} {agent} {park}");
            let mut live = aligned(&["Who covers it?", lines[0], lines[1], lines[2], lines[3]]);
            let original = live.transcript.clone();
            put_off(&mut live, 1, 3, park);
            join(&mut live, &[2, 3, 4, 5], 2);
            for (heard, likely) in edits {
                let rev = live.rev("transcript_rev");
                let op = json!({"op":"correct","turn_id":2,"heard":heard,"likely":likely,
                    "reason":"Audio","confidence":0.99});
                let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
                assert_eq!(statuses(&reply), ["ok"], "{reply}");
            }
            conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
            settle(&mut live, agent, 2, cited);
            assert_eq!(settled(&live), [accepted; 2], "{case}");
            stays(live, &original, [accepted; 2], &case);
        }
    }
}

pub(in crate::desktop) const LECTURE: &str = "[17:28] Ada · Nie podano daty założenia\n\
[17:40] Ada · Zaraz powiem, co założyli\n\
[17:51] Ada · Założyli drukarnię w 1921 roku\n\
[17:55] Ben · Według mnie w 1923 roku";

/// A topic whose date and object are still unknown, with a prospective summary.
fn lecture() -> (Live, String, [String; 2]) {
    let mut live = Live::new(LECTURE);
    let reply = live.board(json!([{"op":"create_topic","title":"Założyciele",
        "summary":"Prowadząca zaraz powie, co założyli."}]));
    let topic = reply["results"][0]["topic_id"].as_str().unwrap().to_owned();
    let date = live.fact(&topic, 1, "Nie podano daty", "Data nieznana");
    let object = live.fact(&topic, 2, "Zaraz powiem", "Nie wiadomo, co założyli");
    (live, topic, [date, object])
}

fn answers(topic: &str, [date, object]: &[String; 2]) -> [Value; 2] {
    [
        (date, "Założono w 1921 roku", "1921"),
        (object, "Założyli drukarnię", "drukarnię"),
    ]
    .map(|(entry, text, quote)| {
        json!({"op":"add_fact","topic_id":topic,"replaces_entry_id":entry,
                "kind":"observation","text":text,"turn_id":3,"quote":quote})
    })
}

/// Text and source of the current facts, each with its earlier readings.
fn readings(topic: &crate::store::Topic) -> Value {
    let source = |h: &crate::store::Highlight| json!([h.text, h.turn_id, h.quote]);
    topic
        .related
        .iter()
        .map(|h| {
            json!([
                source(h),
                h.superseded.iter().map(source).collect::<Vec<_>>()
            ])
        })
        .collect()
}

fn answered() -> Value {
    json!([
        [
            ["Założono w 1921 roku", 3, "1921"],
            [["Data nieznana", 1, "Nie podano daty"]]
        ],
        [
            ["Założyli drukarnię", 3, "drukarnię"],
            [["Nie wiadomo, co założyli", 2, "Zaraz powiem"]]
        ]
    ])
}

#[test]
fn superseded_reading_keeps_its_source_apart_from_the_current_fact() {
    let (mut live, topic, entries) = lecture();
    let reply = live.board(json!(answers(&topic, &entries)));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    assert_eq!(readings(live.topic(&topic)), answered());
    // The agent sees only the current account.
    let state = live.call(spec::GET_STATE, json!({"topic_id":topic}));
    assert_eq!(state["topics"][0]["fact_count"], 2);
    assert!(!state.to_string().contains("nieznana"), "{state}");
    // Saving and reopening keeps both.
    let dir = tempfile::tempdir().unwrap();
    crate::store::save_topics(dir.path(), &live.topics).unwrap();
    live.topics = crate::store::topics(dir.path()).unwrap();
    assert_eq!(readings(live.topic(&topic)), answered());
    // A restatement is no new reading, a second correction is.
    let fix = |text: &str, turn: u64, quote: &str| {
        json!([{"op":"add_fact","topic_id":topic,
        "replaces_entry_id":entries[0],"kind":"observation","text":text,"turn_id":turn,"quote":quote}])
    };
    live.board(fix("Założono w 1921 roku.", 3, "w 1921 roku"));
    assert_eq!(live.topic(&topic).related[0].superseded.len(), 1);
    live.board(fix("Założono w 1923 roku", 4, "1923"));
    let earlier = &live.topic(&topic).related[0].superseded;
    assert_eq!(
        earlier.iter().map(|h| h.text.as_str()).collect::<Vec<_>>(),
        ["Data nieznana", "Założono w 1921 roku."]
    );
}

#[test]
fn superseded_fact_retires_the_prospective_summary_unless_rewritten() {
    // The order of operations in one update does not matter.
    for first in [true, false] {
        let (mut live, topic, entries) = lecture();
        let mut ops = answers(&topic, &entries).to_vec();
        let summary = "W 1921 roku założyli drukarnię.";
        let update = json!({"op":"update_topic","topic_id":topic,"summary":summary});
        ops.insert(if first { 0 } else { 2 }, update);
        let reply = live.board(json!(ops));
        assert_eq!(statuses(&reply), ["ok"; 3], "{reply}");
        assert_eq!(live.topic(&topic).fields["summary"], summary);
        assert!(!reply.to_string().contains("removed"), "{reply}");
    }
    let (mut live, topic, entries) = lecture();
    let reply = live.board(json!(answers(&topic, &entries)));
    assert!(!live.topic(&topic).fields.contains_key("summary"));
    assert_eq!(reply["results"][0]["summary"], "removed");
    // An unrelated fact leaves the summary alone.
    let (mut live, topic, _) = lecture();
    live.fact(&topic, 3, "drukarnię", "Drukarnia");
    assert!(live.topic(&topic).fields.contains_key("summary"));
}

#[test]
fn superseded_summary_is_flagged_when_a_question_is_answered() {
    let (mut live, topic, _) = lecture();
    let reply = live.board(json!([{"op":"open_question","topic_id":topic,
        "text":"Co założyli?","intent":"object","turn_ids":[2]}]));
    let id = reply["results"][0]["question_id"].clone();
    let answer = json!({"op":"update_question","question_id":id,"state":"answered",
        "answer":"Drukarnię","answer_turn_id":3,"answer_quote":"Założyli drukarnię"});
    let mut other = Live::new(LECTURE);
    other.topics = live.topics.clone();
    let reply = live.board(json!([answer]));
    assert_eq!(reply["results"][0]["status"], "ok", "{reply}");
    assert_eq!(reply["results"][0]["summary"], "unchanged");
    let reply = other.board(json!([
        answer,
        {"op":"update_topic","topic_id":topic,"summary":"Założyli drukarnię."}
    ]));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    assert!(reply["results"][0]["summary"].is_null());
    assert_eq!(other.topic(&topic).fields["summary"], "Założyli drukarnię.");
}

#[test]
fn superseded_control_keeps_a_genuine_disagreement_current() {
    let (mut live, topic, entries) = lecture();
    live.board(json!(answers(&topic, &entries)));
    live.board(json!([{"op":"update_topic","topic_id":topic,"summary":"Drukarnia"}]));
    live.fact(&topic, 4, "1923", "Ben podaje rok 1923");
    let facts = readings(live.topic(&topic));
    assert_eq!(facts[0], answered()[0]);
    assert_eq!(facts[1], answered()[1]);
    assert_eq!(facts[2], json!([["Ben podaje rok 1923", 4, "1923"], []]));
    assert_eq!(live.topic(&topic).fields["summary"], "Drukarnia");
}

#[test]
fn superseded_readings_follow_split_merge_and_undo() {
    let (mut live, topic, entries) = lecture();
    let target =
        live.board(json!([{"op":"create_topic","title":"Historia"}]))["results"][0]["topic_id"]
            .as_str()
            .unwrap()
            .to_owned();
    // The answer arrives while the topics are merged.
    merge::combine(&mut live.topics, &topic, &target).unwrap();
    let moved = [0, 1].map(|i: usize| live.topic(&target).related[i].entry_id.clone());
    let reply = live.board(json!(answers(&target, &moved)));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    assert_eq!(readings(live.topic(&target)), answered());
    merge::undo(&mut live.topics, &live.rows).unwrap();
    assert!(live.topic(&target).related.is_empty());
    assert_eq!(readings(live.topic(&topic)), answered());
    assert_eq!(live.topic(&topic).related[0].entry_id, entries[0]);
    assert!(!live.topic(&topic).fields.contains_key("summary"));
    // Undo without an intervening answer restores the topic unchanged.
    live.board(json!([{"op":"update_topic","topic_id":topic,"summary":"Drukarnia"}]));
    let before = json!(live.topics.topics);
    merge::combine(&mut live.topics, &topic, &target).unwrap();
    assert_eq!(readings(live.topic(&target)), answered());
    merge::undo(&mut live.topics, &live.rows).unwrap();
    assert_eq!(readings(live.topic(&topic)), answered());
    assert_eq!(live.topic(&topic).fields["summary"], "Drukarnia");
    assert_eq!(
        json!(live.topics.topics)[0]["related"],
        before[0]["related"]
    );
    let reply = live.board(json!([{"op":"split_topic","source_topic_id":topic,
        "new_title":"Data","move_entry_ids":[entries[0]]}]));
    let split = reply["results"][0]["topic_id"].as_str().unwrap();
    assert_eq!(readings(live.topic(split)), json!([answered()[0]]));
    assert_eq!(readings(live.topic(&topic)), json!([answered()[1]]));
}

#[test]
fn superseded_reading_stands_again_without_the_later_evidence() {
    let (mut live, topic, entries) = lecture();
    live.board(json!(answers(&topic, &entries)));
    let mut muted = live
        .transcript
        .lines()
        .map(String::from)
        .collect::<Vec<_>>();
    muted[0] = "[17:28] Ja (muted) · Nie podano daty założenia".into();
    let mut rows = live.rows.clone();
    rows[2] = TranscriptTurn::new(3, "Założyli szkołę");
    muted[2] = "[17:51] Ada · Założyli szkołę".into();
    conversation::reconcile_turns(&mut live.topics, &muted.join("\n"), &rows);
    // The muted source of the first reading is gone for good.
    assert_eq!(
        readings(live.topic(&topic)),
        json!([[["Nie wiadomo, co założyli", 2, "Zaraz powiem"], []]])
    );
    assert_eq!(live.topic(&topic).related[0].entry_id, entries[1]);

    // The agent can also withdraw an answer after a caption correction.
    let (mut live, topic, entries) = lecture();
    live.board(json!(answers(&topic, &entries)));
    live.rows[2].edit_wording("Założyli szkołę".into());
    let retract = |entry: &str| {
        json!([{"op":"revise_source","topic_id":topic,"entry_id":entry,
        "turn_id":3,"quote":"szkołę","retract":true}])
    };
    let reply = live.board(retract(&entries[1]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    let facts = readings(live.topic(&topic));
    assert_eq!(facts[0], answered()[0]);
    assert_eq!(
        facts[1],
        json!([["Nie wiadomo, co założyli", 2, "Zaraz powiem"], []])
    );
}

#[test]
fn superseded_facts_leave_a_status_set_by_the_user() {
    let (mut live, topic, entries) = lecture();
    let action = crate::desktop::A::Cover(0);
    action.set_topic_status(&mut live.topics);
    let before = json!(live.topics);
    let reply = live.board(json!(answers(&topic, &entries)));
    assert_eq!(statuses(&reply), ["locked", "locked"], "{reply}");
    assert_eq!(json!(live.topics), before);
    // Reopened by the user, the topic takes the answer and stays open.
    crate::desktop::A::Reopen(0).set_topic_status(&mut live.topics);
    let status = json!(live.topic(&topic).status);
    let manual = live.topic(&topic).fields.get("manual").cloned();
    let reply = live.board(json!(answers(&topic, &entries)));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    assert_eq!(readings(live.topic(&topic)), answered());
    assert_eq!(json!(live.topic(&topic).status), status);
    assert_eq!(live.topic(&topic).fields.get("manual").cloned(), manual);
}

#[test]
fn superseded_reading_withdrawn_after_a_merge_moves_back_on_undo() {
    let (mut live, topic, entries) = lecture();
    let target = party(&mut live);
    // The destination already uses the next entry numbers.
    live.fact(&target, 4, "1923", "Ben podaje rok 1923");
    live.board(json!(answers(&topic, &entries)));
    merge::combine(&mut live.topics, &topic, &target).unwrap();
    let moved = live.topic(&target).related[1].entry_id.clone();
    assert_ne!(moved, entries[0]);
    live.rows[2].edit_wording("Założyli drukarnię".into());
    let reply = live.board(
        json!([{"op":"revise_source","topic_id":target,"entry_id":moved,
        "turn_id":3,"quote":"drukarnię","retract":true}]),
    );
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert_eq!(live.topic(&target).related[1].text, "Data nieznana");
    assert_eq!(live.topic(&target).related[1].entry_id, moved);
    merge::undo(&mut live.topics, &live.rows).unwrap();
    assert_eq!(
        readings(live.topic(&target)),
        json!([[["Ben podaje rok 1923", 4, "1923"], []]])
    );
    assert_eq!(
        readings(live.topic(&topic)),
        json!([[["Data nieznana", 1, "Nie podano daty"], []], answered()[1]])
    );
    assert_eq!(live.topic(&topic).related[0].entry_id, entries[0]);
    assert!(!live.topic(&topic).fields.contains_key("summary"));
}

/// Another topic to merge with.
fn party(live: &mut Live) -> String {
    let reply = live.board(json!([{"op":"create_topic","title":"Historia"}]));
    reply["results"][0]["topic_id"].as_str().unwrap().into()
}

#[test]
fn superseded_fact_in_an_older_batch_keeps_a_newer_summary() {
    let (mut live, topic, entries) = lecture();
    let base = live.rev("board_rev");
    let update = |field: &str, text: &str| {
        let mut op = json!({"op":"update_topic","topic_id":topic});
        op[field] = json!(text);
        json!([op])
    };
    live.board(update("summary", "Nowsze podsumowanie"));
    let late = json!({"base_rev":base,"ops":answers(&topic, &entries)});
    let reply = live.call(spec::BOARD, late);
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    assert_eq!(readings(live.topic(&topic)), answered());
    assert_eq!(live.topic(&topic).fields["summary"], "Nowsze podsumowanie");
    assert_eq!(reply["results"][0]["summary"], "unchanged");

    // A rename does not make the old summary any newer.
    let (mut live, topic, entries) = lecture();
    let base = live.rev("board_rev");
    live.board(update("title", "Drukarze"));
    let late = json!({"base_rev":base,"ops":answers(&topic, &entries)});
    let reply = live.call(spec::BOARD, late);
    assert_eq!(reply["results"][0]["summary"], "removed", "{reply}");
}

#[test]
fn superseded_histories_of_a_shared_fact_join_and_part_again() {
    let (mut live, topic, [entry, _]) = lecture();
    let target = party(&mut live);
    let other = live.fact(&target, 2, "Zaraz powiem", "Rok padnie później");
    let fact = |topic: &str, entry: &str, text: &str, turn: u64, quote: &str| {
        json!([{"op":"add_fact","topic_id":topic,"replaces_entry_id":entry,
            "kind":"observation","text":text,"turn_id":turn,"quote":quote}])
    };
    let text = "Założono w 1921 roku";
    live.board(fact(&topic, &entry, text, 3, "1921"));
    live.board(fact(&target, &other, text, 3, "w 1921 roku"));
    live.board(json!([{"op":"update_topic","topic_id":target,"summary":"Rok 1921"}]));
    let before = json!(live.topics.topics);
    merge::combine(&mut live.topics, &topic, &target).unwrap();
    let unknown = json!(["Data nieznana", 1, "Nie podano daty"]);
    let later = json!(["Rok padnie później", 2, "Zaraz powiem"]);
    assert_eq!(live.topic(&target).related.len(), 2);
    assert_eq!(
        readings(live.topic(&target))[0],
        json!([[text, 3, "w 1921 roku"], [unknown, later]])
    );
    // Undo alone restores both topics.
    let merged = live.topics.clone();
    merge::undo(&mut live.topics, &live.rows).unwrap();
    for (now, old) in live.topics.topics.iter().zip(before.as_array().unwrap()) {
        assert_eq!(json!(now.related), old["related"]);
        assert_eq!(json!(now.fields.get("summary")), old["summary"]);
    }
    // One correction replaces the only current copy and reaches both topics.
    live.topics = merged.clone();
    live.board(fact(&target, &other, "Założono w 1923 roku", 4, "1923"));
    assert_eq!(live.topic(&target).related.len(), 2);
    merge::undo(&mut live.topics, &live.rows).unwrap();
    let fixed = json!(["Założono w 1923 roku", 4, "1923"]);
    assert_eq!(
        readings(live.topic(&topic))[0],
        json!([fixed, [unknown, [text, 3, "1921"]]])
    );
    assert_eq!(live.topic(&topic).related[0].entry_id, entry);
    assert_eq!(
        readings(live.topic(&target)),
        json!([[fixed, [later, [text, 3, "w 1921 roku"]]]])
    );
    // Without the shared evidence each topic falls back to its own reading.
    live.topics = merged;
    live.rows[2].edit_wording("Założyli drukarnię".into());
    let reply = live.board(
        json!([{"op":"revise_source","topic_id":target,"entry_id":other,
        "turn_id":3,"quote":"drukarnię","retract":true}]),
    );
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    merge::undo(&mut live.topics, &live.rows).unwrap();
    assert_eq!(readings(live.topic(&topic))[0], json!([unknown, []]));
    assert_eq!(readings(live.topic(&target)), json!([[later, []]]));
}

#[test]
fn superseded_undo_does_not_revive_a_reading_edited_away_by_the_user() {
    // The edited reading can be the older or the newer one, and can belong to
    // the topic that moves or to the one that stays.
    for edited in [0, 1] {
        for moved in [0, 1] {
            for by_user in [true, false] {
                let (mut live, first, [entry, _]) = lecture();
                let second = party(&mut live);
                let other = live.fact(&second, 2, "Zaraz powiem", "Rok padnie później");
                let topics = [first, second];
                for (topic, entry) in topics.iter().zip([&entry, &other]) {
                    live.board(json!([{"op":"add_fact","topic_id":topic,"replaces_entry_id":entry,
                        "kind":"observation","text":"Założono w 1921 roku","turn_id":3,"quote":"1921"}]));
                }
                let (from, to) = (&topics[moved], &topics[1 - moved]);
                merge::combine(&mut live.topics, from, to).unwrap();
                if by_user {
                    live.rows[edited].edit_wording("Inne słowa".into());
                } else {
                    // Astra reviews its own correction, so the reading stays.
                    live.rows[edited].display_text = "Inne słowa".into();
                }
                let quote = ["Nie podano daty", "Zaraz powiem"][edited];
                live.transcript = live.transcript.replace(quote, "Inne słowa");
                live.rows[2].edit_wording("Założyli drukarnię".into());
                let entry = live.topic(to).related.iter().find(|h| h.turn_id == 3);
                let entry = entry.unwrap().entry_id.clone();
                let reply = live
                    .board(json!([{"op":"revise_source","topic_id":to,"entry_id":entry,
                    "turn_id":3,"quote":"drukarnię","retract":true}]));
                assert_eq!(statuses(&reply), ["ok"], "{reply}");
                merge::undo(&mut live.topics, &live.rows).unwrap();
                let check = |live: &Live| {
                    for (i, text) in ["Data nieznana", "Rok padnie później"].iter().enumerate() {
                        let rows = &live.topic(&topics[i]).related;
                        assert_eq!(
                            rows.iter().any(|h| h.text == *text),
                            i != edited || !by_user,
                            "{edited} {moved} {by_user} {i}"
                        );
                        assert!(rows.iter().all(|h| h.turn_id != 3));
                    }
                };
                check(&live);
                conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
                check(&live);
            }
        }
    }
}

#[test]
fn superseded_reading_of_the_same_caption_survives_a_retraction() {
    for (edited, stands) in [
        ("Nie podano daty, chyba", true),
        ("Podano adres, chyba", false),
    ] {
        let mut live = Live::new("[00:01] Ada · Nie podano daty, a jednak 1921");
        let topic = party(&mut live);
        let entry = live.fact(&topic, 1, "Nie podano daty", "Data nieznana");
        live.board(
            json!([{"op":"add_fact","topic_id":topic,"replaces_entry_id":entry,
            "kind":"observation","text":"Rok 1921","turn_id":1,"quote":"1921"}]),
        );
        live.rows[0].edit_wording(edited.into());
        let reply = live.board(
            json!([{"op":"revise_source","topic_id":topic,"entry_id":entry,
            "turn_id":1,"quote":"chyba","retract":true}]),
        );
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        let expected = if stands {
            json!([[["Data nieznana", 1, "Nie podano daty"], []]])
        } else {
            json!([])
        };
        assert_eq!(readings(live.topic(&topic)), expected);
    }
}

#[test]
fn superseded_reading_edited_away_by_the_user_does_not_return() {
    // The later evidence can be retracted, or its caption muted.
    for retract in [true, false] {
        // An even earlier reading still stands, or there is none.
        for older in [true, false] {
            let mut live = Live::new(
                "[00:01] Ada · Chyba przed wojną\n[00:02] Ada · Nie podano daty\n[00:03] Ada · Było to w 1921 roku",
            );
            let topic = party(&mut live);
            let replace = |entry: &str, text: &str, turn: u64, quote: &str| {
                json!([{"op":"add_fact","topic_id":topic,"replaces_entry_id":entry,
                    "kind":"observation","text":text,"turn_id":turn,"quote":quote}])
            };
            let entry = if older {
                let entry = live.fact(&topic, 1, "przed wojną", "Przed wojną");
                live.board(replace(&entry, "Data nieznana", 2, "Nie podano daty"));
                entry
            } else {
                live.fact(&topic, 2, "Nie podano daty", "Data nieznana")
            };
            live.board(replace(&entry, "Rok 1921", 3, "1921"));
            live.rows[1].edit_wording("Podano rok 1910".into());
            live.transcript = live
                .transcript
                .replace("Nie podano daty", "Podano rok 1910");
            conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
            // The edit alone changes neither the current fact nor its history.
            assert_eq!(live.topic(&topic).related[0].text, "Rok 1921");
            assert_eq!(
                live.topic(&topic).related[0].superseded.len(),
                1 + usize::from(older)
            );
            if retract {
                live.rows[2].edit_wording("Było to dawno".into());
                let reply = live.board(
                    json!([{"op":"revise_source","topic_id":topic,"entry_id":entry,
                    "turn_id":3,"quote":"dawno","retract":true}]),
                );
                assert_eq!(statuses(&reply), ["ok"], "{reply}");
            } else {
                let text = live.transcript.lines().take(2).collect::<Vec<_>>();
                let text = text.join("\n");
                conversation::reconcile_turns(&mut live.topics, &text, &live.rows[..2]);
            }
            let expected = if older {
                json!([[["Przed wojną", 1, "przed wojną"], []]])
            } else {
                json!([])
            };
            assert_eq!(readings(live.topic(&topic)), expected, "{retract} {older}");
        }
    }
}

#[test]
fn superseded_fact_can_be_named_and_replaced_in_one_update() {
    let mut live = Live::new(LECTURE);
    let topic = party(&mut live);
    live.board(json!([{"op":"update_topic","topic_id":topic,"summary":"Data padnie później"}]));
    let ops = json!([
        {"op":"add_fact","topic_id":topic,"kind":"observation","text":"Data nieznana",
            "turn_id":1,"quote":"Nie podano daty","replaces_entry_id":null,"ref":"new-1"},
        {"op":"add_fact","topic_id":topic,"kind":"observation","text":"Założono w 1921 roku",
            "turn_id":3,"quote":"1921","replaces_entry_id":"new-1","ref":null}
    ]);
    let reply = live.board(ops);
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    assert_eq!(
        reply["results"][0]["entry_id"],
        reply["results"][1]["entry_id"]
    );
    assert_eq!(readings(live.topic(&topic)), json!([answered()[0]]));
    // The older summary retires even though the first reading is new as well.
    assert!(!live.topic(&topic).fields.contains_key("summary"));
    let schema = spec::update().to_string();
    let fact = schema.split(r#""enum":["add_fact"]"#).nth(1).unwrap();
    assert!(
        fact.split(r#""additionalProperties""#)
            .next()
            .unwrap()
            .contains(r#""ref""#)
    );
}

#[test]
fn superseded_reading_differs_by_sign_unit_or_symbol() {
    for (old, new, kept) in [
        ("Temperatura −5°C", "Temperatura +5°C", true),
        ("Moc 5 mW", "Moc 5 MW", true),
        ("Poziom < 5", "Poziom > 5", true),
        ("Moc 5 MW", "Moc  5 MW.", false),
    ] {
        let (mut live, topic, _) = lecture();
        let entry = live.fact(&topic, 3, "1921", old);
        let reply = live.board(
            json!([{"op":"add_fact","topic_id":topic,"replaces_entry_id":entry,
            "kind":"observation","text":new,"turn_id":4,"quote":"1923"}]),
        );
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        let fact = live.topic(&topic).related.last().unwrap();
        assert_eq!(fact.superseded.len(), usize::from(kept), "{new}");
        assert_eq!(live.topic(&topic).fields.contains_key("summary"), !kept);
    }
}

fn reopen(live: &mut Live) {
    let dir = tempfile::tempdir().unwrap();
    crate::store::save_topics(dir.path(), &live.topics).unwrap();
    live.topics = crate::store::topics(dir.path()).unwrap();
}

/// Two merges in a row. The shared fact is in every topic, the other fact
/// only in the first.
fn chain() -> (Live, [String; 3], [String; 2]) {
    let mut live = Live::new(LECTURE);
    let reply = live.board(json!(
        ["A", "B", "C"].map(|title| json!({"op":"create_topic","title":title,"summary":title}))
    ));
    let ids =
        [0, 1, 2].map(|i: usize| reply["results"][i]["topic_id"].as_str().unwrap().to_owned());
    live.fact(&ids[0], 1, "Nie podano daty", "Data nieznana");
    for id in &ids {
        live.fact(id, 3, "1921", "Założono w 1921 roku");
    }
    live.fact(&ids[1], 4, "1923", "Ben podaje rok 1923");
    live.fact(&ids[2], 3, "drukarnię", "Założyli drukarnię");
    merge::combine(&mut live.topics, &ids[0], &ids[1]).unwrap();
    merge::combine(&mut live.topics, &ids[1], &ids[2]).unwrap();
    let entry = |text: &str| {
        let facts = &live.topic(&ids[2]).related;
        assert_eq!(facts.iter().filter(|h| h.text == text).count(), 1);
        let fact = facts.iter().find(|h| h.text == text).unwrap();
        fact.entry_id.clone()
    };
    let entries = [entry("Założono w 1921 roku"), entry("Data nieznana")];
    (live, ids, entries)
}

fn texts(live: &Live, id: &str) -> Vec<String> {
    let facts = &live.topic(id).related;
    facts.iter().map(|h| h.text.clone()).collect()
}

#[test]
fn superseded_undo_leaves_split_facts_in_the_new_topic() {
    let (mut live, ids, entries) = chain();
    let reply = live.board(json!([{"op":"split_topic","source_topic_id":ids[2],
        "new_title":"Daty","move_entry_ids":entries}]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    let split = reply["results"][0]["topic_id"].as_str().unwrap().to_owned();
    for _ in 0..2 {
        reopen(&mut live);
        merge::undo(&mut live.topics, &live.rows).unwrap();
    }
    reopen(&mut live);
    assert!(texts(&live, &ids[0]).is_empty());
    assert_eq!(texts(&live, &ids[1]), ["Ben podaje rok 1923"]);
    assert_eq!(texts(&live, &ids[2]), ["Założyli drukarnię"]);
    let mut moved = texts(&live, &split);
    moved.sort();
    assert_eq!(moved, ["Data nieznana", "Założono w 1921 roku"]);
}

#[test]
fn superseded_undo_does_not_bring_back_withdrawn_facts() {
    let (mut live, ids, entries) = chain();
    live.rows[0].edit_wording("Podano adres".into());
    live.rows[2].edit_wording("Założyli drukarnię".into());
    let retract = |entry: &str, turn: u64, quote: &str| {
        json!({"op":"revise_source","topic_id":ids[2],"entry_id":entry,
        "turn_id":turn,"quote":quote,"retract":true})
    };
    let reply = live.board(json!([
        retract(&entries[0], 3, "drukarnię"),
        retract(&entries[1], 1, "adres")
    ]));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    for _ in 0..2 {
        reopen(&mut live);
        merge::undo(&mut live.topics, &live.rows).unwrap();
    }
    assert!(texts(&live, &ids[0]).is_empty());
    assert!(!live.topic(&ids[0]).fields.contains_key("summary"));
    assert_eq!(texts(&live, &ids[1]), ["Ben podaje rok 1923"]);
    assert_eq!(texts(&live, &ids[2]), ["Założyli drukarnię"]);

    // Control: undo alone returns every fact and summary.
    let (mut live, ids, _) = chain();
    for _ in 0..2 {
        reopen(&mut live);
        merge::undo(&mut live.topics, &live.rows).unwrap();
    }
    let date = "Założono w 1921 roku";
    assert_eq!(texts(&live, &ids[0]), ["Data nieznana", date]);
    assert_eq!(texts(&live, &ids[1]), [date, "Ben podaje rok 1923"]);
    assert_eq!(texts(&live, &ids[2]), [date, "Założyli drukarnię"]);
    assert_eq!(live.topic(&ids[0]).fields["summary"], "A");
}

#[test]
fn superseded_fact_ref_follows_its_own_fact_through_a_merge() {
    let start = || {
        let mut live = Live::new(LECTURE);
        let (a, b) = (party(&mut live), {
            let reply = live.board(json!([{"op":"create_topic","title":"Druk"}]));
            reply["results"][0]["topic_id"].as_str().unwrap().to_owned()
        });
        let other = live.fact(&b, 1, "podano daty", "Ada pyta o datę");
        (live, a, b, other)
    };
    let add = |topic: &str| {
        json!({"op":"add_fact","topic_id":topic,"kind":"observation","text":"Data nieznana",
            "turn_id":1,"quote":"Nie podano daty","ref":"new-1"})
    };
    let replace = |topic: &str| {
        json!({"op":"add_fact","topic_id":topic,"kind":"observation","text":"Założono w 1921 roku",
            "turn_id":3,"quote":"1921","replaces_entry_id":"new-1"})
    };
    let unrelated = json!([["Ada pyta o datę", 1, "podano daty"], []]);
    // The merged topic can be addressed by either ID.
    for old in [true, false] {
        let (mut live, a, b, other) = start();
        let reply = live.board(json!([
            add(&a),
            {"op":"merge_topics","source_topic_ids":[a],"target_topic_id":b},
            replace(if old { &a } else { &b })
        ]));
        assert_eq!(statuses(&reply), ["ok"; 3], "{reply}");
        assert_eq!(reply["results"][0]["entry_id"], other.as_str());
        assert_eq!(readings(live.topic(&b)), json!([unrelated, answered()[0]]));
    }
    // The same number in another topic is a different fact.
    let (mut live, a, b, _) = start();
    let reply = live.board(json!([add(&a), replace(&b)]));
    assert_eq!(statuses(&reply), ["ok", "invalid"], "{reply}");
    assert_eq!(reply["results"][1]["code"], "moved_ref");
    assert_eq!(readings(live.topic(&b)), json!([unrelated]));
    // A split takes the fact away from the topic it was named in.
    let (mut live, _, b, _) = start();
    let reply = live.board(json!([
        add(&b),
        {"op":"split_topic","source_topic_id":b,"new_title":"Daty","move_entry_ids":["new-1"]},
        replace(&b)
    ]));
    assert_eq!(statuses(&reply), ["ok", "ok", "invalid"], "{reply}");
    assert_eq!(readings(live.topic(&b)), json!([unrelated]));
}

#[test]
fn superseded_summary_retires_despite_an_ignored_field() {
    let (mut live, topic, entries) = lecture();
    let mut ops = answers(&topic, &entries);
    for op in &mut ops {
        op["summary"] = json!("W 1921 roku założyli drukarnię.");
    }
    let reply = live.board(json!(ops));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    assert!(!live.topic(&topic).fields.contains_key("summary"));
    assert_eq!(reply["results"][0]["summary"], "removed");
}

/// Two entries that arrived at one statement from different readings.
fn converged() -> (Live, String, [String; 2]) {
    let (mut live, topic, entries) = lecture();
    let same = entries.clone().map(|entry| {
        json!({"op":"add_fact","topic_id":topic,"replaces_entry_id":entry,"kind":"observation",
            "text":"Założyli drukarnię w 1921 roku","turn_id":3,"quote":"drukarnię w 1921"})
    });
    let reply = live.board(json!(same));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    // Each receipt names the entry it replaced.
    for (row, entry) in [0, 1].into_iter().zip(&entries) {
        assert_eq!(reply["results"][row]["entry_id"], entry.as_str());
    }
    (live, topic, entries)
}

#[test]
fn superseded_histories_of_converging_entries_survive_a_round_trip() {
    let (mut live, topic, entries) = converged();
    live.topics.topics[0].related[0].owner = "Ada".into();
    let before = json!(live.topic(&topic).related);
    let target = party(&mut live);
    merge::combine(&mut live.topics, &topic, &target).unwrap();
    assert_eq!(live.topic(&target).related.len(), 2);
    reopen(&mut live);
    merge::undo(&mut live.topics, &live.rows).unwrap();
    assert_eq!(json!(live.topic(&topic).related), before);
    assert_eq!(live.topic(&topic).related[1].entry_id, entries[1]);
    assert_eq!(before[0]["superseded"][0]["text"], "Data nieznana");
    assert_eq!(
        before[1]["superseded"][0]["text"],
        "Nie wiadomo, co założyli"
    );
    assert!(live.topic(&target).related.is_empty());
}

#[test]
fn superseded_fact_ref_names_the_entry_that_was_replaced() {
    let (mut live, topic, _) = lecture();
    let target = party(&mut live);
    let text = "Założono w 1921 roku";
    let first = live.fact(&target, 3, "1921", text);
    merge::combine(&mut live.topics, &topic, &target).unwrap();
    let second = live.topic(&target).related[1].entry_id.clone();
    let replace = |entry: &str, text: &str, turn: u64, quote: &str, name: Value| {
        json!({"op":"add_fact","topic_id":target,"replaces_entry_id":entry,"kind":"observation",
            "text":text,"turn_id":turn,"quote":quote,"ref":name})
    };
    let reply = live.board(json!([
        replace(&second, text, 3, "1921", json!("new-1")),
        replace("new-1", "Założono w 1923 roku", 4, "1923", Value::Null)
    ]));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    for row in [0, 1] {
        assert_eq!(reply["results"][row]["entry_id"], second.as_str());
    }
    let facts = &live.topic(&target).related;
    assert_eq!((&facts[0].entry_id, facts[0].text.as_str()), (&first, text));
    assert!(facts[0].superseded.is_empty());
    assert_eq!(facts[1].text, "Założono w 1923 roku");
    assert_eq!(facts[1].superseded.len(), 2);
}

/// The journal format of 0.14.0 after merging A into B, written by hand. Both
/// held "Opened in 1921", and A also held "No date yet".
pub(in crate::desktop) const LEGACY_MERGE: &str = r#"{"goal":"","topics":[
  {"title":"B","status":"open","related":[
    {"entry_id":"e3-0","kind":"observation","text":"Opened in 1921","turn_id":3,"quote":"1921"},
    {"entry_id":"e4-1","kind":"observation","text":"Ben read 1923","turn_id":4,"quote":"1923"},
    {"entry_id":"e1-2","kind":"observation","text":"No date yet","turn_id":1,"quote":"Nie podano daty"}],
   "id":"b","automatic_title":true,"next_entry":3,"timeline":[
    {"turn_id":1,"index":0,"quote":"Nie podano daty"},{"turn_id":3,"index":2,"quote":"1921"},
    {"turn_id":4,"index":3,"quote":"1923"}]}],
 "memory":{"merges":[{"from":"a","to":"b","source":{"title":"A","status":"open","related":[
    {"entry_id":"e1-0","kind":"observation","text":"No date yet","turn_id":1,"quote":"Nie podano daty"},
    {"entry_id":"e3-1","kind":"observation","text":"Opened in 1921","turn_id":3,"quote":"w 1921 roku"}],
    "id":"a","automatic_title":true,"next_entry":2,"summary":"Opening"},
   "pos":0,"facts":[[0,"e1-2"]],"questions":[],"evidence":[],"linked":[],"completed":[],"pins":[],
   "adopted":[],"reopened":false,"status":"open","progress":null}],"merge_offer":null}}"#;

fn legacy() -> Live {
    let mut live = Live::new(LECTURE);
    live.topics = serde_json::from_str(LEGACY_MERGE).unwrap();
    merge::link_shared(&mut live.topics);
    live
}

/// Undo after saving and opening the meeting once more.
fn undo_reopened(live: &mut Live) {
    reopen(live);
    merge::link_shared(&mut live.topics);
    merge::undo(&mut live.topics, &live.rows).unwrap();
}

fn split_off(live: &mut Live, entry: &str) -> String {
    let reply = live.board(json!([{"op":"split_topic","source_topic_id":"b",
        "new_title":"C","move_entry_ids":[entry]}]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    reply["results"][0]["topic_id"].as_str().unwrap().into()
}

#[test]
fn superseded_undo_follows_a_shared_fact_in_an_older_journal() {
    // Plain Undo gives each topic its own copy.
    let mut live = legacy();
    undo_reopened(&mut live);
    assert_eq!(texts(&live, "a"), ["No date yet", "Opened in 1921"]);
    assert_eq!(live.topic("a").related[1].quote, "w 1921 roku");
    assert_eq!(live.topic("a").fields["summary"], "Opening");
    assert_eq!(texts(&live, "b"), ["Opened in 1921", "Ben read 1923"]);
    // A correction reaches both topics, each with its own source.
    let mut live = legacy();
    live.board(
        json!([{"op":"add_fact","topic_id":"b","replaces_entry_id":"e3-0",
        "kind":"observation","text":"Opened in 1923","turn_id":4,"quote":"1923 roku"}]),
    );
    undo_reopened(&mut live);
    assert_eq!(texts(&live, "a"), ["No date yet", "Opened in 1923"]);
    for (id, at, quote) in [("a", 1, "w 1921 roku"), ("b", 0, "1921")] {
        let earlier = &live.topic(id).related[at].superseded;
        assert_eq!((earlier.len(), earlier[0].quote.as_str()), (1, quote));
    }
    // A split or a withdrawal takes the fact from both.
    let mut live = legacy();
    let split = split_off(&mut live, "e3-0");
    undo_reopened(&mut live);
    assert_eq!(texts(&live, "a"), ["No date yet"]);
    assert_eq!(texts(&live, "b"), ["Ben read 1923"]);
    assert_eq!(texts(&live, &split), ["Opened in 1921"]);
    let mut live = legacy();
    live.rows[2].edit_wording("Założyli drukarnię".into());
    let reply = live.board(
        json!([{"op":"revise_source","topic_id":"b","entry_id":"e3-0",
        "turn_id":3,"quote":"drukarnię","retract":true}]),
    );
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    undo_reopened(&mut live);
    assert_eq!(texts(&live, "a"), ["No date yet"]);
}

#[test]
fn superseded_undo_of_an_older_merge_ignores_unrelated_matches() {
    let restate = |topic: &str| {
        json!([{"op":"add_fact","topic_id":topic,"replaces_entry_id":"e3-0","kind":"observation",
            "text":"Opened in 1921","turn_id":4,"quote":"1923 roku"}])
    };
    // D holds the same statement on its own. The destination repeats it later.
    let mut live = legacy();
    let other = party(&mut live);
    live.fact(&other, 3, "1921", "Opened in 1921");
    live.board(restate("b"));
    assert_eq!(live.topic("b").related[0].turn_id, 4);
    undo_reopened(&mut live);
    assert_eq!(texts(&live, "a"), ["No date yet", "Opened in 1921"]);
    assert_eq!(texts(&live, "b"), ["Opened in 1921", "Ben read 1923"]);
    assert_eq!(texts(&live, &other), ["Opened in 1921"]);
    // The fact was split off and repeated later in its new topic.
    let mut live = legacy();
    let split = split_off(&mut live, "e3-0");
    live.board(restate(&split));
    assert_eq!(live.topic(&split).related[0].turn_id, 4);
    undo_reopened(&mut live);
    assert_eq!(texts(&live, "a"), ["No date yet"]);
    assert_eq!(texts(&live, &split), ["Opened in 1921"]);
    // Split by the older version, its origin is unknown. Keep the saved copy.
    let mut live = legacy();
    let split = split_off(&mut live, "e3-0");
    let merge = live.topics.memory["merges"][0].as_object_mut().unwrap();
    merge.remove("shared");
    undo_reopened(&mut live);
    assert_eq!(texts(&live, "a"), ["No date yet", "Opened in 1921"]);
    assert_eq!(texts(&live, &split), ["Opened in 1921"]);
}

#[test]
fn superseded_undo_follows_a_shared_fact_through_older_chained_merges() {
    let (mut live, ids, [entry, _]) = chain();
    for merge in live.topics.memory["merges"].as_array_mut().unwrap() {
        merge.as_object_mut().unwrap().remove("shared");
    }
    merge::link_shared(&mut live.topics);
    let split = live.board(json!([{"op":"split_topic","source_topic_id":ids[2],
        "new_title":"D","move_entry_ids":[entry]}]));
    assert_eq!(statuses(&split), ["ok"], "{split}");
    for _ in 0..2 {
        undo_reopened(&mut live);
    }
    assert_eq!(texts(&live, &ids[0]), ["Data nieznana"]);
    assert_eq!(texts(&live, &ids[1]), ["Ben podaje rok 1923"]);
    assert_eq!(texts(&live, &ids[2]), ["Założyli drukarnię"]);
}

#[test]
fn superseded_histories_stay_apart_when_the_destination_holds_one_copy() {
    let date = json!(["Data nieznana", 1, "Nie podano daty"]);
    let object = json!(["Nie wiadomo, co założyli", 2, "Zaraz powiem"]);
    let same = json!(["Założyli drukarnię w 1921 roku", 3, "drukarnię w 1921"]);
    let fixed = json!(["Założono w 1923 roku", 4, "1923"]);
    for chained in [false, true] {
        let start = || {
            let (mut live, topic, _) = converged();
            let target = party(&mut live);
            live.fact(
                &target,
                3,
                "drukarnię w 1921",
                "Założyli drukarnię w 1921 roku",
            );
            merge::combine(&mut live.topics, &topic, &target).unwrap();
            let mut last = target.clone();
            if chained {
                let reply = live.board(json!([{"op":"create_topic","title":"Druk"}]));
                last = reply["results"][0]["topic_id"].as_str().unwrap().into();
                merge::combine(&mut live.topics, &target, &last).unwrap();
            }
            assert_eq!(
                readings(live.topic(&last)),
                json!([[same, [date]], [same, [object]]])
            );
            let ids = [0, 1].map(|i: usize| live.topic(&last).related[i].entry_id.clone());
            (live, topic, target, last, ids)
        };
        let undo_all = |live: &mut Live| {
            for _ in 0..1 + usize::from(chained) {
                undo_reopened(live);
            }
        };
        // A correction of the shared copy reaches its own pair only.
        let (mut live, topic, target, last, ids) = start();
        let reply = live.board(json!([{"op":"add_fact","topic_id":last,
            "replaces_entry_id":ids[0],"kind":"observation","text":"Założono w 1923 roku",
            "turn_id":4,"quote":"1923"}]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        undo_all(&mut live);
        assert_eq!(
            readings(live.topic(&topic)),
            json!([[fixed, [date, same]], [same, [object]]])
        );
        assert_eq!(readings(live.topic(&target)), json!([[fixed, [same]]]));
        // After a withdrawal each entry falls back to its own reading.
        let (mut live, topic, target, last, ids) = start();
        live.rows[2].edit_wording("Założyli drukarnię".into());
        let reply = live.board(json!(
            ids.map(|entry| json!({"op":"revise_source",
            "topic_id":last,"entry_id":entry,"turn_id":3,"quote":"Założyli","retract":true}))
        ));
        assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
        undo_all(&mut live);
        assert_eq!(
            readings(live.topic(&topic)),
            json!([[date, []], [object, []]])
        );
        assert!(live.topic(&target).related.is_empty());
    }
}

/// Older versions kept no earlier readings and no shared facts.
fn downgrade(live: &mut Live) {
    for fact in live.topics.topics.iter_mut().flat_map(|t| &mut t.related) {
        fact.superseded.clear();
    }
    for merge in live.topics.memory["merges"].as_array_mut().unwrap() {
        let merge = merge.as_object_mut().unwrap();
        merge.remove("shared");
        merge.remove("traced");
        let rows = merge["source"].get_mut("timeline");
        for row in rows.and_then(Value::as_array_mut).into_iter().flatten() {
            row.as_object_mut().unwrap().remove("merged_from");
        }
    }
    for topic in &mut live.topics.topics {
        let rows = topic.fields.get_mut("timeline");
        for row in rows.and_then(Value::as_array_mut).into_iter().flatten() {
            row.as_object_mut().unwrap().remove("merged_from");
        }
    }
}

#[test]
fn superseded_undo_of_an_older_merge_ignores_entries_recorded_later() {
    let text = "Opened in 1921";
    let corrected = "Opened in 1923";
    // A and B hold the same fact. After the merge B is corrected, then C
    // brings the old statement along.
    let mut live = Live::new(LECTURE);
    let reply = live.board(json!(
        ["A", "B", "C"].map(|title| json!({"op":"create_topic","title":title}))
    ));
    let ids =
        [0, 1, 2].map(|i: usize| reply["results"][i]["topic_id"].as_str().unwrap().to_owned());
    let [_, entry, _] = [0, 1, 2].map(|i: usize| live.fact(&ids[i], 3, "1921", text));
    merge::combine(&mut live.topics, &ids[0], &ids[1]).unwrap();
    live.board(
        json!([{"op":"add_fact","topic_id":ids[1],"replaces_entry_id":entry,
        "kind":"observation","text":corrected,"turn_id":4,"quote":"1923"}]),
    );
    merge::combine(&mut live.topics, &ids[2], &ids[1]).unwrap();
    downgrade(&mut live);
    assert_eq!(texts(&live, &ids[1]), [corrected, text]);
    merge::link_shared(&mut live.topics);
    for _ in 0..2 {
        undo_reopened(&mut live);
    }
    assert_eq!(texts(&live, &ids[0]), [text]);
    assert_eq!(texts(&live, &ids[1]), [corrected]);
    assert_eq!(texts(&live, &ids[2]), [text]);

    // The same with a statement that B itself recorded after the merge.
    let mut live = Live::new(LECTURE);
    live.topics = serde_json::from_str(LEGACY_MERGE).unwrap();
    let facts = &mut live.topics.topics[0].related;
    let mut later = facts[0].clone();
    later.entry_id = "e3-3".into();
    facts[0].text = corrected.into();
    facts.push(later);
    merge::link_shared(&mut live.topics);
    let split = split_off(&mut live, "e3-3");
    undo_reopened(&mut live);
    assert_eq!(texts(&live, "a"), ["No date yet", text]);
    assert_eq!(texts(&live, "b"), [corrected, "Ben read 1923"]);
    assert_eq!(texts(&live, &split), [text]);
}

#[test]
fn superseded_undo_follows_entries_that_an_older_merge_folded() {
    let text = "Założyli drukarnię w 1921 roku";
    let start = || {
        let (mut live, topic, entries) = converged();
        live.topics.topics[0].related[1].quote = "1921 roku".into();
        for fact in &mut live.topics.topics[0].related {
            fact.superseded.clear();
        }
        let before = json!(live.topic(&topic).related);
        let target = party(&mut live);
        live.fact(&target, 4, "1923", "Ben podaje rok 1923");
        merge::combine(&mut live.topics, &topic, &target).unwrap();
        // The older merge kept one copy and recorded only the first entry.
        let at = live.topics.topics.len() - 1;
        live.topics.topics[at].related.truncate(2);
        let merge = &mut live.topics.memory["merges"][0];
        merge["facts"].as_array_mut().unwrap().truncate(1);
        downgrade(&mut live);
        merge::link_shared(&mut live.topics);
        let copy = live.topic(&target).related[1].entry_id.clone();
        assert_eq!(texts(&live, &target), ["Ben podaje rok 1923", text]);
        (live, topic, target, copy, before, entries)
    };
    // Plain Undo returns both entries with their own evidence.
    let (mut live, topic, target, _, before, _) = start();
    undo_reopened(&mut live);
    assert_eq!(json!(live.topic(&topic).related), before);
    assert_eq!(texts(&live, &target), ["Ben podaje rok 1923"]);

    // A split takes the copy from both.
    let (mut live, topic, target, copy, ..) = start();
    let reply = live.board(json!([{"op":"split_topic","source_topic_id":target,
        "new_title":"Druk","move_entry_ids":[copy]}]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    let split = reply["results"][0]["topic_id"].as_str().unwrap().to_owned();
    undo_reopened(&mut live);
    assert!(texts(&live, &topic).is_empty());
    assert_eq!(texts(&live, &target), ["Ben podaje rok 1923"]);
    assert_eq!(texts(&live, &split), [text]);

    // A correction reaches both, each with its own evidence.
    let (mut live, topic, target, copy, _, entries) = start();
    let reply = live.board(json!([{"op":"add_fact","topic_id":target,
        "replaces_entry_id":copy,"kind":"observation","text":"Założono w 1922 roku",
        "turn_id":4,"quote":"1923 roku"}]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    undo_reopened(&mut live);
    let fixed = json!(["Założono w 1922 roku", 4, "1923 roku"]);
    assert_eq!(
        readings(live.topic(&topic)),
        json!([
            [fixed, [[text, 3, "drukarnię w 1921"]]],
            [fixed, [[text, 3, "1921 roku"]]]
        ])
    );
    let facts = &live.topic(&topic).related;
    assert_eq!(
        [&facts[0].entry_id, &facts[1].entry_id],
        [&entries[0], &entries[1]]
    );
    assert_eq!(texts(&live, &target), ["Ben podaje rok 1923"]);
}

/// Four captions that correct one number.
fn numbers() -> (Live, [String; 2]) {
    let mut live = Live::new(
        "[00:01] Ada · Dziesięć pomp\n[00:02] Ada · Dwadzieścia pomp\n\
[00:03] Ada · Trzydzieści pomp\n[00:04] Ada · Czterdzieści pomp",
    );
    let reply = live.board(json!(
        ["A", "C"].map(|title| json!({"op":"create_topic","title":title}))
    ));
    let ids = [0, 1].map(|i: usize| reply["results"][i]["topic_id"].as_str().unwrap().to_owned());
    (live, ids)
}

/// Record one fact that changes at each of the given captions.
fn count(live: &mut Live, topic: &str, turns: &[u64]) -> String {
    let mut entry = Value::Null;
    for turn in turns {
        let (text, quote) = [
            ("10 pomp", "Dziesięć"),
            ("20 pomp", "Dwadzieścia"),
            ("30 pomp", "Trzydzieści"),
            ("40 pomp", "Czterdzieści"),
        ][*turn as usize - 1];
        let reply = live.board(
            json!([{"op":"add_fact","topic_id":topic,"kind":"observation",
            "text":text,"turn_id":turn,"quote":quote,"replaces_entry_id":entry}]),
        );
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        entry = reply["results"][0]["entry_id"].clone();
    }
    entry.as_str().unwrap().into()
}

fn earlier(live: &Live, topic: &str) -> Vec<u64> {
    let fact = &live.topic(topic).related[0];
    fact.superseded.iter().map(|h| h.turn_id).collect()
}

#[test]
fn superseded_readings_keep_their_order_after_a_split_and_a_merge() {
    for cited in [true, false] {
        let (mut live, [a, c]) = numbers();
        let entry = count(&mut live, &a, &[1, 2, 3]);
        live.fact(&a, 1, "pomp", "Mowa o pompach");
        let reply = live.board(json!([{"op":"split_topic","source_topic_id":a,
            "new_title":"B","move_entry_ids":[entry]}]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        let b = reply["results"][0]["topic_id"].as_str().unwrap().to_owned();
        let fields = &live.topic(&b).fields;
        let turns = fields["timeline"].as_array().unwrap().iter();
        assert_eq!(turns.map(|v| &v["turn_id"]).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(fields["evidence"]["turn_id"], 3);
        if !cited {
            // A saved topic can lack some of its citations.
            let at = live.topics.topics.iter().position(|t| t.title == "B");
            let fields = &mut live.topics.topics[at.unwrap()].fields;
            let rows = fields.get_mut("timeline").unwrap().as_array_mut().unwrap();
            rows.retain(|v| v["turn_id"] == 3);
        }
        count(&mut live, &c, &[1, 3]);
        merge::combine(&mut live.topics, &c, &b).unwrap();
        assert_eq!(earlier(&live, &b), [1, 2]);
        undo_reopened(&mut live);
        assert_eq!(earlier(&live, &b), [1, 2]);
        assert_eq!(earlier(&live, &c), [1]);
        // Without the last statement the one before it stands again.
        live.rows[2].edit_wording("Nie wiem".into());
        let entry = live.topic(&b).related[0].entry_id.clone();
        let reply = live.board(json!([{"op":"revise_source","topic_id":b,"entry_id":entry,
            "turn_id":3,"quote":"Nie wiem","retract":true}]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        assert_eq!(texts(&live, &b), ["20 pomp"]);
    }
}

#[test]
fn superseded_histories_join_in_the_order_of_both_topics() {
    for (ours, theirs, uncited, expected) in [
        // The timeline places a reading that only one topic had.
        (&[1, 3][..], &[2, 3][..], &[][..], &[1, 2][..]),
        (&[2, 3], &[1, 3], &[], &[1, 2]),
        // Without it, a reading both topics had still does.
        (&[2, 3], &[1, 2, 3], &[1, 2], &[1, 2]),
        (&[1, 3], &[1, 2, 3], &[1, 2], &[1, 2]),
    ] {
        let (mut live, [a, c]) = numbers();
        count(&mut live, &a, ours);
        count(&mut live, &c, theirs);
        for topic in &mut live.topics.topics {
            let rows = topic.fields.get_mut("timeline").unwrap();
            let rows = rows.as_array_mut().unwrap();
            rows.retain(|v| !uncited.iter().any(|turn: &u64| v["turn_id"] == *turn));
        }
        merge::combine(&mut live.topics, &c, &a).unwrap();
        assert_eq!(live.topic(&a).related.len(), 1);
        assert_eq!(earlier(&live, &a), expected, "{ours:?} {theirs:?}");
    }
}

#[test]
fn superseded_order_does_not_depend_on_the_merge_direction() {
    for (one, two, uncited, expected) in [
        // A reading without a citation came no later than the next dated one.
        (&[3, 4][..], &[1, 2, 4][..], 1, [1, 2, 3]),
        (&[1, 3, 4], &[2, 4], 3, [1, 2, 3]),
        // Nothing shows that 1 came before 2, but both directions agree.
        (&[2, 4], &[1, 3, 4], 1, [2, 1, 3]),
    ] {
        for (ours, theirs) in [(one, two), (two, one)] {
            for chained in [false, true] {
                let (mut live, [a, c]) = numbers();
                count(&mut live, &a, ours);
                count(&mut live, &c, theirs);
                for topic in &mut live.topics.topics {
                    let rows = topic.fields.get_mut("timeline").unwrap();
                    let rows = rows.as_array_mut().unwrap();
                    rows.retain(|v| v["turn_id"] != uncited);
                }
                let mut last = a.clone();
                if chained {
                    // Both topics meet in a third one.
                    last = party(&mut live);
                    merge::combine(&mut live.topics, &a, &last).unwrap();
                }
                merge::combine(&mut live.topics, &c, &last).unwrap();
                assert_eq!(earlier(&live, &last), expected, "{ours:?} {theirs:?}");
                // Withdrawn before Undo, each topic keeps its own history.
                live.rows[3].edit_wording("Nie wiem".into());
                let entry = live.topic(&last).related[0].entry_id.clone();
                let reply = live.board(json!([{"op":"revise_source","topic_id":last,
                    "entry_id":entry,"turn_id":4,"quote":"Nie wiem","retract":true}]));
                assert_eq!(statuses(&reply), ["ok"], "{reply}");
                assert_eq!(texts(&live, &last), ["30 pomp"]);
                for _ in 0..1 + usize::from(chained) {
                    undo_reopened(&mut live);
                }
                for (id, turns) in [(&a, ours), (&c, theirs)] {
                    let fact = &live.topic(id).related[0];
                    let mut left = earlier(&live, id);
                    left.push(fact.turn_id);
                    assert_eq!(left, turns[..turns.len() - 1]);
                }
            }
        }
    }
}

#[test]
fn superseded_readings_keep_their_citations_on_undo() {
    let cited = |live: &Live, id: &str| {
        let rows = live.topic(id).fields["timeline"].as_array().unwrap();
        let turns = rows.iter().map(|v| v["turn_id"].as_u64().unwrap());
        turns.collect::<Vec<_>>()
    };
    let (mut live, [a, b]) = numbers();
    count(&mut live, &a, &[1]);
    let own = live.fact(&b, 2, "pomp", "Mowa o pompach");
    let last = party(&mut live);
    merge::combine(&mut live.topics, &a, &b).unwrap();
    merge::combine(&mut live.topics, &b, &last).unwrap();
    // Corrections arrive while the topics are merged. One of them cites a
    // caption that the other topic brought along.
    let entry = |live: &Live, text: &str| {
        let mut facts = live.topic(&last).related.iter();
        facts.find(|h| h.text == text).unwrap().entry_id.clone()
    };
    for (old, text, turn, quote) in [
        ("10 pomp", "20 pomp", 2, "Dwadzieścia"),
        ("20 pomp", "40 pomp", 4, "Czterdzieści"),
        ("Mowa o pompach", "Mowa o dziesięciu", 1, "Dziesięć"),
    ] {
        let entry = entry(&live, old);
        let reply = live.board(
            json!([{"op":"add_fact","topic_id":last,"kind":"observation",
            "text":text,"turn_id":turn,"quote":quote,"replaces_entry_id":entry}]),
        );
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
    }
    for _ in 0..2 {
        undo_reopened(&mut live);
    }
    assert_eq!(earlier(&live, &a), [1, 2]);
    assert_eq!(cited(&live, &a), [1, 2, 4]);
    assert_eq!(live.topic(&b).related[0].entry_id, own);
    assert!(cited(&live, &b).contains(&1));
    // A later merge can place every reading.
    let c = party(&mut live);
    count(&mut live, &c, &[3, 4]);
    merge::combine(&mut live.topics, &a, &c).unwrap();
    assert_eq!(earlier(&live, &c), [1, 2, 3]);
}

#[test]
fn superseded_undo_keeps_older_revisions_with_their_topic() {
    // A caption of B lists its replaced wording the way older versions did.
    // The corrected fact of A can be in either topic of the merge.
    for into_b in [true, false] {
        let (mut live, [a, b]) = numbers();
        count(&mut live, &a, &[1]);
        live.fact(&b, 2, "Dwadzieścia", "Tyle pomp zamówiono");
        let at = live.topics.topics.iter().position(|t| t.title == "C");
        let rows = live.topics.topics[at.unwrap()].fields.get_mut("timeline");
        rows.unwrap()[0]["revisions"] = json!(["Zamówienie B"]);
        let before = live.topic(&b).fields["timeline"].clone();
        let (from, to) = if into_b { (&a, &b) } else { (&b, &a) };
        merge::combine(&mut live.topics, from, to).unwrap();
        let mut facts = live.topic(to).related.iter();
        let entry = facts.find(|h| h.text == "10 pomp").unwrap();
        let reply = live.board(json!([{"op":"add_fact","topic_id":to,"kind":"observation",
            "text":"20 pomp","turn_id":2,"quote":"Dwadzieścia",
            "replaces_entry_id":entry.entry_id}]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        undo_reopened(&mut live);
        let rows = live.topic(&a).fields["timeline"].as_array().unwrap();
        let sources = rows.iter().map(|v| json!([v["turn_id"], v["quote"]]));
        assert_eq!(
            sources.collect::<Vec<_>>(),
            [json!([1, "Dziesięć"]), json!([2, "Dwadzieścia"])]
        );
        assert!(rows.iter().all(|v| v["revisions"].is_null()), "{rows:?}");
        assert_eq!(rows[1]["index"], before[0]["index"]);
        assert_eq!(live.topic(&b).fields["timeline"], before);
    }
}

#[test]
fn superseded_undo_follows_a_citation_with_a_new_quote() {
    // Both topics cite one caption, each with wording an older version listed.
    // After an edit, the fact of `moved` gets a new quote while merged.
    let (long, short) = ("Dwadzieścia pomp", "pomp");
    for moved_cites_long in [true, false] {
        for moved_is_source in [true, false] {
            // An older version can have saved the merge only, or the new quote too.
            for (chained, older, late) in [
                (false, false, false),
                (true, false, false),
                (false, true, false),
                (true, true, false),
                (false, true, true),
                (true, true, true),
            ] {
                let (mut live, [moved, other]) = numbers();
                let (quote, other_quote, edited, new) = if moved_cites_long {
                    // The new quote matches the one of the other topic.
                    (long, short, "20 pomp", "pomp")
                } else {
                    (short, long, "Dwadzieścia", "Dwadzieścia")
                };
                live.fact(&moved, 2, quote, "Zamówiono pompy");
                live.fact(&other, 2, other_quote, "Tyle sztuk jest w magazynie");
                for topic in &mut live.topics.topics {
                    let name = json!([topic.title]);
                    topic.fields.get_mut("timeline").unwrap()[0]["revisions"] = name;
                }
                let before = [&moved, &other].map(|id| live.topic(id).fields["timeline"].clone());
                let (from, to) = if moved_is_source {
                    (&moved, &other)
                } else {
                    (&other, &moved)
                };
                merge::combine(&mut live.topics, from, to).unwrap();
                let mut last = to.clone();
                if chained {
                    last = party(&mut live);
                    merge::combine(&mut live.topics, to, &last).unwrap();
                }
                if older && !late {
                    downgrade(&mut live);
                    merge::link_shared(&mut live.topics);
                }
                live.rows[1].edit_wording(edited.into());
                let mut facts = live.topic(&last).related.iter();
                let entry = facts.find(|h| h.text == "Zamówiono pompy").unwrap();
                let entry = entry.entry_id.clone();
                let reply = live.board(json!([{"op":"revise_source","topic_id":last,
                    "entry_id":entry,"turn_id":2,"quote":new,"reanchor":true}]));
                assert_eq!(statuses(&reply), ["ok"], "{reply}");
                if late {
                    downgrade(&mut live);
                }
                for _ in 0..1 + usize::from(chained) {
                    undo_reopened(&mut live);
                }
                let case = (moved_cites_long, moved_is_source, chained, older, late);
                let mut expected = before.clone();
                expected[0][0]["quote"] = json!(new);
                for (id, rows) in [&moved, &other].into_iter().zip(expected) {
                    assert_eq!(live.topic(id).fields["timeline"], rows, "{case:?}");
                }
                assert_eq!(live.topic(&moved).related[0].quote, new);
            }
        }
    }
}

#[test]
fn superseded_merge_links_stay_out_of_a_split_topic() {
    let (mut live, [a, b]) = numbers();
    let entry = live.fact(&a, 1, "Dziesięć", "10 pomp");
    live.fact(&b, 2, "Dwadzieścia", "20 pomp");
    merge::combine(&mut live.topics, &a, &b).unwrap();
    let mut facts = live.topic(&b).related.iter();
    let moved = facts
        .find(|h| h.text == "10 pomp")
        .unwrap()
        .entry_id
        .clone();
    assert_ne!(moved, entry);
    let reply = live.board(json!([{"op":"split_topic","source_topic_id":b,
        "new_title":"Nowy","move_entry_ids":[moved]}]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    let split = reply["results"][0]["topic_id"].as_str().unwrap();
    let rows = live.topic(split).fields["timeline"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["quote"], "Dziesięć");
    assert!(rows[0]["merged_from"].is_null());
}

/// Topics A and B that cite one caption in different words, each with wording
/// an older version listed on its row.
fn listed() -> (Live, [String; 2]) {
    let (mut live, ids) = numbers();
    live.fact(&ids[0], 2, "Dwadzieścia pomp", "Fakt A");
    live.fact(&ids[1], 2, "pomp", "Fakt B");
    for (topic, name) in live.topics.topics.iter_mut().zip(["A", "B"]) {
        topic.fields.get_mut("timeline").unwrap()[0]["revisions"] = json!([name]);
    }
    (live, ids)
}

fn entry_of(live: &Live, topic: &str, text: &str) -> String {
    let mut facts = live.topic(topic).related.iter();
    facts.find(|h| h.text == text).unwrap().entry_id.clone()
}

fn requote(live: &mut Live, topic: &str, text: &str, caption: &str, quote: &str) {
    live.rows[1].edit_wording(caption.into());
    let entry = entry_of(live, topic, text);
    let reply = live.board(json!([{"op":"revise_source","topic_id":topic,
        "entry_id":entry,"turn_id":2,"quote":quote,"reanchor":true}]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
}

/// The quote and the older wording of each timeline row.
fn listings(live: &Live, topic: &str) -> Value {
    let rows = live.topic(topic).fields["timeline"].as_array().unwrap();
    rows.iter()
        .map(|v| json!([v["quote"], v["revisions"]]))
        .collect()
}

#[test]
fn superseded_undo_tells_older_rows_apart_after_both_quotes_changed() {
    for a_is_source in [true, false] {
        let (mut live, [a, b]) = listed();
        let (from, to) = if a_is_source { (&a, &b) } else { (&b, &a) };
        merge::combine(&mut live.topics, from, to).unwrap();
        // A now cites the words that B cited before.
        requote(&mut live, to, "Fakt B", "Dwadzieścia", "Dwadzieścia");
        requote(&mut live, to, "Fakt A", "20 pomp", "pomp");
        downgrade(&mut live);
        undo_reopened(&mut live);
        assert_eq!(listings(&live, &a), json!([["pomp", ["A"]]]));
        assert_eq!(listings(&live, &b), json!([["Dwadzieścia", ["B"]]]));
    }
    // The older version replaced B's fact and listed its wording.
    let (mut live, [a, b]) = listed();
    merge::combine(&mut live.topics, &b, &a).unwrap();
    let entry = entry_of(&live, &a, "Fakt B");
    live.board(
        json!([{"op":"add_fact","topic_id":a,"replaces_entry_id":entry,
        "kind":"observation","text":"Nowy fakt B","turn_id":2,"quote":"Dwadzieścia"}]),
    );
    let at = live.topics.topics.iter().position(|t| t.title == "A");
    let rows = live.topics.topics[at.unwrap()].fields.get_mut("timeline");
    for row in rows.unwrap().as_array_mut().unwrap() {
        if row["quote"] == "pomp" {
            row["revisions"] = json!(["B", "Fakt B"]);
        }
    }
    downgrade(&mut live);
    undo_reopened(&mut live);
    let rows = listings(&live, &a);
    assert!(!rows.to_string().contains("\"B\""), "{rows}");
    assert_eq!(rows[0], json!(["Dwadzieścia pomp", ["A"]]));
    assert_eq!(
        listings(&live, &b),
        json!([["pomp", ["B"]], ["Dwadzieścia", null]])
    );
}

/// An older version joined rows of the last source that cite the same words.
fn join_rows(live: &mut Live) {
    let merge = live.topics.memory["merges"].as_array_mut().unwrap();
    let evidence = &mut merge.last_mut().unwrap()["evidence"];
    let topic = live
        .topics
        .topics
        .iter_mut()
        .find(|t| t.title == "Historia");
    let timeline = topic.unwrap().fields.get_mut("timeline").unwrap();
    for rows in [evidence, timeline] {
        let rows = rows.as_array_mut().unwrap();
        rows.dedup_by(|b, a| a["turn_id"] == b["turn_id"] && a["quote"] == b["quote"]);
        assert_eq!(rows.len(), 1);
    }
}

#[test]
fn superseded_split_takes_the_row_of_its_own_topic() {
    let cases = (0..24).map(|n| (n % 2 == 0, n / 2 % 2 == 0, n / 4 % 2, n / 8));
    for (into_a, older, moved, chain) in cases {
        let moved = ["A", "B"][moved];
        let (mut live, [a, b]) = listed();
        let (from, to) = if into_a { (&b, &a) } else { (&a, &b) };
        merge::combine(&mut live.topics, from, to).unwrap();
        // Both facts cite the same words, before or after a second merge.
        let mut last = to.clone();
        if chain == 1 {
            requote(&mut live, to, "Fakt A", "20 pomp", "pomp");
        }
        if chain > 0 {
            last = party(&mut live);
            merge::combine(&mut live.topics, to, &last).unwrap();
        }
        if chain != 1 {
            requote(&mut live, &last, "Fakt A", "20 pomp", "pomp");
        }
        if older {
            if chain == 1 {
                join_rows(&mut live);
            }
            downgrade(&mut live);
            merge::link_shared(&mut live.topics);
        }
        let entry = entry_of(&live, &last, &format!("Fakt {moved}"));
        let reply = live.board(json!([{"op":"split_topic","source_topic_id":last,
            "new_title":"Nowy","move_entry_ids":[entry]}]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        let split = reply["results"][0]["topic_id"].as_str().unwrap();
        for _ in 0..1 + chain.min(1) {
            undo_reopened(&mut live);
        }
        let case = format!("{moved} {into_a} {older} {chain}");
        assert_eq!(listings(&live, split), json!([["pomp", [moved]]]), "{case}");
        for (id, name) in [(&a, "A"), (&b, "B")] {
            let rows = listings(&live, id);
            assert_eq!(rows.as_array().unwrap().len(), 1, "{case}");
            assert_eq!(rows[0][1], json!([name]), "{case}");
        }
    }
    // One row serves both topics. Each fact takes its own older wording.
    for moved in ["A", "B"] {
        let (mut live, ids) = numbers();
        for (id, name) in ids.iter().zip(["A", "B"]) {
            live.fact(id, 2, "pomp", &format!("Fakt {name}"));
            let at = live.topics.topics.iter().position(|t| t.related.len() == 1);
            let topic = &mut live.topics.topics[at.unwrap() + usize::from(name == "B")];
            topic.fields.get_mut("timeline").unwrap()[0]["revisions"] = json!([name]);
        }
        merge::combine(&mut live.topics, &ids[1], &ids[0]).unwrap();
        let entry = entry_of(&live, &ids[0], &format!("Fakt {moved}"));
        let reply = live.board(json!([{"op":"split_topic","source_topic_id":ids[0],
            "new_title":"Nowy","move_entry_ids":[entry]}]));
        let split = reply["results"][0]["topic_id"].as_str().unwrap();
        assert_eq!(listings(&live, split), json!([["pomp", [moved]]]));
    }
}

#[test]
fn superseded_undo_of_an_older_merge_keeps_the_rows_of_the_destination() {
    let listed_by = [
        // The wording of a retracted source says nothing about this row.
        (json!(["A"]), Value::Null),
        // Both topics listed the same wording at first.
        (json!(["X", "A"]), json!(["X"])),
        (json!(["X"]), json!(["X"])),
    ];
    for (ours, theirs) in listed_by {
        for corrected in [false, true] {
            let (mut live, [a, b]) = listed();
            for (topic, listed) in live.topics.topics.iter_mut().zip([&ours, &theirs]) {
                topic.fields.get_mut("timeline").unwrap()[0]["revisions"] = listed.clone();
            }
            merge::combine(&mut live.topics, &b, &a).unwrap();
            live.rows[1].edit_wording("Dwadzieścia".into());
            let entry = entry_of(&live, &a, "Fakt B");
            let reply = live.board(json!([{"op":"revise_source","topic_id":a,"entry_id":entry,
                "turn_id":2,"quote":"Dwadzieścia","retract":true}]));
            assert_eq!(statuses(&reply), ["ok"], "{reply}");
            requote(&mut live, &a, "Fakt A", "20 pomp", "pomp");
            let mut expected = json!([["pomp", ours]]);
            if corrected && ours != theirs {
                // The older version listed the replaced wording of A's fact.
                let entry = entry_of(&live, &a, "Fakt A");
                live.board(
                    json!([{"op":"add_fact","topic_id":a,"replaces_entry_id":entry,
                    "kind":"observation","text":"Nowy","turn_id":3,"quote":"Trzydzieści"}]),
                );
                let topic = live.topics.topics.iter_mut().find(|t| t.title == "A");
                let rows = topic.unwrap().fields.get_mut("timeline").unwrap();
                let listed = rows[0]["revisions"].as_array_mut().unwrap();
                listed.push(json!("Fakt A"));
                expected = json!([["pomp", listed], ["Trzydzieści", null]]);
            }
            downgrade(&mut live);
            undo_reopened(&mut live);
            assert_eq!(listings(&live, &a), expected, "{ours} {theirs}");
            assert_eq!(listings(&live, &b), json!([["pomp", theirs]]));
            assert!(texts(&live, &b).is_empty());
        }
    }
}

#[test]
fn superseded_split_finds_a_row_that_two_merged_topics_share() {
    for nested in [false, true] {
        for moved in ["A", "B", "C"] {
            let (mut live, [a, b]) = listed();
            let c = party(&mut live);
            live.fact(&c, 2, "pomp", "Fakt C");
            let topic = live.topics.topics.last_mut().unwrap();
            topic.fields.get_mut("timeline").unwrap()[0]["revisions"] = json!(["C"]);
            // B and C cite the same words, so a merge joins their rows.
            let merges = if nested {
                [(&c, &b), (&b, &a)]
            } else {
                [(&b, &a), (&c, &a)]
            };
            for (from, to) in merges {
                merge::combine(&mut live.topics, from, to).unwrap();
            }
            requote(&mut live, &a, "Fakt A", "20 pomp", "pomp");
            reopen(&mut live);
            let entry = entry_of(&live, &a, &format!("Fakt {moved}"));
            let reply = live.board(json!([{"op":"split_topic","source_topic_id":a,
                "new_title":"Nowy","move_entry_ids":[entry]}]));
            assert_eq!(statuses(&reply), ["ok"], "{reply}");
            let split = reply["results"][0]["topic_id"].as_str().unwrap();
            for _ in 0..2 {
                undo_reopened(&mut live);
            }
            let case = format!("{moved} {nested}");
            assert_eq!(listings(&live, split), json!([["pomp", [moved]]]), "{case}");
            for (id, name) in [(&a, "A"), (&b, "B"), (&c, "C")] {
                let rows = listings(&live, id);
                assert_eq!(rows.as_array().unwrap().len(), 1, "{case}");
                assert_eq!(rows[0][1], json!([name]), "{case}");
            }
        }
    }
}
