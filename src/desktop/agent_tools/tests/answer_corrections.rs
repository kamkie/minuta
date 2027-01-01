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
fn shared_words_inside_one_correction_keep_their_anchors() {
    for (heard, likely, shared) in [
        ("115 chairs to Ben", "150 chairs to Bob", "chairs to"),
        ("fifteen chairs to Ben", "fifty chairs to Beth", "chairs to"),
        (
            "piętnaście krzeseł dla Łucji",
            "pięćdziesiąt krzeseł dla Anny",
            "krzeseł dla",
        ),
        (
            "fifteen blue chairs for Ben",
            "fifty blue chairs for Beth",
            "chairs",
        ),
        (
            "one hundred blue chairs",
            "fifty blue chairs",
            "blue chairs",
        ),
    ] {
        let mut live = meeting(&format!("Ada: {heard}."));
        let receipt = edit(&mut live, heard, likely);
        assert_eq!(receipt["status"], "ok", "{receipt}");
        let reply = live.board(json!([answer(shared)]));
        assert_eq!(statuses(&reply), ["ok"], "{heard} {reply}");
        let proof = live.topics.topics[0].questions[0].answer.as_ref().unwrap();
        assert_eq!(proof["quote"], shared);
        let citation = crate::desktop::citations::Citations::new(&live.rows);
        assert_eq!(citation.resolution(proof), Some((shared.into(), Some(1))));
    }
}

