use super::*;
use crate::store::{AnswerState, Correction, TopicStatus};

/// A meeting without a window. It applies effects the way Desktop does.
#[derive(Default)]
pub(in crate::desktop) struct Live {
    pub engine: Engine,
    pub topics: MeetingTopics,
    pub transcript: String,
    pub rows: Vec<TranscriptTurn>,
    pub manual: String,
    pub hints: Vec<Hint>,
    pub run: Option<hints::HintRun>,
    pub hold: bool,
    pub stopping: bool,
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
                notes: Some(&self.manual),
                hints: &mut self.hints,
                run: self.run.as_mut(),
                hold: self.hold,
                writable: !self.stopping,
                ms: self.ms,
            },
        )
    }

    pub fn header(&mut self) -> Value {
        self.lend(|engine, m| engine.header(m))
    }

    pub fn serve(&mut self, call: &ToolCall) -> Value {
        let out = self.lend(|engine, m| engine.call(m, call));
        for row in out.corrections {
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
            let label = lines[at].split_once(" · ").unwrap().0.to_owned();
            lines[at] = format!("{label} · {}", row.visible());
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
    let expected = "# Party plan\n\n## TL;DR\n\nFish is ordered.\n\n<!-- minuta:note -->\n\n## Order\n\n- 40 trays\n\n### Detail\nCold\n\n## Costs\n\n```\n# 120\n```\n\n## Rice\n\n- Ben";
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
        "# Party plan\n\n## TL;DR\n\nFish is ordered.\n\n<!-- minuta:note -->\n\n## Rice\n\n- Ben, Friday\n\n## Order\n\n- 40 trays\n\n### Detail\nCold"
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
            {"op":"resegment","turn_id":1,"parts":[]}
        ]}),
    );
    assert_eq!(
        statuses(&reply),
        [
            "ok",
            "locked",
            "locked",
            "locked",
            "invalid",
            "invalid",
            "invalid",
            "unsupported"
        ]
    );
    let code = |i: usize| reply["results"][i]["code"].as_str().unwrap();
    assert_eq!(code(1), "manual_edit");
    assert_eq!(code(2), "muted_turn");
    assert_eq!(code(3), "reviewed_audio");
    assert_eq!(code(5), "heard_not_unique");
    assert_eq!(code(6), "low_confidence");
    assert_eq!(code(7), "resegment_not_enabled");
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
