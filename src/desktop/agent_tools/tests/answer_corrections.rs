use super::*;

fn meeting(text: &str) -> Live {
    let mut live = aligned(&["How many chairs?", text, "On Friday"]);
    let reply=live.board(json!([
        {"op":"create_topic","title":"Chairs","ref":"new-1"},
        {"op":"open_question","topic_id":"new-1","text":"How many chairs?","intent":"quantity","turn_ids":[1]}
    ]));
    assert_eq!(statuses(&reply), ["ok", "ok"]);
    live
}

fn edit(live: &mut Live, heard: &str, likely: &str) -> Value {
    let base = live.rev("transcript_rev");
    let reply=live.call(spec::TRANSCRIPT,json!({"base_rev":base,"ops":[
        {"op":"correct","turn_id":2,"heard":heard,"likely":likely,"confidence":1.0,"reason":"Audio"}
    ]}));
    reply["results"][0].clone()
}

fn answer(quote: &str) -> Value {
    json!({"op":"update_question","question_id":"q-1","state":"answered","answer":"150 chairs",
        "answer_turn_id":2,"answer_quote":quote})
}

#[test]
fn original_and_corrected_anchors_are_distinct() {
    for (quote, expected) in [
        ("115 chairs", "115 chairs"),
        ("150 chairs", "115 chairs"),
        ("We lend", "We lend"),
    ] {
        let mut live = meeting("We lend 115 chairs.");
        assert_eq!(edit(&mut live, "115", "150")["status"], "ok");
        let reply = live.board(json!([answer(quote)]));
        assert_eq!(statuses(&reply), ["ok"], "{reply}");
        let proof = live.topics.topics[0].questions[0].answer.as_ref().unwrap();
        assert_eq!(proof["quote"], expected);
        assert_eq!(proof["turn_id"], 2);
    }
    // A shared suffix can cross the end of the replacement without moving.
    let mut live = meeting("We lend 115 blue chairs.");
    assert_eq!(edit(&mut live, "115 blue", "150 blue")["status"], "ok");
    let reply = live.board(json!([answer("blue chairs")]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    let q = &live.topics.topics[0].questions[0];
    assert_eq!(q.answer.as_ref().unwrap()["quote"], "blue chairs");
}

#[test]
fn shared_context_keeps_its_original_anchor_when_the_replacement_changes_length() {
    for (raw, heard, likely, shared) in [
        (
            "We lend fifteen blue chairs.",
            "fifteen blue",
            "fifty blue",
            "blue chairs",
        ),
        (
            "We lend fifteen chairs on Friday.",
            "fifteen chairs on Friday",
            "fifty chairs on Friday",
            "on Friday",
        ),
        (
            "Wypożyczamy piętnaście krzeseł w piątek.",
            "piętnaście krzeseł",
            "pięćdziesiąt krzeseł",
            "krzeseł w piątek",
        ),
        (
            "We lend fifteen blue chairs.",
            "lend fifteen",
            "lend fifty",
            "We lend",
        ),
    ] {
        let mut live = meeting(raw);
        assert_eq!(edit(&mut live, heard, likely)["status"], "ok");
        let saved = live.rows[1].correction.as_ref().unwrap();
        assert_eq!(saved.heard, heard);
        assert_eq!(saved.likely, likely);
        let reply = live.board(json!([answer(shared)]));
        assert_eq!(statuses(&reply), ["ok"], "{raw} {reply}");
        let proof = live.topics.topics[0].questions[0].answer.as_ref().unwrap();
        assert_eq!(proof["quote"], shared);
    }
}

#[test]
fn disjoint_replacements_keep_their_own_boundaries() {
    for together in [true, false] {
        for reverse in [true, false] {
            let mut live = meeting("We lend fifteen chairs on Friday to Ben.");
            let mut fixes = [("fifteen", "fifty"), ("Ben", "Beth")];
            if reverse {
                fixes.reverse();
            }
            if together {
                let base = live.rev("transcript_rev");
                let ops = fixes.map(|(heard, likely)| {
                    json!({"op":"correct","turn_id":2,"heard":heard,
                    "likely":likely,"confidence":1.0,"reason":"Audio"})
                });
                let result = live.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":ops}));
                assert_eq!(statuses(&result), ["ok", "ok"]);
            } else {
                for (heard, likely) in fixes {
                    assert_eq!(edit(&mut live, heard, likely)["status"], "ok");
                }
            }
            for (quote, raw) in [
                ("fifty chairs", "fifteen chairs"),
                ("on Friday", "on Friday"),
                ("to Beth", "to Ben"),
                (
                    "fifty chairs on Friday to Beth",
                    "fifteen chairs on Friday to Ben",
                ),
            ] {
                let result = live.board(json!([answer(quote)]));
                assert_eq!(statuses(&result), ["ok"], "{quote} {result}");
                let proof = live.topics.topics[0].questions[0].answer.as_ref().unwrap();
                assert_eq!(proof["quote"], raw);
                let citation = crate::desktop::citations::Citations::new(&live.rows);
                assert_eq!(citation.resolution(proof), Some((quote.into(), Some(1))));
            }
            assert_eq!(edit(&mut live, "Beth", "Bernard")["status"], "ok");
            let result = live.board(json!([
                answer("fifty chairs"),
                answer("to Bernard"),
                answer("ifty chairs")
            ]));
            assert_eq!(statuses(&result), ["ok", "ok", "invalid"], "{result}");
            assert_eq!(edit(&mut live, "fifty", "fifteen")["status"], "ok");
            let result = live.board(json!([answer("to Bernard"), answer("fifty chairs")]));
            assert_eq!(statuses(&result), ["ok", "invalid"], "{result}");
        }
    }
}

#[test]
fn a_refinement_keeps_the_compact_original_span() {
    let mut live = meeting("We lend fifteen blue chairs.");
    assert_eq!(edit(&mut live, "fifteen", "fourteen")["status"], "ok");
    assert_eq!(
        edit(&mut live, "fourteen blue", "fifty blue")["status"],
        "ok"
    );
    // compose removes matching whole words at the edges of a revision.
    let combined = live.rows[1].correction.as_ref().unwrap();
    assert_eq!(
        (combined.heard.as_str(), combined.likely.as_str()),
        ("fifteen", "fifty")
    );
    let result = live.board(json!([answer("blue chairs"), answer("fifty")]));
    assert_eq!(statuses(&result), ["ok", "ok"], "{result}");
    let proof = live.topics.topics[0].questions[0].answer.as_ref().unwrap();
    assert_eq!(proof["quote"], "fifteen");
}

#[test]
fn a_correction_needs_an_unambiguous_complete_span() {
    for (raw, heard, likely, quote, edit_error, answer_error) in [
        (
            "115 chairs",
            "15",
            "50",
            "150 chairs",
            Some("correction_rules"),
            "quote_not_found",
        ),
        (
            "115 chairs",
            "115",
            "150",
            "50 chairs",
            None,
            "quote_not_found",
        ),
        (
            "115 or 115 chairs",
            "115",
            "150",
            "150 chairs",
            Some("heard_not_unique"),
            "quote_not_found",
        ),
        (
            "115 or 150 chairs",
            "115",
            "150",
            "150",
            None,
            "ambiguous_quote",
        ),
        ("110 chairs", "110", "111", "11", None, "ambiguous_quote"),
        ("110 chairs", "110", "011", "11", None, "ambiguous_quote"),
    ] {
        let mut live = meeting(raw);
        let result = edit(&mut live, heard, likely);
        assert_eq!(result["code"].as_str(), edit_error, "{result}");
        let reply = live.board(json!([answer(quote)]));
        assert_eq!(reply["results"][0]["code"], answer_error, "{raw} {reply}");
        assert!(live.topics.topics[0].questions[0].pending());
    }
}

#[test]
fn corrected_answers_respect_privacy_manual_edits_and_revisions() {
    for (case, expected) in [
        ("private", "unavailable_source"),
        ("hidden", "unavailable_source"),
        ("manual", "quote_not_found"),
        ("wrong turn", "quote_not_found"),
        ("stale", "target_changed"),
        ("gaps", "gaps_remain"),
        ("incomplete", "evidence_required"),
    ] {
        let mut live = meeting("We lend 115 chairs.");
        let base = live.rev("board_rev");
        assert_eq!(edit(&mut live, "115", "150")["status"], "ok");
        let mut op = answer("150 chairs");
        match case {
            "private" => live.rows[1].private_audio = true,
            "hidden" => {
                live.rows[1].resegment = Some(crate::store::Resegmentation {
                    group: vec![2, 3],
                    text: String::new(),
                })
            }
            "manual" => live.rows[1].edit_wording("We lend 70 chairs.".into()),
            "wrong turn" => op["answer_turn_id"] = json!(3),
            "stale" => {
                let changed=live.board(json!([{"op":"update_question","question_id":"q-1","state":"open","gaps":["New gap"]}]));
                assert_eq!(changed["status"], "ok");
            }
            "gaps" => op["gaps"] = json!(["Unresolved"]),
            "incomplete" => op["answer_quote"] = Value::Null,
            _ => unreachable!(),
        }
        let result = live.call(spec::BOARD, json!({"base_rev":base,"ops":[op]}));
        assert_eq!(result["results"][0]["code"], expected, "{case} {result}");
        assert!(live.topics.topics[0].questions[0].answer.is_none());
    }
}