#[test]
fn shared_fragments_and_moved_numbers_do_not_acquire_an_anchor() {
    for (heard, likely, quote) in [
        ("110 chairs", "119 chairs", "11"),
        ("110 chairs", "011 chairs", "11"),
        ("110 chairs", "111 chairs", "11"),
        ("15 chairs and 60 tables", "60 chairs and 15 tables", "60"),
        ("15 chairs for Ben", "50 wheelchairs for Beth", "chairs"),
        ("15 boxes to Ben", "50 boxes to Beth", "oxe"),
        ("15 blue and 20 red", "15 blue and 15 red", "15"),
    ] {
        let mut live = meeting(&format!("We lend {heard}."));
        assert_eq!(edit(&mut live, heard, likely)["status"], "ok", "{heard}");
        let reply = live.board(json!([answer(quote)]));
        assert_eq!(
            reply["results"][0]["code"], "ambiguous_quote",
            "{heard} {quote} {reply}"
        );
        assert!(live.topics.topics[0].questions[0].pending());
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
fn revised_numbers_keep_the_unique_raw_phrase_across_reload() {
    for (raw, second, replacement) in [
        ("We have 15 chairs and 15 tables.", "50 tables", "60 tables"),
        ("We have 15 chairs and 15 tables.", "50", "60"),
        ("We have 115 chairs and 15 tables.", "50", "60"),
    ] {
        let mut live = meeting(raw);
        assert_eq!(edit(&mut live, "15 tables", "50 tables")["status"], "ok");
        assert_eq!(edit(&mut live, second, replacement)["status"], "ok");
        check_reloaded_answer(&mut live, "60 tables", "15 tables");
    }
}

fn check_reloaded_answer(live: &mut Live, quote: &str, original: &str) {
    let dir = tempfile::tempdir().unwrap();
    crate::store::save_turns(dir.path(), &live.rows).unwrap();
    live.rows = crate::store::load_turns(dir.path(), &live.transcript).unwrap();
    let mut op = answer(quote);
    op["answer"] = json!(quote);
    let result = live.board(json!([op]));
    assert_eq!(statuses(&result), ["ok"], "{quote} {result}");
    let row = &live.rows[1];
    let combined = row.correction.as_ref().unwrap();
    assert_eq!(
        row.raw_text.find(&combined.heard),
        row.raw_text.rfind(&combined.heard)
    );
    assert_eq!(
        row.raw_text.replacen(&combined.heard, &combined.likely, 1),
        row.display_text
    );
    let proof = live.topics.topics[0].questions[0].answer.as_ref().unwrap();
    assert_eq!(proof["quote"], original);
    let citation = crate::desktop::citations::Citations::new(&live.rows);
    assert_eq!(citation.resolution(proof), Some((quote.into(), Some(1))));
}

#[test]
fn reverting_an_independent_edit_keeps_the_remaining_number_anchored() {
    let mut live = meeting("We have 15 chairs and 15 tables for Ben.");
    assert_eq!(edit(&mut live, "15 tables", "50 tables")["status"], "ok");
    assert_eq!(edit(&mut live, "Ben", "Beth")["status"], "ok");
    assert_eq!(edit(&mut live, "Beth", "Ben")["status"], "ok");
    check_reloaded_answer(&mut live, "50 tables", "15 tables");
    assert_eq!(live.rows[1].correction.as_ref().unwrap().heard, "15 tables");
}

#[test]
fn a_revised_number_cannot_borrow_the_original_stool_count() {
    for revise in [true, false] {
        let mut live = meeting("We have 15 chairs, 15 tables and 60 stools.");
        if revise {
            assert_eq!(edit(&mut live, "15 tables", "50 tables")["status"], "ok");
        }
        let heard = if revise { "50 tables" } else { "15 tables" };
        assert_eq!(edit(&mut live, heard, "60 tables")["status"], "ok");
        let result = live.board(json!([answer("60")]));
        assert_eq!(result["results"][0]["code"], "ambiguous_quote", "{result}");
        assert!(live.topics.topics[0].questions[0].pending());
        check_reloaded_answer(&mut live, "60 tables", "15 tables");
    }
}

#[test]
fn disjoint_edits_keep_context_when_the_compact_span_repeats() {
    let mut live = meeting("Red 15 chairs and 15 tables, blue 15 chairs and 15 tables.");
    assert_eq!(edit(&mut live, "Red 15", "Red 50")["status"], "ok");
    assert_eq!(edit(&mut live, "15 tables,", "60 tables,")["status"], "ok");
    check_reloaded_answer(&mut live, "Red 50", "Red 15");
    check_reloaded_answer(&mut live, "60 tables,", "15 tables,");
}

#[test]
fn a_quote_crossing_a_shortened_edit_cannot_borrow_another_passage() {
    for (raw, changes, quote) in [
        (
            "We lend 15 uh chairs to Ben and 15 chairs to Ann.",
            [("15 uh", "15"), ("15 chairs to Ann", "60 chairs to Ann")],
            "15 chairs",
        ),
        (
            "We lend 15 uh chairs to Ben and 15 chairs to Ann.",
            [
                ("uh chairs", "chairs"),
                ("15 chairs to Ann", "60 chairs to Ann"),
            ],
            "15 chairs",
        ),
        (
            "15 chairs too on Friday and 60 chairs on Friday.",
            [("15 chairs too", "15 chairs"), ("60 chairs", "60 stools")],
            "chairs on Friday",
        ),
    ] {
        for reverse in [false, true] {
            let mut live = meeting(raw);
            let mut edits = changes;
            if reverse {
                edits.reverse();
            }
            for (heard, likely) in edits {
                let result = edit(&mut live, heard, likely);
                assert_eq!(result["status"], "ok", "{heard} {result}");
            }
            assert_eq!(live.rows[1].raw_text.matches(quote).count(), 1);
            assert_eq!(live.rows[1].display_text.matches(quote).count(), 1);
            let reply = live.board(json!([answer(quote)]));
            assert_eq!(
                reply["results"][0]["code"], "ambiguous_quote",
                "{edits:?} {reply}"
            );
            assert!(live.topics.topics[0].questions[0].pending());
        }
    }
}

#[test]
fn intact_edges_of_a_shortened_edit_can_still_support_a_quote() {
    for (heard, likely, quote) in [
        ("15 uh", "15", "lend 15"),
        ("uh chairs", "chairs", "chairs to Ben"),
    ] {
        let mut live = meeting("We lend 15 uh chairs to Ben.");
        assert_eq!(edit(&mut live, heard, likely)["status"], "ok");
        check_reloaded_answer(&mut live, quote, quote);
    }
}

#[test]
fn a_moved_number_in_spaceless_text_does_not_keep_its_anchor() {
    for (heard, likely) in [
        ("椅子十五把桌子六十张", "椅子六十把桌子十五张"),
        ("我们十五和六十个", "我们六十和十五个"),
    ] {
        let mut live = meeting(heard);
        assert_eq!(edit(&mut live, heard, likely)["status"], "ok");
        for quote in ["六十", "十五"] {
            let reply = live.board(json!([answer(quote)]));
            assert_eq!(
                reply["results"][0]["code"], "ambiguous_quote",
                "{heard} {reply}"
            );
            assert!(live.topics.topics[0].questions[0].pending());
        }
    }
}

#[test]
fn unchanged_spaceless_prefixes_and_suffixes_still_support_quotes() {
    let raw = "椅子十五把桌子六十张";
    for (likely, quote) in [
        ("椅子十五把桌子七十张", "十五"),
        ("椅子五把桌子六十张", "六十"),
    ] {
        let mut live = meeting(raw);
        assert_eq!(edit(&mut live, raw, likely)["status"], "ok");
        check_reloaded_answer(&mut live, quote, quote);
    }
}

#[test]
fn spaceless_middle_phrase_keeps_its_original_location() {
    check_spaceless_middle("桌子六十张");
}

#[test]
fn spaceless_middle_number_keeps_its_original_location() {
    check_spaceless_middle("六十");
}

fn check_spaceless_middle(quote: &str) {
    for (heard, likely) in [
        (
            "椅子十五把桌子六十张凳子三十把",
            "椅子五十把桌子六十张凳子四十把",
        ),
        (
            "椅子五把桌子六十张凳子三十把",
            "椅子五十把桌子六十张凳子四把",
        ),
    ] {
        let mut live = meeting(heard);
        assert_eq!(edit(&mut live, heard, likely)["status"], "ok");
        check_reloaded_answer(&mut live, quote, quote);
    }
}

#[test]
fn a_repeated_or_moved_spaceless_quantity_is_not_a_stable_anchor() {
    for (heard, likely) in [
        (
            "椅子十五把桌子六十张凳子三十把",
            "椅子六十把桌子六十张凳子四十把",
        ),
        (
            "椅子十五把桌子六十张凳子三十把",
            "椅子六十把桌子五十张凳子四十把",
        ),
        ("甲有十五把乙有六十把", "甲有六十把乙有十五把"),
    ] {
        let mut live = meeting(heard);
        assert_eq!(edit(&mut live, heard, likely)["status"], "ok");
        let reply = live.board(json!([answer("六十")]));
        assert_eq!(
            reply["results"][0]["code"], "ambiguous_quote",
            "{heard} {reply}"
        );
        assert!(live.topics.topics[0].questions[0].pending());
    }
}

#[test]
fn a_now_unique_number_keeps_both_physical_anchors_after_reload() {
    for (first, replacement, bare) in [
        ("15 chairs", "50 chairs", "60"),
        ("15 tables", "60 tables", "50"),
    ] {
        let mut live = meeting("We have 15 chairs and 15 tables.");
        assert_eq!(edit(&mut live, first, replacement)["status"], "ok");
        assert_eq!(edit(&mut live, "15", bare)["status"], "ok");
        assert_eq!(
            live.rows[1].display_text,
            "We have 50 chairs and 60 tables."
        );
        check_reloaded_answer(&mut live, "60 tables", "15 tables");
        check_reloaded_answer(&mut live, "50 chairs", "15 chairs");
        assert_eq!(edit(&mut live, "60", "65")["status"], "ok");
        check_reloaded_answer(&mut live, "65 tables", "15 tables");
        check_reloaded_answer(&mut live, "50 chairs", "15 chairs");
    }
}

#[test]
fn a_repeated_number_can_use_unchanged_context_on_its_left() {
    let mut live = meeting("Chairs 15 and tables 15.");
    assert_eq!(edit(&mut live, "Chairs 15", "Chairs 50")["status"], "ok");
    assert_eq!(edit(&mut live, "15", "60")["status"], "ok");
    check_reloaded_answer(&mut live, "tables 60", "tables 15");
    check_reloaded_answer(&mut live, "Chairs 50", "Chairs 15");
}

#[test]
fn a_repeated_number_cannot_take_context_from_a_neighboring_edit() {
    let mut live = meeting("15 chairs and 15 chairs.");
    assert_eq!(
        edit(&mut live, "chairs and 15", "chairs and 60")["status"],
        "ok"
    );
    assert_eq!(edit(&mut live, "15", "50")["status"], "ok");
    assert_eq!(live.rows[1].display_text, "50 chairs and 60 chairs.");
    for quote in ["50 chairs", "60 chairs"] {
        let reply = live.board(json!([answer(quote)]));
        assert_eq!(reply["results"][0]["code"], "quote_not_found", "{reply}");
        assert!(live.topics.topics[0].questions[0].pending());
    }
}

#[test]
fn locating_context_stays_outside_the_changed_quote_range() {
    for (heard, likely, bare) in [
        ("15 for chairs", "50 for chairs", "60"),
        ("15 for tables", "60 for tables", "50"),
    ] {
        for (quote, raw) in [
            ("50 for chairs", "15 for chairs"),
            ("60 for tables", "15 for tables"),
        ] {
            let mut live = meeting("Order 15 for chairs and 15 for tables.");
            assert_eq!(edit(&mut live, heard, likely)["status"], "ok");
            assert_eq!(edit(&mut live, "15", bare)["status"], "ok");
            check_answer_through_join(&mut live, quote, raw);
        }
    }
}

#[test]
fn the_end_of_a_sentence_can_bound_a_corrected_quote() {
    let mut live = meeting("There were 15. Ben asked for 15 chairs.");
    assert_eq!(edit(&mut live, "15 chairs", "50 chairs")["status"], "ok");
    assert_eq!(edit(&mut live, "15", "60")["status"], "ok");
    check_answer_through_join(&mut live, "60.", "15.");
}

fn check_answer_through_join(live: &mut Live, quote: &str, original: &str) {
    use crate::{desktop::citations::Citations, store};
    let reply = live.board(json!([answer(&quote[..2])]));
    assert_eq!(reply["results"][0]["code"], "quote_not_found", "{reply}");
    assert!(live.topics.topics[0].questions[0].pending());
    check_reloaded_answer(live, quote, original);
    let transcript = live.transcript.clone();
    let dir = tempfile::tempdir().unwrap();
    let check = |live: &mut Live, target: usize| {
        store::save_topics(dir.path(), &live.topics).unwrap();
        store::save_turns(dir.path(), &live.rows).unwrap();
        live.topics = store::topics(dir.path()).unwrap();
        live.rows = store::load_turns(dir.path(), &live.transcript).unwrap();
        conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
        let question = &live.topics.topics[0].questions[0];
        assert_eq!(question.state, AnswerState::Answered);
        let proof = question.answer.as_ref().unwrap();
        assert_eq!(proof["turn_id"], 2);
        assert_eq!(proof["quote"], original);
        assert_eq!(
            Citations::new(&live.rows).resolution(proof),
            Some((quote.into(), Some(target)))
        );
    };
    check(live, 1);
    let joined = format!("{} On Friday", live.rows[1].visible());
    let op = boundary(&[2, 3], &["", &joined]);
    let base = live.rev("transcript_rev");
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":base,"ops":[op]}));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    assert!(live.rows[1].hidden());
    check(live, 2);
    // Restore the physical rows and transcript underneath the join.
    for row in &mut live.rows[1..3] {
        row.unjoin();
    }
    live.transcript = transcript;
    check(live, 1);
}

#[test]
fn overlapping_occurrences_cannot_authorize_an_edit() {
    let raw = "Need 15 and 15 and 15 chairs, 60 stools.";
    let mut live = meeting(raw);
    let reply = edit(&mut live, "15 and 15", "60 and 15");
    assert_eq!(reply["code"], "heard_not_unique", "{reply}");
    assert_eq!(live.rows[1].visible(), raw);
    let dir = tempfile::tempdir().unwrap();
    crate::store::save_turns(dir.path(), &live.rows).unwrap();
    live.rows = crate::store::load_turns(dir.path(), &live.transcript).unwrap();
    assert!(live.rows[1].correction.is_none());
    assert_eq!(live.rows[1].visible(), raw);
    check_stool_source(&mut live);
}

#[test]
fn a_batch_skips_overlapping_occurrences_and_keeps_a_disjoint_edit() {
    let live = meeting("Need 15 and 15 and 15 chairs, 60 stools for Ben.");
    let data = json!({"corrections":[
        {"turn_id":2,"heard":"15 and 15","likely":"60 and 15","reason":"Audio","confidence":1.0},
        {"turn_id":2,"heard":"Ben","likely":"Beth","reason":"Audio","confidence":1.0}
    ]});
    let rows = conversation::corrections(&data, &live.rows);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].visible(),
        "Need 15 and 15 and 15 chairs, 60 stools for Beth."
    );
}

