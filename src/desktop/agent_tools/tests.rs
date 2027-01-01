use super::*;
use crate::store::{AnswerState, Correction, TopicStatus};

mod answer_corrections;
mod topic_history;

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
                agent: None,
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
fn unavailable_hint_sources_are_rejected_without_disclosing_the_caption() {
    let mut live = Live::new(TALK);
    live.rows[1].private_audio = true;
    let rev = live.rev("hint_rev");
    let show = |sources: Value| {
        json!({"op":"show","kind":"suggest","text":"Check the date","why":"Pending",
        "intent":"date","source_turn_ids":sources})
    };
    let reply = live.call(
        spec::HINT,
        json!({"base_rev":rev,"ops":[
            show(json!([1, 2])), show(json!([4])), show(json!([99])), show(json!([]))
        ]}),
    );
    assert_eq!(statuses(&reply), ["invalid", "invalid", "invalid", "ok"]);
    for row in &reply["results"].as_array().unwrap()[..3] {
        assert_eq!(row["code"], "source_unavailable");
        assert!(row.get("message").is_none());
    }
    let decisions = json!(live.run.as_ref().unwrap().timing.decisions);
    assert_eq!(decisions[0]["source_count"], 2);
    assert_eq!(decisions[3]["source_count"], 0);
    assert!(!decisions.to_string().contains("source_turn_ids"));
    assert!(!decisions.to_string().contains("Check the date"));
    assert!(!live.run.as_ref().unwrap().source_changed);
    assert_eq!(live.hints.len(), 1);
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
fn topic_history_folded_answer_follows_both_ids_and_preserves_a_later_unrelated_answer() {
    let mut live = aligned(&["When?", "In 941", "Where?", "Actually 943", "Hill Fort"]);
    let made = live.board(
        json!([{"op":"create_topic","title":"Timber"},{"op":"create_topic","title":"Site"}]),
    );
    let [a, b] = [0, 1].map(|i| made["results"][i]["topic_id"].as_str().unwrap());
    let ask = |id| json!({"op":"open_question","topic_id":id,"text":"When?","intent":"year","turn_ids":[1]});
    let opened = live.board(json!([ask(a),ask(b),
        {"op":"open_question","topic_id":b,"text":"Where?","intent":"site","turn_ids":[3]}]));
    let [left, right, site] =
        [0, 1, 2].map(|i| opened["results"][i]["question_id"].as_str().unwrap());
    let answer = |id, turn, text| {
        json!({"op":"update_question","question_id":id,"state":"answered","answer":text,
        "answer_turn_id":turn,"answer_quote":text})
    };
    let reply = live.board(json!([
        answer(left,2,"941"),answer(right,2,"941"),
        {"op":"merge_topics","source_topic_ids":[a],"target_topic_id":b},
        answer(left,4,"943"),answer(site,5,"Hill Fort")
    ]));
    assert_eq!(statuses(&reply), ["ok"; 5], "{reply}");
    let merged = live.topics.clone();
    live.topics = serde_json::from_value(json!(merged)).unwrap();
    merge::undo(&mut live.topics).unwrap();
    for (topic, id) in [(a, left), (b, right)] {
        let item = live.topic(topic);
        assert_eq!(item.questions[0].question_id, id);
        assert_eq!(item.questions[0].known, "943");
        assert!(
            item.fields["timeline"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["turn_id"] == 4)
        );
    }
    assert_eq!(live.topic(b).fields["known"], "Hill Fort");
    assert_eq!(live.topic(b).fields["evidence"]["turn_id"], 5);
    assert_eq!(live.topic(b).detail, "Hill Fort");

    // Splitting the shared question first moves both aliases out of the merge.
    live.topics = merged;
    let split = live.board(json!([{"op":"split_topic","source_topic_id":b,
        "new_title":"Dating","move_entry_ids":[right]}]));
    assert_eq!(statuses(&split), ["ok"], "{split}");
    merge::undo(&mut live.topics).unwrap();
    let dating = live.topic(split["results"][0]["topic_id"].as_str().unwrap());
    assert_eq!(dating.questions[0].known, "943");
    assert_eq!(dating.fields["timeline"].as_array().unwrap().len(), 3);
    assert!(live.topic(a).questions.is_empty());
    assert_eq!(live.topic(b).questions.len(), 1);
    assert_eq!(live.topic(b).fields["known"], "Hill Fort");
}

#[gpui_kit::test]
fn topic_history_merge_undo_returns_the_corrected_answer_and_resets_the_other_card(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::desktop::{
        A,
        tests::{Fixture, ID},
    };
    use gpui_kit::test::TestWindowExt;
    let mut live = aligned(&[
        "When was the beam cut?",
        "In 941",
        "East gate",
        "Actually 942",
        "Correction, 943",
    ]);
    let made = live.board(
        json!([{"op":"create_topic","title":"Timber"},{"op":"create_topic","title":"Site"}]),
    );
    let [a, b] = [0, 1].map(|i| made["results"][i]["topic_id"].as_str().unwrap());
    live.fact(b, 3, "East gate", "Gate faces east");
    let opened = live.board(
        json!([{"op":"open_question","topic_id":a,"text":"When was the beam cut?",
        "intent":"beam-year","turn_ids":[1]}]),
    );
    let id = &opened["results"][0]["question_id"];
    let answer = |turn, year| {
        json!({"op":"update_question","question_id":id,"state":"answered","answer":year,
        "answer_turn_id":turn,"answer_quote":year})
    };
    let reply=live.board(json!([answer(2,"941"),{"op":"update_topic","topic_id":a,"summary":"Beam cut in 941"},
        {"op":"merge_topics","source_topic_ids":[a],"target_topic_id":b},answer(4,"942"),answer(5,"943")]));
    assert_eq!(statuses(&reply), ["ok"; 5], "{reply}");
    live.topics.topics[0].title = "Renamed site".into();
    let f = Fixture::new(cx, false);
    f.resize(cx, 1360., 1080.);
    let dir = cx.update(|cx| f.entity().read(cx).backend.root.join(ID));
    crate::store::recover_transcript(&dir, &live.transcript).unwrap();
    crate::store::save_turns(&dir, &live.rows).unwrap();
    crate::store::save_topics(&dir, &live.topics).unwrap();
    f.run(cx, |v, w, cx| {
        v.update(cx, |v, cx| v.click(A::Open(ID.into()), w, cx))
    });
    f.until(cx, |v| v.pending == 0);
    f.run(cx, |_, w, cx| {
        w.click("UndoMerge", cx);
        w.render_frame(cx);
        assert_eq!(w.find("spoken-answer-0-0").label(), Some("943"));
        assert_eq!(w.find("topic-fact-1-0").label(), Some("Gate faces east"));
    });
    live.topics = crate::store::topics(&dir).unwrap();
    let timber = live.topic(a);
    assert_eq!(timber.fields["known"], "943");
    assert_eq!(timber.fields["evidence"]["turn_id"], 5);
    assert!(!timber.fields.contains_key("summary"));
    let turns = |topic: &crate::store::Topic| {
        topic.fields["timeline"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["turn_id"].as_u64().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(turns(timber), [1, 2, 4, 5]);
    let site = live.topic(b);
    assert_eq!(site.title, "Renamed site");
    assert_eq!(turns(site), [3]);
    assert_eq!(site.fields["evidence"]["turn_id"], 3);
    assert_eq!(site.quote, "East gate");
    assert!(site.detail.is_empty());
    for key in ["known", "gaps", "intent"] {
        assert!(!site.fields.contains_key(key), "{key}");
    }
}

#[gpui_kit::test]
fn topic_history_merge_undo_restores_the_corrected_fact_and_its_sources(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::desktop::{
        A,
        tests::{Fixture, ID},
    };
    use gpui_kit::test::TestWindowExt;
    let mut live = aligned(&["A beam", "A gate", "Cut in 941", "Actually 943"]);
    let created = live.board(json!([
        {"op":"create_topic","title":"Timber"},
        {"op":"create_topic","title":"Site"}
    ]));
    let [timber, site] = [0, 1].map(|i| created["results"][i]["topic_id"].as_str().unwrap());
    let id = live.fact(timber, 1, "beam", "Age unknown");
    live.fact(site, 2, "gate", "East gate");
    let change = |topic: &str, entry: &str, turn, year| {
        json!({"op":"add_fact","topic_id":topic,"kind":"observation",
        "turn_id":turn,"text":format!("Beam {year}"),"quote":year,"replaces_entry_id":entry})
    };
    let reply = live.board(json!([change(timber,&id,3,"941"),
        {"op":"update_topic","topic_id":timber,"summary":"Beam 941"},
        {"op":"merge_topics","source_topic_ids":[timber],"target_topic_id":site}]));
    assert_eq!(statuses(&reply), ["ok", "ok", "ok"], "{reply}");
    let merged = live.topic(site).related[1].entry_id.clone();
    assert_ne!(merged, id);
    let reply = live.board(json!([change(site, &merged, 4, "943")]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    let f = Fixture::new(cx, false);
    f.resize(cx, 1360., 1080.);
    let dir = cx.update(|cx| f.entity().read(cx).backend.root.join(ID));
    crate::store::recover_transcript(&dir, &live.transcript).unwrap();
    crate::store::save_turns(&dir, &live.rows).unwrap();
    crate::store::save_topics(&dir, &live.topics).unwrap();
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| v.click(A::Open(ID.into()), w, cx))
    });
    f.until(cx, |v| v.pending == 0);
    f.run(cx, |_, w, cx| {
        w.click("UndoMerge", cx);
        w.render_frame(cx);
        assert_eq!(w.find("topic-fact-0-0").label(), Some("Beam 943"));
        w.click("TopicHistory(0)", cx);
        w.render_frame(cx);
        assert_eq!(
            w.find("topic-0/earlier-3-0").label(),
            Some("Earlier version · Beam 941")
        );
        assert_eq!(
            w.find("topic-0/fact-0/TurnEvidence(4)").label(),
            Some("Show in transcript 00:03–00:04")
        );
    });
    live.topics = crate::store::topics(&dir).unwrap();
    let restored = live.topic(timber);
    assert_eq!(restored.related[0].entry_id, id);
    assert_eq!(restored.related[0].text, "Beam 943");
    assert!(!restored.fields.contains_key("summary"));
    assert_eq!(restored.fields["evidence"]["turn_id"], 4);
    assert_eq!(restored.quote, "943");
    let rows = restored.fields["timeline"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for (row, old) in rows.iter().zip(["Age unknown", "Beam 941"]) {
        assert_eq!(row["revisions"], json!([{"entry_id":id,"text":old}]));
    }
    assert_eq!(rows[2]["quote"], "943");
    let retained = live.topic(site).fields["timeline"].as_array().unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0]["quote"], "gate");
}

#[test]
fn topic_history_undo_copies_only_later_revisions_of_folded_facts() {
    let mut live = aligned(&["Unconfirmed", "Beam 941", "Actually 943", "East gate"]);
    let made = live.board(json!([{"op":"create_topic","title":"A","summary":"Beam 941"},{"op":"create_topic","title":"B"}]));
    let [a, b] = [0, 1].map(|i| made["results"][i]["topic_id"].as_str().unwrap());
    let left = live.fact(a, 2, "941", "Beam 941");
    let right = live.fact(b, 1, "Unconfirmed", "No date");
    let replace = |turn, year| {
        json!({"op":"add_fact","topic_id":b,"kind":"observation",
        "turn_id":turn,"text":format!("Beam {year}"),"quote":year,"replaces_entry_id":right})
    };
    let reply=live.board(json!([replace(2,"941"),{"op":"merge_topics","source_topic_ids":[a],"target_topic_id":b},replace(3,"943")]));
    assert_eq!(statuses(&reply), ["ok", "ok", "ok"], "{reply}");
    live.fact(b, 4, "East gate", "Gate faces east");
    live.topics = serde_json::from_value(json!(live.topics)).unwrap();
    merge::undo(&mut live.topics).unwrap();
    for (topic, id) in [(a, &left), (b, &right)] {
        let item = live.topic(topic);
        assert_eq!(&item.related[0].entry_id, id);
        assert_eq!(item.related[0].text, "Beam 943");
        assert!(!item.fields.contains_key("summary"));
        let rows = item.fields["timeline"].as_array().unwrap();
        assert_eq!(rows.len(), if topic == a { 2 } else { 4 });
        assert_eq!(
            rows.iter().find(|row| row["turn_id"] == 2).unwrap()["revisions"],
            json!([{"entry_id":id,"text":"Beam 941"}])
        );
        assert!(rows.iter().any(|row| row["turn_id"] == 3));
    }
}

#[test]
fn topic_history_restatement_moves_the_first_quote_without_an_earlier_reading() {
    let mut live = aligned(&[
        "Beam 941",
        "Confirmed 941",
        "Actually 943",
        "Gate faces east",
    ]);
    let made = live.board(json!([{"op":"create_topic","title":"Site"}]));
    let site = made["results"][0]["topic_id"].as_str().unwrap();
    let beam = live.fact(site, 1, "Beam 941", "Beam 941");
    live.fact(site, 4, "Gate faces east", "East gate");
    assert_eq!(live.fact(site, 2, "Confirmed 941", "Beam 941"), beam);
    let reply=live.board(json!([
        {"op":"add_fact","topic_id":site,"kind":"observation","turn_id":3,"quote":"943","text":"Beam 943","replaces_entry_id":beam},
        {"op":"split_topic","source_topic_id":site,"new_title":"Timber","move_entry_ids":[beam]}
    ]));
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    let timber = live.topic(reply["results"][1]["topic_id"].as_str().unwrap());
    let rows = timber.fields["timeline"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["quote"], "Beam 941");
    assert_eq!(rows[0]["revisions"], json!([{"entry_id":beam}]));
    assert_eq!(rows[1]["revisions"][0]["text"], "Beam 941");
    assert_eq!(
        live.topic(site).fields["timeline"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn topic_history_split_moves_only_the_named_revisions_and_keeps_one_anchor() {
    let mut live = aligned(&["Beam at the gate", "Cut in 943"]);
    let created = live.board(json!([{"op":"create_topic","title":"Site"}]));
    let site = created["results"][0]["topic_id"].as_str().unwrap();
    let beam = live.fact(site, 1, "Beam at the gate", "Unidentified beam");
    let gate = live.fact(site, 1, "Beam at the gate", "Unidentified gate");
    for (id, text) in [(&beam, "Oak beam"), (&gate, "East gate")] {
        let reply = live.board(
            json!([{"op":"add_fact","topic_id":site,"kind":"observation","turn_id":1,
            "text":text,"quote":"Beam at the gate","replaces_entry_id":id}]),
        );
        assert_eq!(statuses(&reply), ["ok"]);
    }
    let before = live.topics.clone();
    for different in [false, true] {
        live.topics = before.clone();
        if different {
            let reply = live.board(
                json!([{"op":"add_fact","topic_id":site,"kind":"observation","turn_id":2,
                "text":"Oak beam cut in 943","quote":"943","replaces_entry_id":beam}]),
            );
            assert_eq!(statuses(&reply), ["ok"]);
        }
        let reply = live.board(json!([{"op":"split_topic","source_topic_id":site,
            "new_title":"Timber","move_entry_ids":[beam]}]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        live.topics = serde_json::from_value(json!(live.topics)).unwrap();
        let target = live.topic(reply["results"][0]["topic_id"].as_str().unwrap());
        let rows = target.fields["timeline"].as_array().unwrap();
        assert_eq!(rows.len(), if different { 2 } else { 1 });
        assert_eq!(rows[0]["revisions"][0]["entry_id"], beam);
        assert_eq!(
            rows[0]["revisions"].as_array().unwrap().len(),
            if different { 2 } else { 1 }
        );
        assert!(target.fields["evidence"].get("revisions").is_none());
        let left = live.topic(site);
        assert_eq!(left.fields["timeline"].as_array().unwrap().len(), 1);
        assert_eq!(
            left.fields["timeline"][0]["revisions"],
            json!([{"entry_id":gate,"text":"Unidentified gate"}])
        );
    }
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
    merge::undo(&mut live.topics).unwrap();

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
    merge::undo(&mut live.topics).unwrap();
    merge::undo(&mut live.topics).unwrap();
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

#[gpui_kit::test]
fn topic_history_correction_updates_the_answer_by_id(cx: &mut gpui_kit::TestAppContext) {
    use crate::desktop::{
        A,
        tests::{Fixture, ID},
    };
    use gpui_kit::test::TestWindowExt;
    for guide in &crate::quality::LIVE_NOTE_GUIDES[1..] {
        assert!(guide.contains("answered_questions"));
        assert!(guide.contains("update_question with its question_id"));
    }
    let mut live = aligned(&["When was the beam cut?", "In 941.", "Correction, 943."]);
    let made = live.board(json!([{"op":"create_topic","title":"Beam"}]));
    let id = made["results"][0]["topic_id"].as_str().unwrap();
    let entry = live.fact(id, 2, "941", "Beam 941");
    let opened = live.board(json!([{"op":"open_question","topic_id":id,
        "text":"When was the beam cut?","intent":"cut","turn_ids":[1]}]));
    let q = &opened["results"][0]["question_id"];
    let answer = |turn, year| {
        json!({"op":"update_question","question_id":q,
        "state":"answered","answer":year,"answer_turn_id":turn,"answer_quote":year})
    };
    assert_eq!(statuses(&live.board(json!([answer(2, "941")]))), ["ok"]);
    let agent = live.lend(|engine, m| engine.briefing(m));
    let delta = live.call(spec::GET_STATE, json!({"topic_id":id}));
    for snapshot in [agent, delta] {
        assert_eq!(snapshot["open_questions"], json!([]));
        let prior = &snapshot["answered_questions"][0];
        assert_eq!(prior["question_id"], *q);
        assert_eq!(prior["known"], "941");
        assert_eq!(prior["answer_turn_id"], 2);
    }
    let base = live.rev("board_rev");
    let reply = live.board(json!([
        {"op":"add_fact","topic_id":id,"kind":"observation","turn_id":3,"quote":"943",
            "text":"Beam 943","replaces_entry_id":entry},
        {"op":"update_topic","topic_id":id,"summary":"Beam 943"},answer(3,"943")]));
    assert_eq!(statuses(&reply), ["ok", "ok", "ok"], "{reply}");
    let stale = live.call(
        spec::BOARD,
        json!({"base_rev":base,"ops":[answer(2,"941")]}),
    );
    assert_eq!(statuses(&stale), ["stale"]);
    let f = Fixture::new(cx, false);
    let dir = cx.update(|cx| f.entity().read(cx).backend.root.join(ID));
    crate::store::recover_transcript(&dir, &live.transcript).unwrap();
    crate::store::save_turns(&dir, &live.rows).unwrap();
    crate::store::save_topics(&dir, &live.topics).unwrap();
    f.run(cx, |v, w, cx| {
        v.update(cx, |v, cx| v.click(A::Open(ID.into()), w, cx))
    });
    f.until(cx, |v| v.pending == 0);
    f.run(cx, |entity, w, cx| {
        let item = &entity.read(cx).topics.topics[0];
        assert_eq!(item.questions[0].answer.as_ref().unwrap()["turn_id"], 3);
        assert_eq!(w.find("spoken-answer-0-0").label(), Some("943"));
    });
}

#[gpui_kit::test]
fn topic_history_newer_topic_metadata_does_not_block_a_fresh_correction(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::desktop::tests::Fixture;
    use gpui_kit::test::TestWindowExt;
    for rename in [false, true] {
        let mut live = aligned(&["Beam 941", "Actually 943", "Make that 945"]);
        let made = live.board(json!([{"op":"create_topic","title":"Site","summary":"Beam 941"}]));
        let id = made["results"][0]["topic_id"].as_str().unwrap();
        let entry = live.fact(id, 1, "941", "Beam 941");
        let base = live.rev("board_rev");
        if rename {
            live.topics.topics[0].title = "Renamed".into();
        } else {
            let reply =
                live.board(json!([{"op":"update_topic","topic_id":id,"summary":"Beam 943"}]));
            assert_eq!(statuses(&reply), ["ok"]);
        }
        let change = |turn, year| {
            json!({"base_rev":base,"ops":[{"op":"add_fact",
            "topic_id":id,"kind":"observation","turn_id":turn,"text":format!("Beam {year}"),
            "quote":year,"replaces_entry_id":entry}]})
        };
        let mut correction = change(2, "943");
        correction["ops"].as_array_mut().unwrap().push(json!({
            "op":"update_topic","topic_id":id,"summary":"Revised date: 943"
        }));
        assert_eq!(
            statuses(&live.call(spec::BOARD, correction)),
            ["ok", "stale"]
        );
        assert_eq!(
            statuses(&live.call(spec::BOARD, change(3, "945"))),
            ["stale"]
        );
        let topic = live.topic(id);
        assert_eq!(topic.related[0].text, "Beam 943");
        if rename {
            assert_eq!(topic.title, "Renamed");
            assert!(!topic.fields.contains_key("summary"));
            let f = Fixture::new(cx, true);
            f.resize(cx, 1360., 1080.);
            f.run(cx, |v, w, cx| {
                v.update(cx, |v, cx| {
                    v.recording = true;
                    v.begin_session();
                    v.prefs.analysis = true;
                    v.ui.no_hints = true;
                    v.update_captions(live.transcript, live.rows, cx);
                    v.topics = live.topics;
                    cx.notify();
                });
                w.render_frame(cx);
                assert_eq!(w.find("topic-fact-0-0").label(), Some("Beam 943"));
            });
        } else {
            assert_eq!(topic.fields["summary"], "Beam 943");
        }
    }
}

#[test]
fn topic_history_completion_reuses_the_provisional_id_and_refreshes_the_summary() {
    for guide in &crate::quality::LIVE_NOTE_GUIDES[1..] {
        assert!(guide.contains("earlier entry_id in replaces_entry_id"));
        assert!(guide.contains("sentence continued in another caption"));
        assert!(guide.contains("update_topic with a concise cumulative summary"));
    }
    let mut live = Live::new(
        "[00:00] Ada · The founders established\n\
        [00:01] Ada · a school. Here is why.\n\
        [00:03] Ada · The nearest school was too far away.\n\
        [00:06] Ben · I think it was a library.",
    );
    let created = live.board(json!([
        {"op":"create_topic","title":"Founders","summary":"The purpose will be explained."},
        {"op":"create_topic","title":"Other sites"}
    ]));
    let id = created["results"][0]["topic_id"].as_str().unwrap();
    let other = &created["results"][1]["topic_id"];
    live.topics.topics[1].status = TopicStatus::Deferred;
    live.topics.topics[1]
        .fields
        .insert("manual".into(), json!(true));
    let deferred = json!(live.topics.topics[1]);
    let entry = live.fact(
        id,
        1,
        "founders established",
        "What they founded is unknown",
    );
    let replace = json!({"op":"add_fact","topic_id":id,"kind":"observation","turn_id":2,
        "quote":"a school","text":"They founded a school","replaces_entry_id":entry});
    let refresh = json!({"op":"update_topic","topic_id":id,"summary":"They founded a school because the nearest one was too far away."});
    // Both operation orders are valid. A replacement alone must retire the
    // prospective summary, even if the subsequent update is rejected.
    let before = live.topics.clone();
    for ops in [
        json!([replace]),
        json!([refresh, replace]),
        json!([replace, refresh]),
    ] {
        live.topics = before.clone();
        let reply = live.board(ops.clone());
        assert_eq!(reply["status"], "ok", "{reply}");
        let item = live.topic(id);
        assert_eq!(item.related.len(), 1);
        assert_eq!(item.related[0].entry_id, entry);
        assert_eq!(item.related[0].turn_id, 2);
        assert_eq!(
            item.fields["timeline"][0]["revisions"],
            json!([{"entry_id":entry,"text":"What they founded is unknown"}])
        );
        if ops.as_array().unwrap().len() == 1 {
            assert!(!item.fields.contains_key("summary"));
        } else {
            assert_eq!(item.fields["summary"], refresh["summary"]);
        }
    }
    live.fact(id, 3, "too far away", "Distance motivated the founders");
    live.fact(id, 4, "a library", "Ben thinks it was a library");
    // At Stop the agent can qualify an account without changing its source.
    let mut qualify = replace;
    qualify["text"] = json!("Ada says they founded a school");
    assert_eq!(statuses(&live.board(json!([qualify]))), ["ok"]);
    let reply = live.board(
        json!([{"op":"add_fact","topic_id":other,"kind":"observation",
        "turn_id":4,"quote":"a library","text":"Library"}]),
    );
    assert_eq!(statuses(&reply), ["locked"]);
    assert_eq!(json!(live.topics.topics[1]), deferred);
    let state = live.call(spec::GET_STATE, json!({"topic_id":id}));
    let item = &state["topics"][0];
    assert_eq!(item["summary"], refresh["summary"]);
    assert_eq!(item["facts"].as_array().unwrap().len(), 3);
    assert_eq!(item["facts"][0]["text"], "Ada says they founded a school");
    assert_eq!(item["facts"][2]["turn_id"], 4);
}

#[gpui_kit::test]
fn topic_history_separates_replacements_across_joins_and_reopen(cx: &mut gpui_kit::TestAppContext) {
    use crate::desktop::{
        A, Tab,
        tests::{Fixture, ID},
    };
    use crate::store;
    use gpui_kit::test::TestWindowExt;
    let mut live = aligned(&[
        "We found a beam",
        "at Hill Fort",
        "dating to 941.",
        "Correction, 943.",
        "I withdraw that correction. It was 941.",
        "The gate faces east.",
    ]);
    let made =
        live.board(json!([{"op":"create_topic","title":"Excavation","summary":"Site unknown"}]));
    let topic = made["results"][0]["topic_id"].as_str().unwrap();
    let id = live.fact(topic, 1, "a beam", "Site unknown");
    for (turn, quote, text) in [
        (2, "Hill Fort", "Hill Fort, date unknown"),
        (3, "941", "Hill Fort, 941"),
        (4, "943", "Hill Fort, 943"),
        (5, "It was 941", "Hill Fort, 941 confirmed"),
    ] {
        let reply = live.board(
            json!([{"op":"add_fact","topic_id":topic,"kind":"observation",
            "turn_id":turn,"text":text,"quote":quote,"replaces_entry_id":id}]),
        );
        assert_eq!(reply["results"][0]["entry_id"], id, "{reply}");
        assert_eq!(live.topic(topic).related.len(), 1);
        assert_eq!(live.topic(topic).related[0].turn_id, turn);
    }
    live.fact(topic, 6, "gate faces east", "East gate");
    let base = live.rev("transcript_rev");
    let join = boundary(&[1, 2, 3], &["We found a beam at Hill Fort dating to 941."]);
    let withdrawal = boundary(
        &[4, 5],
        &["Correction, 943. I withdraw that correction. It was 941."],
    );
    let reply = live.call(
        spec::TRANSCRIPT,
        json!({"base_rev":base,"ops":[join,withdrawal]}),
    );
    assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
    let f = Fixture::new(cx, true);
    f.resize(cx, 1240., 1120.);
    let dir = cx.update(|cx| f.entity().read(cx).backend.root.join(ID));
    store::recover_transcript(&dir, &live.transcript).unwrap();
    store::save_turns(&dir, &live.rows).unwrap();
    store::save_topics(&dir, &live.topics).unwrap();
    let saved = store::topics(&dir).unwrap();
    let item = &saved.topics[0];
    assert_eq!(item.related.len(), 2);
    assert_eq!(
        item.fields["timeline"][3]["revisions"],
        json!([{"entry_id":id,"text":"Hill Fort, 943"}])
    );
    assert_eq!(item.fields["timeline"][3]["quote"], "943");
    for recording in [true, false] {
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.sidebar = false;
                v.recording = recording;
                if recording {
                    v.begin_session();
                    v.prefs.analysis = true;
                    v.ui.no_hints = true;
                    v.update_captions(live.transcript.clone(), live.rows.clone(), cx);
                    v.topics = live.topics.clone();
                } else {
                    v.click(A::Open(ID.into()), w, cx);
                }
                cx.notify();
            });
        });
        f.until(cx, |v| v.pending == 0);
        f.run(cx, |entity, w, cx| {
            if !recording {
                entity.update(cx, |v, cx| v.click(A::Tab(Tab::Topics), w, cx));
                w.render_frame(cx);
            }
            assert_eq!(
                w.find("topic-fact-0-0").label(),
                Some("Hill Fort, 941 confirmed")
            );
            assert_eq!(w.find("topic-fact-0-1").label(), Some("East gate"));
            let activate = |target: &str, w: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
                for _ in 0..100 {
                    if w.find(target.to_owned()).focused() == Some(true) {
                        break;
                    }
                    w.focus_next(cx);
                    w.render_frame(cx);
                }
                assert_eq!(w.find(target.to_owned()).focused(), Some(true), "{target}");
                w.press("enter", cx);
                w.render_frame(cx);
            };
            activate("TopicHistory(0)", w, cx);
            for (key, text) in [
                (
                    "earlier-1-0",
                    "Earlier version · 00:00–00:01 · Site unknown",
                ),
                (
                    "earlier-1-1",
                    "Earlier version · 00:01–00:02 · Hill Fort, date unknown",
                ),
                (
                    "earlier-1-2",
                    "Earlier version · 00:02–00:03 · Hill Fort, 941",
                ),
                (
                    "earlier-4-0",
                    "Earlier version · 00:03–00:04 · Hill Fort, 943",
                ),
                ("current-4", "Hill Fort, 941 confirmed"),
                ("current-6", "East gate"),
            ] {
                assert_eq!(w.find(format!("topic-0/{key}")).label(), Some(text));
            }
            assert!(w.find_all("topic-0/current-1").is_empty());
            activate(&format!(r#"TopicQuote("{topic}", 1)"#), w, cx);
            assert_eq!(
                w.find("topic-0/earlier-1-1").label(),
                Some("Earlier version · 00:01–00:02 · Hill Fort, date unknown\n“Hill Fort”")
            );
            assert_eq!(w.find_all("quote-0-1").len(), 1);
            entity.update(cx, |v, cx| {
                v.click(A::Later(0), w, cx);
                assert!(matches!(v.topics.topics[0].status, TopicStatus::Deferred));
                v.click(A::UndoTopic, w, cx);
                let restored = &v.topics.topics[0];
                assert!(matches!(restored.status, TopicStatus::Open));
                assert_eq!(restored.fields["timeline"], item.fields["timeline"]);
                assert_eq!(restored.related[0].turn_id, 5);
            });
        });
    }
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
fn timeline_citations_measure_only_the_supporting_physical_caption() {
    use crate::{
        desktop::{assistant::agent_turns, citations::Citations, render_details},
        store,
    };
    let mut live = aligned(&["Eastern lot.", "The area is", "410 square metres."]);
    for (row, (start, end)) in
        live.rows
            .iter_mut()
            .zip([(111_000, 118_000), (125_000, 129_960), (130_350, 137_120)])
    {
        row.span = Some(store::TurnSpan {
            start,
            end,
            source: 1,
        });
    }
    let base = live.rev("transcript_rev");
    let join = boundary(&[1, 2, 3], &["Eastern lot. The area is 410 square metres."]);
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":[join]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    let base = live.rev("transcript_rev");
    let correction = json!({"op":"correct","turn_id":1,"heard":"410","likely":"420","reason":"Audio","confidence":0.99});
    let reply = live.call(
        spec::TRANSCRIPT,
        json!({"base_rev":base,"ops":[correction]}),
    );
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    let saved = live.rows.clone();
    let document = agent_turns(&live.transcript, &live.rows);
    assert_eq!(
        document[0]["meeting_spans"],
        json!([
            [1, 111000, 118000],
            [2, 125000, 129960],
            [3, 130350, 137120]
        ])
    );
    assert_eq!(document[2]["hidden"], true);
    assert!(document[2].get("meeting_spans").is_none());
    // The full caption starts 19.35 seconds early. The selected contributor
    // contains the number with 350 ms of rounding before and 880 ms after.
    let marker = "[[t1:420 square metres]] · Ada measured the eastern lot.";
    let expected = "02:10–02:18 · 420 square metres · Ada measured the eastern lot.";
    let details = json!({"op":"upsert_section","layer":"details","section_id":"lot","heading":"Survey","markdown":marker});
    let reply = note(
        &mut live,
        0,
        json!([
            {"op":"set_tldr","markdown":"Survey complete."},
            section("Area", "The eastern lot is ready."), details
        ]),
    );
    assert_eq!(statuses(&reply), ["ok", "ok", "ok"]);
    let patched = live.engine.note.summary();
    let whole = patched.replace(expected, marker);
    let rendered = render_details(&whole, &live.transcript, &live.rows);
    assert_eq!(rendered, patched);
    let (overview, evidence) = store::note_parts(&rendered);
    assert_eq!(
        store::note_layers(overview),
        (
            "## TL;DR\n\nSurvey complete.",
            "### Area\n\nThe eastern lot is ready."
        )
    );
    assert_eq!(evidence, format!("### Survey\n\n{expected}"));
    let sources = Citations::new(&live.rows);
    assert_eq!(
        sources.details("[[t3:410]]", &live.transcript),
        "410 (02:10–02:18)"
    );
    assert_eq!(
        sources.details("[[t1:area is 420]]", &live.transcript),
        "area is 420 (02:05–02:18)"
    );
    assert_eq!(sources.details("[[t2:420]]", &live.transcript), "420");
    assert_eq!(live.rows, saved);
    assert_eq!(live.rows[2].raw_text, "410 square metres.");

    // Saving a manual change to the joined row and undoing it preserves
    // the original contributor and the separately generated note.
    use crate::quality::{Action, Archive};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    store::save(
        dir,
        &store::Meeting {
            id: crate::desktop::tests::ID.into(),
            duration: 138000,
            title: "Survey".into(),
            language: "en".into(),
            ..Default::default()
        },
    )
    .unwrap();
    std::fs::write(dir.join("transcript.txt"), &live.transcript).unwrap();
    store::save_turns(dir, &live.rows).unwrap();
    std::fs::write(dir.join("summary.md"), &patched).unwrap();
    let mut archive = Archive::load(dir, &live.transcript, 138000, "en").unwrap();
    let before = archive.clone();
    archive
        .edit(Action::Edit {
            id: 0,
            text: "Eastern lot. The area is 425 square metres.".into(),
        })
        .unwrap();
    archive.commit(dir, &before, &live.transcript).unwrap();
    let edited = store::document(dir).unwrap();
    assert_eq!(
        Citations::new(&edited.turns).details("[[t1:425]]", &edited.transcript),
        "425 (02:10–02:18)"
    );
    let mut archive = Archive::load(dir, &edited.transcript, 138000, "en").unwrap();
    let before = archive.clone();
    archive.edit(Action::Undo).unwrap();
    archive.commit(dir, &before, &edited.transcript).unwrap();
    let restored = store::export(dir).unwrap();
    assert_eq!(restored.transcript, live.transcript);
    assert_eq!(restored.turns[2].raw_text, "410 square metres.");
    assert_eq!(
        Citations::new(&restored.turns).details(marker, &restored.transcript),
        expected
    );
    let export = std::fs::read_to_string(dir.join("Minuta.md")).unwrap();
    assert!(export.contains(&patched) && export.contains("420 square metres."));
    assert!(!export.contains("[[t"));
}

#[test]
fn timeline_citations_use_meeting_offsets_and_avoid_guessing_missing_ends() {
    use crate::{desktop::citations::Citations, live};
    let temp = tempfile::tempdir().unwrap();
    let feed = live::Captions::resume(String::new(), 3_650_000);
    live::complete(&feed, temp.path(), 1, 8_050, "Panel description").unwrap();
    let mut c = feed.lock().unwrap();
    c.audio_file = "part-two.wav".into();
    c.spans.insert((8050, 1), (12_000, 3950));
    let mut rows = c.turns();
    let transcript = c.transcript();
    let token = format!("[[t{}:Panel description]]", rows[0].turn_id);
    let render = |rows: &[TranscriptTurn]| Citations::new(rows).details(&token, &transcript);
    // The second WAV starts at 60:50. Neither the local 00:08 nor the
    // visible 60:58 is an end time.
    assert_eq!(render(&rows), "Panel description (60:58–61:02)");
    rows[0].span.as_mut().unwrap().end = 0;
    assert_eq!(render(&rows), "Panel description (60:58)");
    rows[0].span = None;
    assert_eq!(render(&rows), "Panel description (60:58)");
    rows[0].private_audio = true;
    assert_eq!(render(&rows), "");
    let live = repeated_agreement("Yes.");
    let sources = Citations::new(&live.rows);
    assert_eq!(
        sources.details("[[t2:Agreed.]]", &live.transcript),
        "Agreed."
    );
    assert_eq!(
        sources.details("[[t1:Agreed.]]", &live.transcript),
        "Agreed. (00:01–00:02)"
    );
}

#[test]
fn timeline_citations_keep_independent_cuts_through_overlay_corrections() {
    use crate::desktop::citations::Citations;
    for (input, edits, markers) in [
        (
            ["We orderd forty", "trays of salmon", "for Fridy noon"],
            vec![("orderd", "ordered"), ("Fridy", "Friday")],
            ["We ordered", "salmon", "Friday noon"],
        ),
        (
            ["We ordered 40", "trays of salmon", "for Friday noon"],
            vec![("40", "400")],
            ["400", "trays", "noon"],
        ),
    ] {
        let mut live = aligned(&input);
        let mut ops = vec![boundary(&[1, 2, 3], &[&input.join(" ")])];
        for (heard, likely) in edits {
            ops.push(json!({"op":"correct","turn_id":1,"heard":heard,"likely":likely,"confidence":0.99,"reason":"Audio"}));
        }
        let base = live.rev("transcript_rev");
        let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":ops}));
        assert_eq!(reply["status"], "ok", "{reply}");
        let sources = Citations::new(&live.rows);
        for (quote, expected) in
            markers
                .into_iter()
                .zip(["00:00–00:01", "00:01–00:02", "00:02–00:03"])
        {
            assert_eq!(
                sources.details(&format!("[[t1:{quote}]]"), &live.transcript),
                format!("{quote} ({expected})")
            );
        }
        assert_eq!(
            sources
                .meeting_spans(&live.rows[0])
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            3
        );
        live.rows[0].edit_wording("Changed the order completely for Friday noon".into());
        let sources = Citations::new(&live.rows);
        assert_eq!(
            sources.details("[[t1:Changed]]", &live.transcript),
            "Changed (≈00:00)"
        );
    }
}

#[test]
fn timeline_citations_abstain_when_insertions_touch_a_join() {
    for (edits, inserted, phrase) in [
        (vec![("ten", "ten thousand")], "thousand", "ten thousand"),
        (vec![("ten", "ten more")], "more", "ten more"),
        (vec![("trays", "brown trays")], "brown", "brown trays"),
        (vec![("trays", "red trays")], "red", "red trays"),
        (
            vec![("ten", "ten trays…"), ("of salmon", "salmon")],
            "trays…",
            "ten trays…",
        ),
        (
            vec![("trays", "…ten trays"), ("We ordered", "Ordered")],
            "…ten",
            "…ten trays",
        ),
        (
            vec![("ten", "ten thousand"), ("trays of", "trays")],
            "thousand",
            "ten thousand",
        ),
        (
            vec![("We ordered", "Ordered"), ("trays", "brown trays")],
            "brown",
            "brown trays",
        ),
    ] {
        let mut live = aligned(&["We ordered ten", "trays of salmon"]);
        let base = live.rev("transcript_rev");
        let join = boundary(&[1, 2], &["We ordered ten trays of salmon"]);
        let mut ops = vec![join];
        for (heard, likely) in edits {
            ops.push(
                json!({"op":"correct","turn_id":1,"heard":heard,"likely":likely,
                "confidence":0.99,"reason":"Audio"}),
            );
        }
        let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":ops}));
        assert_eq!(statuses(&reply), vec!["ok"; ops.len()], "{reply}");
        let sources = crate::desktop::citations::Citations::new(&live.rows);
        let lines = live.transcript.lines().collect::<Vec<_>>();
        for quote in [inserted, phrase] {
            assert_eq!(
                sources.interval(1, quote, &lines).unwrap().label(),
                "≈00:00",
                "{quote}"
            );
        }
        assert!(sources.meeting_spans(&live.rows[0]).is_none());
    }
}

#[test]
fn timeline_citations_ignore_public_closers_after_a_broken_marker() {
    let mut live = aligned(&["Private excerpt"]);
    live.rows[0].private_audio = true;
    let sources = crate::desktop::citations::Citations::new(&live.rows);
    for (private, public) in [
        ("Private excerpt", "\n\n- Keep the literal `]]` here."),
        ("Hidden", "\n\nPublic one\n\nPublic two a]] end"),
        ("Hidden", "\n### Header\nPublic a]] end"),
        ("Hidden", "\n<!-- minuta:details -->\nPublic a]] end"),
        ("Hidden", "\n<!-- minuta:note -->\nPublic a]] end"),
        ("Private excerpt", "Keep ``a ` ]]`` here."),
    ] {
        let body = format!("Before [[t1:{private} {public}");
        let mut errors = Vec::new();
        let rendered = sources.render_generated(&body, &live.transcript, true, &mut errors);
        assert_eq!(rendered, format!("Before {public}"), "{body}");
        assert_eq!(errors, [json!({"turn_id":1,"quote":"","malformed":true})]);
    }
}

#[test]
fn timeline_citations_use_measured_parent_for_uneven_speaker_parts() {
    let mut live = aligned(&["A long and rapidly spoken first sentence. Yes."]);
    live.transcript = live.transcript.replace("Ada", "Speaker 1 (?)");
    live.voice_choices = json!([[1, null], [2, null]]);
    live.rows[0].span.as_mut().unwrap().end = 10_000;
    let base = live.rev("transcript_rev");
    let split = split_turn(1, "A long and rapidly spoken first sentence.", "Yes.");
    let result = live.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":[split]}));
    assert_eq!(statuses(&result), ["ok"], "{result}");
    assert!(live.rows[0].dialogue[1].start > 8_000);
    let sources = crate::desktop::citations::Citations::new(&live.rows);
    for quote in ["first sentence", "Yes."] {
        assert_eq!(
            sources.details(&format!("[[t1:{quote}]]"), &live.transcript),
            format!("{quote} (00:00–00:10)")
        );
    }
}

#[test]
fn timeline_citations_cover_out_of_order_question_sources() {
    let live = aligned(&["Who", "brings", "the", "rice?"]);
    let lines = live.transcript.lines().collect::<Vec<_>>();
    let sources = crate::desktop::citations::Citations::new(&live.rows);
    let proofs = [3, 1, 4, 2].map(|id| json!({"turn_id":id,"quote":live.rows[id-1].visible()}));
    assert_eq!(
        sources.question_interval(&proofs, &lines).unwrap().label(),
        "00:00–00:04"
    );
    for pos in 0..=proofs.len() {
        let mut partial = proofs.to_vec();
        partial.insert(pos, json!({"turn_id":99,"quote":"lost"}));
        assert_eq!(
            sources.question_interval(&partial, &lines).unwrap().label(),
            "≈00:00–00:04"
        );
        assert!(
            sources
                .question_interval(&partial[pos..=pos], &lines)
                .is_none()
        );
    }
    let mut rows = live.rows.clone();
    rows[0].private_audio = true;
    let sources = crate::desktop::citations::Citations::new(&rows);
    assert_eq!(
        sources.question_interval(&proofs, &lines).unwrap().label(),
        "≈00:01–00:04"
    );
}

#[test]
fn timeline_citations_withhold_partial_private_readings() {
    for (reading, fragment) in [
        ("The access code is 4821.", "The access code is 4821"),
        (
            "We pay Ada ten thousand dollars",
            "We will pay Ada ten thousand dollars",
        ),
        (
            "We pay Ada ten thousand dollars",
            "We pay Ada ten, thousand dollars",
        ),
        (
            "We pay Ada ten thousand dollars",
            "We pay **Ada** ten thousand dollars",
        ),
        (
            "We pay Ada ten thousand dollars",
            "We pay Ada 10 000 dollars",
        ),
    ] {
        let mut live = aligned(&[reading, "Shared"]);
        live.rows[0].private_audio = true;
        let sources = crate::desktop::citations::Citations::new(&live.rows);
        for (next, expected) in [
            ("\n\n- Public item\n### Next", "\n\n- Public item\n### Next"),
            (" [[t2:Shared]] today.", "Shared (00:01–00:02) today."),
        ] {
            let body = format!("Before [[t1:{fragment}{next}");
            assert_eq!(
                sources.details(&body, &live.transcript),
                format!("Before {expected}"),
                "{body}"
            );
        }
    }
}

#[test]
fn timeline_citations_balance_changed_private_wikilinks() {
    let mut live = aligned(&["We pay Ada ten thousand dollars"]);
    live.rows[0].private_audio = true;
    let sources = crate::desktop::citations::Citations::new(&live.rows);
    for link in ["[[Ada]]", "[[Ada|A.]]", "[[Ada]] and [[Ben]]"] {
        let body = format!("A [[t1:We will pay {link} ten thousand dollars]] B");
        let mut errors = Vec::new();
        let rendered = sources.render_generated(&body, &live.transcript, true, &mut errors);
        assert_eq!(rendered, "A  B");
        assert_eq!(errors, [json!({"turn_id":1,"quote":""})]);
    }
}

#[test]
fn timeline_citations_protect_fragments_across_reflow_and_reading_changes() {
    use crate::store;
    let mut live = aligned(&[
        "We pay Ada ten",
        "We pay Ada ten thousand dollars",
        "Shared",
    ]);
    live.rows[0].private_audio = true;
    live.transcript = live
        .transcript
        .replace("[00:01] Ada", &format!("[00:01] {}", crate::live::MUTED));
    let rev = live.rev("transcript_rev");
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[
        {"op":"correct","turn_id":1,"heard":"ten","likely":"ten thousand dollars","confidence":0.99,"reason":"Audio"}
    ]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    store::save(
        dir,
        &store::Meeting {
            id: crate::desktop::tests::ID.into(),
            title: "Survey".into(),
            language: "en".into(),
            ..Default::default()
        },
    )
    .unwrap();
    for row in &mut live.rows[..2] {
        row.prior_evidence
            .push("They pay Ada ten million dollars".into());
    }
    std::fs::write(dir.join("transcript.txt"), &live.transcript).unwrap();
    store::save_turns(dir, &live.rows).unwrap();
    for id in [1, 2] {
        for (marker, public) in [
            (
                "We will pay **Ada** 10 000 dollars\n- Public item",
                "- Public item",
            ),
            ("We will pay [[Ada|A.]] ten thousand dollars]] B", " B"),
            ("We pay Ada\n\nten thousand dollars]] B", " B"),
            ("We pay Ada\r\n\r\nten thousand dollars]] B", " B"),
            ("We pay [[Ada]] ten thousand]] B", " B"),
            ("We pay [[Ada ten]] thousand]] B", " B"),
            ("pay Ada ten\n\nthousand]] B", " B"),
            (
                "Hidden fragment\n1. Public item\n### Next",
                "1. Public item\n### Next",
            ),
            (
                "pay Ada\n\nten million\n\nPublic [[Notes]] page.",
                "Public [[Notes]] page.",
            ),
            (
                "We pay Ada ten thousand\n\nPublic paragraph",
                "Public paragraph",
            ),
            (
                "pay Ada\n\nten thousand\n- Public one\n- Public two\n### Next\nPublic three\n\nlast",
                "- Public one\n- Public two\n### Next\nPublic three\n\nlast",
            ),
            (
                "We pay Ada\n- Public one\n- Public two\n### Next\nPublic three\n\nlast",
                "- Public one\n- Public two\n### Next\nPublic three\n\nlast",
            ),
        ] {
            let body = format!("Before [[t{id}:{marker}\n[[t3:Shared]] today.");
            let rev = live.rev("note_rev");
            let reply = note(
                &mut live,
                rev,
                json!([{"op":"upsert_section","layer":"details","heading":"Survey","section_id":"lot","markdown":body}]),
            );
            assert_eq!(reply["status"], "ok", "{reply}");
            let receipt = &reply["results"][0]["unresolved_sources"][0];
            assert_eq!(receipt["turn_id"], id);
            assert_eq!(receipt["quote"], "");
            if !marker.contains("]] B") {
                assert_eq!(receipt["malformed"], true, "{reply}");
            }
            let whole = format!(
                "## TL;DR\n\nDone\n\n<!-- minuta:note -->\n\nOverview\n\n<!-- minuta:details -->\n\n{body}"
            );
            for saved in [
                live.engine.note.summary(),
                crate::desktop::render_details(&whole, &live.transcript, &live.rows),
            ] {
                std::fs::write(dir.join("summary.md"), &saved).unwrap();
                store::export(dir).unwrap();
                let export = std::fs::read_to_string(dir.join("Minuta.md")).unwrap();
                let generated = export
                    .split_once(crate::i18n::current().heading())
                    .unwrap()
                    .0;
                assert!(
                    generated.contains("Before")
                        && generated.contains(public)
                        && generated.contains("Shared (00:02–00:03) today."),
                    "{generated}"
                );
                for private in [
                    "We", "will", "pay", "Ada", "10 000", "ten", "thousand", "million", "dollars",
                    "Hidden", "[[t",
                ] {
                    assert!(
                        !generated.contains(private) && !reply.to_string().contains(private),
                        "{generated} {reply}"
                    );
                }
            }
        }
    }
}

#[test]
fn timeline_citations_keep_spelling_fixes_exact_beside_repeated_words() {
    for (input, heard, likely, quotes) in [
        (
            ["We ordered ten", "the trays of the samon"],
            "samon",
            "salmon",
            ["ordered", "trays", "salmon"],
        ),
        (
            ["Ada orderd the", "trays for the team"],
            "orderd",
            "ordered",
            ["ordered", "trays", "team"],
        ),
    ] {
        let mut live = aligned(&input);
        let rev = live.rev("transcript_rev");
        let join = boundary(&[1, 2], &[&input.join(" ")]);
        let reply = live.call(spec::TRANSCRIPT,json!({"base_rev":rev,"ops":[join,
            {"op":"correct","turn_id":1,"heard":heard,"likely":likely,"confidence":0.99,"reason":"Audio"}]}));
        assert_eq!(statuses(&reply), ["ok", "ok"], "{reply}");
        let sources = crate::desktop::citations::Citations::new(&live.rows);
        let lines = live.transcript.lines().collect::<Vec<_>>();
        for (quote, expected) in
            quotes
                .into_iter()
                .zip(["00:00–00:01", "00:01–00:02", "00:01–00:02"])
        {
            assert_eq!(
                sources.interval(1, quote, &lines).unwrap().label(),
                expected,
                "{quote}"
            );
        }
    }
}

#[test]
fn timeline_citations_inherit_ambiguous_anchors_when_a_join_grows() {
    let mut live = aligned(&["We ordered ten", "trays of salmon", "for dinner"]);
    replace_join_anchor(
        &mut live,
        boundary(&[1, 2], &["We ordered ten trays of salmon"]),
    );
    let time = |live: &Live, quote| {
        let sources = crate::desktop::citations::Citations::new(&live.rows);
        let lines = live.transcript.lines().collect::<Vec<_>>();
        sources.interval(1, quote, &lines).unwrap().label()
    };
    assert_eq!(time(&live, "trays"), "≈00:00");
    let base = live.rev("transcript_rev");
    let text = format!("{} for dinner", live.rows[0].visible());
    let join = boundary(&[1, 3], &[&text]);
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":[join]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert_eq!(time(&live, "trays"), "≈00:00");
    assert_eq!(time(&live, "dinner"), "00:02–00:03");
}

#[test]
fn timeline_citations_check_archived_anchors_with_multiple_visible_rows() {
    let mut live = aligned(&["We ordered ten", "trays of salmon now", "and left"]);
    replace_join_anchor(
        &mut live,
        boundary(
            &[1, 2, 3],
            &["We ordered ten trays of salmon", "now and left"],
        ),
    );
    let sources = crate::desktop::citations::Citations::new(&live.rows);
    let lines = live.transcript.lines().collect::<Vec<_>>();
    assert_eq!(
        sources.interval(1, "trays", &lines).unwrap().label(),
        "≈00:00"
    );
    assert_eq!(
        sources.interval(2, "left", &lines).unwrap().label(),
        "00:02–00:03"
    );
}

fn replace_join_anchor(live: &mut Live, join: Value) {
    let rev = live.rev("transcript_rev");
    let reply = live.call(spec::TRANSCRIPT,json!({"base_rev":rev,"ops":[join,
        {"op":"correct","turn_id":1,"heard":"ten","likely":"ten trays…","confidence":0.99,"reason":"Audio"},
        {"op":"correct","turn_id":1,"heard":"trays of","likely":"boxes of","confidence":0.99,"reason":"Audio"}]}));
    assert_eq!(statuses(&reply), ["ok"; 3], "{reply}");
}

#[test]
fn timeline_citations_reject_replaced_anchors_across_archived_readings() {
    let mut live = aligned(&["We ordered ten", "trays of salmon"]);
    let join = boundary(&[1, 2], &["We ordered ten trays of salmon"]);
    replace_join_anchor(&mut live, join);
    // The correction tool trims literal overlaps. Check the same archive
    // without the ellipsis too, as after a direct edit of the joined row.
    let mut plain = live.rows.clone();
    for text in &mut plain[0].prior_evidence {
        text.retain(|c| c != '…');
    }
    plain[0]
        .resegment
        .as_mut()
        .unwrap()
        .text
        .retain(|c| c != '…');
    for rows in [&live.rows, &plain] {
        let sources = crate::desktop::citations::Citations::new(rows);
        let lines = live.transcript.lines().collect::<Vec<_>>();
        for quote in ["trays", "ten trays"] {
            assert_eq!(
                sources.interval(1, quote, &lines).unwrap().label(),
                "≈00:00",
                "{quote}"
            );
        }
        assert!(sources.meeting_spans(&rows[0]).is_none());
    }
}

#[test]
fn timeline_citations_keep_attached_words_and_units_together() {
    let live = aligned(&["Ada invoice 5 20 C faktur 百万円"]);
    let sources = crate::desktop::citations::Citations::new(&live.rows);
    for (quote, suffix) in [
        ("Ada", "'s"),
        ("Ada", "’s"),
        ("invoice", "s"),
        ("5", "kg"),
        ("5", "ms"),
        ("5", "€"),
        ("20", "th"),
        ("5", "°C"),
        ("5", "x"),
        ("C", "++"),
        ("faktur", "ami"),
    ] {
        let body = format!("Use [[t1:{quote}]]{suffix} today.");
        let expected = format!("Use 00:00–00:01 · {quote}{suffix} today.");
        assert_eq!(sources.details(&body, &live.transcript), expected);
        assert_eq!(
            crate::desktop::render_details(&body, &live.transcript, &live.rows),
            expected
        );
    }
    assert_eq!(
        sources.details("予算は[[t1:百万円]]です。", &live.transcript),
        "予算は百万円 (00:00–00:01)です。"
    );
    assert_eq!(
        sources.details("**[[t1:Ada]]**.", &live.transcript),
        "**Ada (00:00–00:01)**."
    );
    assert_eq!(
        sources.details("[[t1:Ada]]’", &live.transcript),
        "Ada (00:00–00:01)’"
    );
}

#[test]
fn timeline_citations_keep_nonbreaking_currency_suffixes_with_numbers() {
    let live = aligned(&["500", "Approved"]);
    let sources = crate::desktop::citations::Citations::new(&live.rows);
    for gap in ['\u{202f}', '\u{a0}'] {
        for currency in ['€', '$', '£', '¥'] {
            let body = format!("[[t1:500]]{gap}{currency}");
            assert_eq!(
                sources.details(&body, &live.transcript),
                format!("00:00–00:01 · 500{gap}{currency}")
            );
        }
        let body = format!("[[t2:Approved]]{gap}€");
        assert_eq!(
            sources.details(&body, &live.transcript),
            format!("Approved (00:01–00:02){gap}€")
        );
    }
    assert_eq!(
        sources.details("[[t1:500]] €", &live.transcript),
        "500 (00:00–00:01) €"
    );
}

#[test]
fn timeline_citations_keep_grouped_amounts_together() {
    let live = aligned(&["500", "Approved"]);
    let sources = crate::desktop::citations::Citations::new(&live.rows);
    for amount in ["$1,500.75", "$1,234,500.75", "1.500,75", "1\u{202f}500,75"] {
        let body = format!("Paid {} today.", amount.replace("500", "[[t1:500]]"));
        let expected = format!("Paid 00:00–00:01 · {amount} today.");
        assert_eq!(sources.details(&body, &live.transcript), expected);
        assert_eq!(
            crate::desktop::render_details(&body, &live.transcript, &live.rows),
            expected
        );
    }
    assert_eq!(
        sources.details("[[t2:Approved]],[[t1:500]].75", &live.transcript),
        "Approved (00:01–00:02), 00:00–00:01 · 500.75"
    );
}

#[test]
fn timeline_citations_wrapped_private_markers_stay_out_of_saved_exports() {
    use crate::store;
    let mut live = aligned(&["Private excerpt", "Muted excerpt", "Shared"]);
    live.rows[0].private_audio = true;
    live.transcript = live
        .transcript
        .replace("[00:01] Ada", &format!("[00:01] {}", crate::live::MUTED));
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    store::save(
        dir,
        &store::Meeting {
            id: crate::desktop::tests::ID.into(),
            title: "Survey".into(),
            language: "en".into(),
            ..Default::default()
        },
    )
    .unwrap();
    std::fs::write(dir.join("transcript.txt"), &live.transcript).unwrap();
    store::save_turns(dir, &live.rows).unwrap();
    for (id, excerpt) in [(1, "Private excerpt"), (2, "Muted excerpt")] {
        let body = format!(
            "Before [[t{id}:\n{excerpt}\n[[t3:Shared]] today.\nNext [[t{id}:Hidden\r\ncanary\r\n\r\nPublic [[Notes]] page.\nLast [[t{id}:{} · public words [[t3:Shared]] here.",
            excerpt.replace(' ', "\n")
        );
        let rev = live.rev("note_rev");
        let reply = note(
            &mut live,
            rev,
            json!([{
                "op":"upsert_section","layer":"details","heading":"Survey","section_id":"lot","markdown":body
            }]),
        );
        assert_eq!(reply["status"], "ok", "{reply}");
        let errors = reply["results"][0]["unresolved_sources"]
            .as_array()
            .unwrap();
        assert_eq!(errors.len(), 3);
        assert!(
            errors
                .iter()
                .all(|e| e["turn_id"] == id && e["quote"] == "")
        );
        assert!(!reply.to_string().contains("canary") && !reply.to_string().contains(excerpt));
        let whole = format!(
            "## TL;DR\n\nUpdate.\n\n<!-- minuta:note -->\n\n### Site\n\nShared.\n\n<!-- minuta:details -->\n\n### Survey\n\n{body}"
        );
        for saved in [
            live.engine.note.summary(),
            crate::desktop::render_details(&whole, &live.transcript, &live.rows),
        ] {
            std::fs::write(dir.join("summary.md"), &saved).unwrap();
            store::export(dir).unwrap();
            let export = std::fs::read_to_string(dir.join("Minuta.md")).unwrap();
            assert!(
                export.contains(&saved) && !export.contains("canary") && !export.contains("Hidden"),
                "{export}"
            );
            // The archive appends the original transcript independently.
            assert_eq!(export.matches(excerpt).count(), 1, "{export}");
            assert!(
                !saved.contains("excerpt") && !saved.contains("[[t"),
                "{saved}"
            );
            assert!(
                saved.contains("Before \nShared (00:02–00:03) today.")
                    && saved.contains("Public [[Notes]] page.")
                    && saved.contains("public words Shared (00:02–00:03) here."),
                "{saved}"
            );
        }
    }
}

#[test]
fn timeline_citations_redact_private_markers_before_recovery_and_receipts() {
    let mut live = aligned(&["Private excerpt", "Muted excerpt", "Shared"]);
    live.rows[0].private_audio = true;
    live.transcript = live
        .transcript
        .replace("[00:01] Ada", &format!("[00:01] {}", crate::live::MUTED));
    for (id, excerpt) in [(1, "Private excerpt"), (2, "Muted excerpt")] {
        let body = format!(
            "Public [[t{id}:{excerpt}]]\nSafe [[t{id}:{excerpt}\n[[t3:Shared]] again.\nNext [[t{id}:{excerpt} [[t3:Shared]] today.\nAnother [[t {id}:{excerpt}]]"
        );
        let rev = live.rev("note_rev");
        let reply = note(
            &mut live,
            rev,
            json!([{
                "op":"upsert_section","layer":"details","heading":"Survey","section_id":"lot","markdown":body
            }]),
        );
        assert_eq!(reply["status"], "ok", "{reply}");
        assert_eq!(
            reply["results"][0]["unresolved_sources"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        assert!(!reply.to_string().contains(excerpt));
        for rendered in [
            live.engine.note.render(),
            crate::desktop::render_details(&body, &live.transcript, &live.rows),
        ] {
            assert!(
                !rendered.contains(excerpt) && !rendered.contains("[[t"),
                "{rendered}"
            );
            assert!(rendered.contains("Public \nSafe \nShared (00:02–00:03) again.\nNext Shared (00:02–00:03) today.\nAnother"), "{rendered}");
            assert!(!rendered.contains("00:00") && !rendered.contains("00:01"));
        }
    }
}

#[test]
fn timeline_citations_report_malformed_sources_in_note_receipts() {
    let mut live = aligned(&["Survey complete"]);
    let reply = note(
        &mut live,
        0,
        json!([{
            "op":"upsert_section","layer":"details","heading":"Survey","section_id":"lot",
            "markdown":"- [[t1]] · Ada measured it.\n- [[t1:]] · Check.\n- [[t:No ID]]\n- [[t1:Unclosed text\n- [[t1:Broken [[t1:Survey complete]]"
        }]),
    );
    let errors = reply["results"][0]["unresolved_sources"]
        .as_array()
        .unwrap();
    assert_eq!(errors.len(), 5, "{reply}");
    assert_eq!(errors[0], json!({"turn_id":1,"quote":""}));
    assert_eq!(errors[0], errors[1]);
    assert!(errors[2..].iter().all(|v| v["malformed"] == true));
    let text = live.engine.note.render();
    assert!(text.contains("- ≈00:00 · Ada measured it."), "{text}");
    assert!(
        !text.contains("[[t") && text.contains("No ID") && text.contains("Unclosed text"),
        "{text}"
    );
}

#[test]
fn timeline_citations_keep_adjacent_excerpts_with_their_own_times() {
    let live = aligned(&[
        "Ada agreed Yes five 百万円",
        "Ben agreed Approved six 金曜日",
        "Cleo agreed",
    ]);
    let sources = crate::desktop::citations::Citations::new(&live.rows);
    for (body, expected) in [
        (
            "[[t1:Ada agreed]][[t2:Ben agreed]][[t3:Cleo agreed]]",
            "Ada agreed (00:00–00:01) Ben agreed (00:01–00:02) Cleo agreed (00:02–00:03)",
        ),
        (
            "Budget approved [[t1:Yes]][[t2:Approved]].",
            "Budget approved Yes (00:00–00:01) Approved (00:01–00:02).",
        ),
        (
            "[[t1:five]],[[t2:six]]",
            "five (00:00–00:01), six (00:01–00:02)",
        ),
        (
            "- 予算は[[t1:百万円]]で、期限は[[t2:金曜日]]です。",
            "- 予算は百万円 (00:00–00:01)で、期限は金曜日 (00:01–00:02)です。",
        ),
        (
            "[[t1:five]][[t2:six]]-day plan",
            "five (00:00–00:01) 00:01–00:02 · six-day plan",
        ),
    ] {
        assert_eq!(sources.details(body, &live.transcript), expected);
        assert_eq!(
            crate::desktop::render_details(body, &live.transcript, &live.rows),
            expected
        );
    }
}

#[test]
fn timeline_citations_only_deduplicate_whole_excerpts() {
    let live = aligned(&["5 minutes or 500 units in three days", "寿司三つ"]);
    let sources = crate::desktop::citations::Citations::new(&live.rows);
    for (quote, statement) in [
        ("5", "10.5 minutes"),
        ("5", "5.5 minutes"),
        ("5", "5–10 minutes"),
        ("500", "1,500 units"),
        ("500", "1\u{202f}500 units"),
        ("three", "twenty-three days"),
        ("5", "Ada corrected the count to 5.5."),
    ] {
        let body = format!("- [[t1:{quote}]] — {statement}");
        assert_eq!(
            sources.details(&body, &live.transcript),
            format!("- 00:00–00:01 · {quote} — {statement}")
        );
    }
    assert_eq!(
        sources.details(
            "- [[t2:寿司三つ]] · Adaは寿司三つを注文した。",
            &live.transcript
        ),
        "- 00:01–00:02 · Adaは寿司三つを注文した。"
    );
}

#[test]
fn timeline_citations_keep_ranges_and_hyphenated_words_intact() {
    let live = aligned(&["5 minutes or three years", "Ada will send the invoice"]);
    let sources = crate::desktop::citations::Citations::new(&live.rows);
    for (input, expected) in [
        ("- [[t1:5]]–10 minutes", "- 00:00–00:01 · 5–10 minutes"),
        ("$[[t1:5]]–10 million", "00:00–00:01 · $5–10 million"),
        ("three-[[t1:years]]-old", "00:00–00:01 · three-years-old"),
        ("[[t1:5]].5 minutes", "00:00–00:01 · 5.5 minutes"),
        ("[[t1:5]]% share", "00:00–00:01 · 5% share"),
        ("[[t1:5]]\u{a0}% share", "00:00–00:01 · 5\u{a0}% share"),
        ("[[t1:5]]\u{202f}% share", "00:00–00:01 · 5\u{202f}% share"),
        ("It took [[t1:5]]!", "It took 5 (00:00–00:01)!"),
        ("Pay €[[t1:5]], please.", "Pay €5 (00:00–00:01), please."),
        (
            "- [[t1:three]]-year plan",
            "- 00:00–00:01 · three-year plan",
        ),
        ("- [[t1:5]] · Ada said 5.", "- 00:00–00:01 · Ada said 5."),
        ("- [[t1:5]] — Ada said 5.", "- 00:00–00:01 — Ada said 5."),
        ("- [[t1:5]] – 10 minutes", "- 00:00–00:01 · 5 – 10 minutes"),
        ("- [[t1:5]] - 10 minutes", "- 00:00–00:01 · 5 - 10 minutes"),
        ("- [[t1:5]] - 15 minutes", "- 00:00–00:01 · 5 - 15 minutes"),
        (
            "- [[t2:Ada will send the invoice]] — by Friday.",
            "- 00:01–00:02 · Ada will send the invoice — by Friday.",
        ),
        (
            "- [[t2:Ada will send the invoice]] · Ben objected.",
            "- 00:01–00:02 · Ada will send the invoice · Ben objected.",
        ),
    ] {
        assert_eq!(sources.details(input, &live.transcript), expected);
    }
}

#[test]
fn timeline_citations_keep_leading_facts_and_fill_only_details_timestamp_slots() {
    let mut live = aligned(&["420 square metres", "Ada will send the invoice"]);
    let body = "- [[t2:Ada will send the invoice]]\n- [[t1:420 square metres]] is the measured area.\n### [[t1:420 square metres]]\n- [[t9:Ben agreed]]\n1. **[[t1:420 square metres]]** · Ada measured 420 square metres.\n- Ada · [[t1:420 square metres]] · Ada measured 420 square metres.";
    let expected = "- Ada will send the invoice (00:01–00:02)\n- 420 square metres (00:00–00:01) is the measured area.\n### 420 square metres (00:00–00:01)\n- Ben agreed\n1. **00:00–00:01** · Ada measured 420 square metres.\n- Ada · 00:00–00:01 · Ada measured 420 square metres.";
    let reply = note(
        &mut live,
        0,
        json!([
            {"op":"set_title","title":"[[t2:Ada will send the invoice]]"},
            {"op":"set_tldr","markdown":"[[t1:420 square metres]] · Survey."},
            {"op":"upsert_section","layer":"note","heading":"Site","section_id":"lot","markdown":"[[t1:420 square metres]]"},
            {"op":"upsert_section","layer":"details","heading":"[[t1:420 square metres]]","section_id":"lot","markdown":body}
        ]),
    );
    assert_eq!(reply["status"], "ok", "{reply}");
    assert_eq!(
        reply["results"][3]["unresolved_sources"],
        json!([{"turn_id":9,"quote":"Ben agreed"}])
    );
    let saved = live.engine.note.render();
    assert!(
        saved.starts_with("# Ada will send the invoice (00:01–00:02)"),
        "{saved}"
    );
    assert!(
        saved.contains("420 square metres (00:00–00:01) · Survey."),
        "{saved}"
    );
    assert!(
        saved.ends_with(&format!(
            "### 420 square metres (00:00–00:01)\n\n{expected}"
        )),
        "{saved}"
    );
    let whole = format!(
        "## TL;DR\n\n[[t1:420 square metres]] · Survey.\n\n<!-- minuta:note -->\n\n### Site\n\n[[t1:420 square metres]]\n\n<!-- minuta:details -->\n\n### [[t1:420 square metres]]\n\n{body}"
    );
    assert_eq!(
        crate::desktop::render_details(&whole, &live.transcript, &live.rows),
        live.engine.note.summary()
    );
}

#[test]
fn timeline_citations_preserve_inline_measurements_and_clean_generated_layers() {
    let mut live = aligned(&["420 square metres", "Survey complete"]);
    let reply = note(
        &mut live,
        0,
        json!([
            {"op":"set_title","title":"[[t2:Survey complete]] Results"},
            {"op":"set_tldr","markdown":"Ada measured [[t1:420 square metres]]."},
            {"op":"upsert_section","layer":"note","heading":"[[t2:Survey complete]] Overview","section_id":"lot","markdown":"[[t1:420 square metres]] · The lot measures 420 square metres."},
            {"op":"upsert_section","layer":"details","heading":"[[t2:Survey complete]] Survey","section_id":"lot","markdown":"[[t1:foo · Ada agreed. [[t2:Survey complete]]"}
        ]),
    );
    assert_eq!(reply["status"], "ok", "{reply}");
    let saved = live.engine.note.render();
    assert!(!saved.contains("[[t"), "{saved}");
    assert!(
        saved.contains("Ada measured 420 square metres (00:00–00:01)."),
        "{saved}"
    );
    assert!(
        saved.contains("foo · Ada agreed. Survey complete (00:01–00:02)"),
        "{saved}"
    );
    let body = "At 09:00 see [[topic]].\nBen reported [[t1:420 square metres]].";
    assert_eq!(
        crate::desktop::render_details(body, &live.transcript, &live.rows),
        "At 09:00 see [[topic]].\nBen reported 420 square metres (00:00–00:01)."
    );
}

#[test]
fn timeline_citations_keep_the_source_when_a_join_grows() {
    use crate::desktop::citations::Citations;
    let mut live = aligned(&["Review", "three entries", "tomorrow"]);
    for (ids, text) in [
        ([1, 2], "Review three entries"),
        ([1, 3], "Review three entries tomorrow"),
    ] {
        let base = live.rev("transcript_rev");
        let join = boundary(&ids, &[text]);
        let result = live.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":[join]}));
        assert_eq!(statuses(&result), ["ok"], "{result}");
        let targets = Citations::new(&live.rows);
        assert_eq!(
            targets.details("[[t1:three entries]]", &live.transcript),
            "three entries (00:01–00:02)"
        );
    }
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
    assert_eq!(
        targets.details("[[t2:Friday.]] / [[t2:on Monday]]", &live.transcript),
        "Friday. (00:01–00:02) / on Monday (00:02–00:03)"
    );
    assert_eq!(targets.proof(&delayed), Some(0));
    assert_eq!(targets.proof(&joined), Some(1));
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
    assert_eq!(
        targets.details("[[t2:Friday.]] / [[t2:on Monday]]", &doc.transcript),
        "Friday. (00:01–00:02) / on Monday (00:02–00:03)"
    );
    assert_eq!(
        targets.details("[[t2:Ship on Monday]]", &doc.transcript),
        "Ship on Monday (00:01–00:03)"
    );
    assert_eq!(targets.proof(&delayed), Some(1));
    assert_eq!(targets.proof(&joined), Some(2));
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
    assert_eq!(
        targets.details("[[t3:noon Fridy]] / [[t2:noon Friday]]", &live.transcript),
        "noon Fridy (00:02–00:03) / noon Friday (00:02–00:03)"
    );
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