fn check_ambiguous_across_reload(live: &mut Live, quote: &str) {
    let dir = tempfile::tempdir().unwrap();
    let codes = [false, true].map(|reload| {
        if reload {
            crate::store::save_turns(dir.path(), &live.rows).unwrap();
            live.rows = crate::store::load_turns(dir.path(), &live.transcript).unwrap();
        }
        let reply = live.board(json!([answer(quote)]));
        (
            reply["results"][0]["code"].clone(),
            live.topics.topics[0].questions[0].pending(),
        )
    });
    assert_eq!(
        codes,
        [
            (json!("ambiguous_quote"), true),
            (json!("ambiguous_quote"), true)
        ]
    );
}

#[test]
fn a_legacy_overlapping_edit_cannot_borrow_the_stool_count() {
    let mut live = meeting("Need 60 and 15 and 15 chairs, 60 stools.");
    let row = &mut live.rows[1];
    row.raw_text = "Need 15 and 15 and 15 chairs, 60 stools.".into();
    row.correction = Some(Correction {
        heard: "15 and 15".into(),
        likely: "60 and 15".into(),
        confidence: 1.,
        reason: "Audio".into(),
        vocabulary: false,
        source: "memory".into(),
    });
    check_ambiguous_across_reload(&mut live, "60");
    check_stool_source(&mut live);
}

fn check_stool_source(live: &mut Live) {
    let result = live.board(json!([answer("60 stools")]));
    assert_eq!(statuses(&result), ["ok"], "{result}");
    let proof = live.topics.topics[0].questions[0].answer.as_ref().unwrap();
    assert_eq!(proof["quote"], "60 stools");
}

#[test]
fn a_unique_edit_cannot_borrow_the_stool_count() {
    let mut live = meeting("Need 15 and 15 and 25 chairs, 60 stools.");
    assert_eq!(edit(&mut live, "15 and 15", "60 and 15")["status"], "ok");
    check_ambiguous_across_reload(&mut live, "60");
    check_reloaded_answer(&mut live, "60 stools", "60 stools");
}

#[test]
fn adjacent_rewrites_cannot_borrow_the_displaced_original_passage() {
    let mut live = meeting("chairs chairs chairs 15");
    assert_eq!(edit(&mut live, "chairs 15", "60 15")["status"], "ok");
    assert_eq!(
        edit(&mut live, "chairs chairs", "chairs 15")["status"],
        "ok"
    );
    assert_eq!(live.rows[1].visible(), "chairs 15 60 15");
    check_ambiguous_across_reload(&mut live, "chairs 15");
}

#[test]
fn a_tight_gap_does_not_discard_an_independent_name_edit() {
    for (heard, likely, remaining) in [
        ("chairs and 15", "chairs and 60", "50"),
        ("15 chairs and", "50 chairs and", "60"),
    ] {
        let mut live = meeting("15 chairs and 15 chairs on Friday for Ben.");
        assert_eq!(edit(&mut live, "Ben", "Beth")["status"], "ok");
        assert_eq!(edit(&mut live, heard, likely)["status"], "ok");
        assert_eq!(edit(&mut live, "15", remaining)["status"], "ok");
        assert_eq!(
            live.rows[1].visible(),
            "50 chairs and 60 chairs on Friday for Beth."
        );
        for quote in ["50", "60", "50 chairs", "60 chairs"] {
            let reply = live.board(json!([answer(quote)]));
            assert_eq!(reply["results"][0]["code"], "quote_not_found", "{reply}");
        }
        check_reloaded_answer(&mut live, "for Beth", "for Ben");
        check_reloaded_answer(&mut live, "on Friday", "on Friday");
    }
}

#[test]
fn a_new_chair_count_cannot_borrow_the_following_stool_count() {
    check_neighboring_counts(
        "chairs chairs 60 stools from Ben on Friday for Sue.",
        "chairs 60 stools from Ben",
        "from Ben",
        "order exactly 60 chairs",
        "order exactly 60 chairs from Ben on Friday for Sue Smith.",
    );
}

#[test]
fn a_new_chair_count_cannot_borrow_the_preceding_stool_count() {
    check_neighboring_counts(
        "Sue ordered from Ben 60 stools chairs chairs.",
        "from Ben 60 stools chairs",
        "from Ben",
        "60 chairs by Friday",
        "Sue Smith ordered from Ben 60 chairs by Friday.",
    );
}

fn check_neighboring_counts(raw: &str, heard: &str, kept: &str, order: &str, visible: &str) {
    let mut live = meeting(raw);
    for (from, to) in [("Sue", "Sue Smith"), (heard, kept), ("chairs", order)] {
        assert_eq!(edit(&mut live, from, to)["status"], "ok");
    }
    assert_eq!(live.rows[1].visible(), visible);
    check_ambiguous_across_reload(&mut live, "60");
    check_reloaded_answer(&mut live, "60 stools", "60 stools");
    check_reloaded_answer(&mut live, "Sue Smith", "Sue");
    check_reloaded_answer(&mut live, "from Ben", "from Ben");
    assert_eq!(edit(&mut live, "Sue Smith", "Sue Jones")["status"], "ok");
    check_reloaded_answer(&mut live, "Sue Jones", "Sue");
    let reply = live.board(json!([answer("60")]));
    assert_eq!(reply["results"][0]["code"], "ambiguous_quote", "{reply}");
}

#[test]
fn neighboring_edits_keep_their_own_chair_source() {
    check_neighboring_sources("50 chairs", "15 chairs");
}

#[test]
fn neighboring_edits_keep_their_own_table_source() {
    check_neighboring_sources("60 tables", "15 tables");
}

fn check_neighboring_sources(quote: &str, original: &str) {
    for (heard, likely, remaining) in [
        ("15 chairs and", "50 chairs and", "60"),
        ("chairs and 15", "chairs and 60", "50"),
    ] {
        let mut live = meeting("15 chairs and 15 tables on Friday for Ben.");
        for (from, to) in [("Ben", "Beth"), (heard, likely), ("15", remaining)] {
            assert_eq!(edit(&mut live, from, to)["status"], "ok");
        }
        check_answer_through_join(&mut live, quote, original);
        check_reloaded_answer(&mut live, "for Beth", "for Ben");
    }
}

fn check_saved_and_fresh_answer(live: &mut Live, quote: &str, original: &str) {
    use crate::{desktop::citations::Citations, store};
    let dir = tempfile::tempdir().unwrap();
    store::save_topics(dir.path(), &live.topics).unwrap();
    store::save_turns(dir.path(), &live.rows).unwrap();
    live.topics = store::topics(dir.path()).unwrap();
    live.rows = store::load_turns(dir.path(), &live.transcript).unwrap();
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
    let proof = live.topics.topics[0].questions[0].answer.as_ref().unwrap();
    assert_eq!(proof["quote"], original);
    assert_eq!(
        Citations::new(&live.rows).resolution(proof),
        Some((quote.into(), Some(1)))
    );
    check_reloaded_answer(live, quote, original);
}

#[test]
fn reverting_the_first_count_keeps_the_corrected_desk_source() {
    let mut live = meeting("15 chairs and 15 tables.");
    for (from, to) in [
        ("15 chairs and", "50 chairs and"),
        ("tables", "desks"),
        ("15", "60"),
    ] {
        assert_eq!(edit(&mut live, from, to)["status"], "ok");
    }
    check_reloaded_answer(&mut live, "60 desks", "15 tables");
    assert_eq!(
        edit(&mut live, "50 chairs and", "15 chairs and")["status"],
        "ok"
    );
    assert_eq!(live.rows[1].visible(), "15 chairs and 60 desks.");
    check_saved_and_fresh_answer(&mut live, "60 desks", "15 tables");
    // Older boards retained the bare repeated count. Only the display
    // distinguishes its position from the earlier occurrence.
    let count = &mut live.rows[1].memory_edits[0];
    count.heard = "15".into();
    count.likely = "60".into();
    check_saved_and_fresh_answer(&mut live, "60 desks", "15 tables");
}

#[test]
fn reverting_the_second_count_keeps_the_chair_and_name_sources() {
    for (heard, likely, remaining) in [
        ("chairs and 15", "chairs and 60", "50"),
        ("15 chairs and", "50 chairs and", "60"),
    ] {
        for name_first in [true, false] {
            let mut live = meeting("15 chairs and 15 tables on Friday for Ben.");
            if name_first {
                assert_eq!(edit(&mut live, "Ben", "Beth")["status"], "ok");
            }
            assert_eq!(edit(&mut live, heard, likely)["status"], "ok");
            assert_eq!(edit(&mut live, "15", remaining)["status"], "ok");
            check_reloaded_answer(&mut live, "50 chairs", "15 chairs");
            assert_eq!(edit(&mut live, "60", "15")["status"], "ok");
            check_saved_and_fresh_answer(&mut live, "50 chairs", "15 chairs");
            if !name_first {
                assert_eq!(edit(&mut live, "Ben", "Beth")["status"], "ok");
            }
            assert_eq!(
                live.rows[1].visible(),
                "50 chairs and 15 tables on Friday for Beth."
            );
            assert_eq!(
                live.rows[1].memory_edits[0].heard,
                if remaining == "50" {
                    "15 chairs"
                } else {
                    heard
                }
            );
            check_saved_and_fresh_answer(&mut live, "50 chairs", "15 chairs");
            check_reloaded_answer(&mut live, "15 tables", "15 tables");
            check_reloaded_answer(&mut live, "for Beth", "for Ben");
        }
    }
}

#[test]
fn saved_components_need_one_complete_replay() {
    let mut live = meeting("15 and 15 and 15 tables for Ben.");
    assert_eq!(
        edit(&mut live, "15 and 15 and 15", "15 and 15")["status"],
        "ok"
    );
    assert_eq!(edit(&mut live, "Ben", "Beth")["status"], "ok");
    let combined = live.rows[1].correction.as_mut().unwrap();
    combined.heard = "15 and 15 and 15 tables for Ben".into();
    combined.likely = "15 and 15 tables for Beth".into();
    let deletion = &mut live.rows[1].memory_edits[0];
    deletion.heard = "15 and 15".into();
    deletion.likely = "15".into();
    // Two placements produce exactly the same display.
    let reply = live.board(json!([answer("for Beth")]));
    assert_eq!(reply["results"][0]["code"], "quote_not_found", "{reply}");
    // Only the second position now produces the saved display.
    live.rows[1].memory_edits[0].likely = "60".into();
    live.rows[1].display_text = "15 and 60 tables for Beth.".into();
    live.rows[1].correction.as_mut().unwrap().likely = "15 and 60 tables for Beth".into();
    live.transcript = live
        .transcript
        .replace("15 and 15 tables", "15 and 60 tables");
    check_reloaded_answer(&mut live, "for Beth", "for Ben");
}

#[test]
fn matching_neighbors_cannot_move_a_count_between_spaceless_phrases() {
    check_moved_count("已经有八十把椅子还缺六十把凳子他们还要二十四把木椅");
}

#[test]
fn tied_alignments_cannot_move_a_count_between_spaceless_phrases() {
    check_moved_count("有八十把椅子还缺六十把凳子他们还要二十四把木椅");
}

fn check_moved_count(shown: &str) {
    let raw = "还缺六十把椅子他们说要二十四把凳子还要五把木椅";
    for (heard, likely) in [(raw, shown), (shown, raw)] {
        let mut live = meeting(heard);
        assert_eq!(edit(&mut live, heard, likely)["status"], "ok");
        check_ambiguous_across_reload(&mut live, "六十");
    }
}

#[test]
fn legacy_deletion_preserves_evidence_outside_every_possible_edit() {
    check_legacy_repetition("15");
}

#[test]
fn legacy_insertion_preserves_evidence_outside_every_possible_edit() {
    check_legacy_repetition("15 and 15 and 15");
}

fn check_legacy_repetition(likely: &str) {
    let raw = "Need 15 and 15 and 15 chairs, 60 stools.";
    let heard = "15 and 15";
    let mut live = meeting(&raw.replacen(heard, likely, 1));
    let row = &mut live.rows[1];
    row.raw_text = raw.into();
    row.correction = Some(Correction {
        heard: heard.into(),
        likely: likely.into(),
        source: "memory".into(),
        confidence: 1.,
        reason: "Audio".into(),
        vocabulary: false,
    });
    for quote in ["15", "Need 15", "15 chairs"] {
        check_ambiguous_across_reload(&mut live, quote);
    }
    check_stool_source(&mut live);
    let reply = live.board(json!([answer("Need")]));
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
}

#[test]
fn spaceless_substitutions_keep_the_unchanged_suffix() {
    for (heard, likely, quote) in [
        ("十二月", "二月", "二月"),
        ("十五把", "五把", "五把"),
        ("我们需要十五把椅子", "我们需要五把椅子", "五把椅子"),
        ("150", "50", "50"),
    ] {
        let mut live = meeting(heard);
        assert_eq!(edit(&mut live, heard, likely)["status"], "ok");
        check_ambiguous_across_reload(&mut live, quote);
    }
    let mut live = meeting("我们买椅子");
    assert_eq!(edit(&mut live, "我们买椅子", "我们租椅子")["status"], "ok");
    check_reloaded_answer(&mut live, "椅子", "椅子");
}

#[test]
fn spaceless_transpositions_keep_the_unchanged_edges() {
    for (heard, likely, quote) in [
        ("我们需要十五把椅子", "我们需要五十把椅子", "我们需要"),
        ("我们需要十五把椅子", "我们需要五十把椅子", "把椅子"),
        ("椅子十五把", "椅子五十把", "椅子"),
        ("星期五给小明十五把", "星期五给小明五十把", "星期五给小明"),
    ] {
        let mut live = meeting(heard);
        assert_eq!(edit(&mut live, heard, likely)["status"], "ok");
        check_reloaded_answer(&mut live, quote, quote);
    }
}

#[test]
fn a_shared_suffix_cannot_hide_a_shortened_spaceless_number() {
    let mut live = meeting("我们需要十五把椅子。");
    assert_eq!(
        edit(&mut live, "我们需要十五把椅子", "我们需要五把椅子")["status"],
        "ok"
    );
    check_ambiguous_across_reload(&mut live, "五把椅子");
    check_reloaded_answer(&mut live, "椅子", "椅子");
}

#[test]
fn a_shared_prefix_cannot_hide_a_shortened_spaceless_number() {
    let mut live = meeting("椅子五十把");
    assert_eq!(edit(&mut live, "椅子五十把", "椅子五把")["status"], "ok");
    check_ambiguous_across_reload(&mut live, "椅子五");
    check_reloaded_answer(&mut live, "椅子", "椅子");
}

#[test]
fn a_shortened_digit_sequence_still_requires_a_complete_original_number() {
    let mut live = meeting("115 chairs");
    assert_eq!(edit(&mut live, "115 chairs", "15 chairs")["status"], "ok");
    check_ambiguous_across_reload(&mut live, "15 chairs");
    check_reloaded_answer(&mut live, "chairs", "chairs");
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
