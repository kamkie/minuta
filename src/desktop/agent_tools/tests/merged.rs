//! What a merge and a later Undo leave in each of the topics.
use super::*;
use crate::desktop::citations::Citations;
use crate::store;

fn ok(live: &mut Live, ops: Value) -> Value {
    let reply = live.board(ops);
    assert_eq!(reply["status"], "ok", "{reply}");
    reply["results"].clone()
}

/// Topics with a summary that is their own title.
fn create<const N: usize>(live: &mut Live, titles: [&str; N]) -> [String; N] {
    titles.map(|title| {
        let op = json!([{"op":"create_topic","title":title,"summary":title}]);
        ok(live, op)[0]["topic_id"].as_str().unwrap().to_owned()
    })
}

fn add(live: &mut Live, topic: &str, kind: &str, text: &str, turn: u64, quote: &str) -> String {
    let op = json!([{"op":"add_fact","topic_id":topic,"kind":kind,"text":text,
        "turn_id":turn,"quote":quote}]);
    ok(live, op)[0]["entry_id"].as_str().unwrap().to_owned()
}

fn replace(live: &mut Live, topic: &str, old: &str, text: &str, turn: u64, quote: &str) {
    let entry = entry_of(live, topic, old);
    ok(
        live,
        json!([{"op":"add_fact","topic_id":topic,"replaces_entry_id":entry,
        "kind":"observation","text":text,"turn_id":turn,"quote":quote}]),
    );
}

fn ask(live: &mut Live, topic: &str, text: &str, turn: u64) -> String {
    let op = json!([{"op":"open_question","topic_id":topic,"text":text,"intent":text,
        "turn_ids":[turn]}]);
    ok(live, op)[0]["question_id"].as_str().unwrap().to_owned()
}

fn answer(live: &mut Live, id: &str, state: &str, known: &str, turn: u64, quote: &str) {
    ok(
        live,
        json!([{"op":"update_question","question_id":id,"state":state,"answer":known,
        "answer_turn_id":turn,"answer_quote":quote}]),
    );
}

fn editor(live: &mut Live, op: Value) {
    let old = live.rows.clone();
    live.engine.separate_editor = true;
    let rev = live.rev("transcript_rev");
    let reply = live.call(spec::TRANSCRIPT, json!({"base_rev":rev,"ops":[op]}));
    live.engine.separate_editor = false;
    assert_eq!(statuses(&reply), ["ok"], "{reply}");
    for (row, old) in live.rows.iter_mut().zip(&old) {
        if row != old {
            row.inherit_evidence(old);
        }
    }
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
}

fn hear(live: &mut Live, turn: u64, heard: &str, likely: &str) {
    editor(
        live,
        json!({"op":"correct","turn_id":turn,"heard":heard,"likely":likely,
        "reason":"clip","confidence":0.99}),
    );
}

fn quotes(live: &Live, topic: &str) -> Vec<String> {
    let rows = live.topic(topic).fields.get("timeline");
    let rows = rows.and_then(Value::as_array).into_iter().flatten();
    let quotes = rows.map(|row| row["quote"].as_str().unwrap().into());
    quotes.collect()
}

/// A topic without the numbers that a merge gives out.
fn account(live: &Live, topic: &str) -> Value {
    let mut topic = live.topic(topic).clone();
    for old in topic.related.iter_mut().flat_map(|h| &mut h.superseded) {
        old.entry_id.clear();
    }
    // A merge keeps different questions with one intent apart by their IDs.
    for q in &mut topic.questions {
        let id = format!(" · {}", q.question_id);
        q.intent = q.intent.trim_end_matches(&id).into();
    }
    let mut topic = json!(topic);
    let fields = topic.as_object_mut().unwrap();
    fields.remove("next_entry");
    fields.retain(|_, value| *value != json!([]) && *value != json!({}));
    topic
}

/// Undo has to leave each topic as if it had never been merged.
fn same_as_apart(live: &mut Live, apart: &Live, topics: &[&String]) {
    while !live.topics.memory["merges"].as_array().unwrap().is_empty() {
        undo_reopened(live);
        conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
    }
    for id in topics {
        assert_eq!(account(live, id), account(apart, id));
    }
}

fn copy(live: &Live) -> Live {
    Live {
        topics: live.topics.clone(),
        transcript: live.transcript.clone(),
        rows: live.rows.clone(),
        ..Default::default()
    }
}

#[test]
fn a_quote_keeps_its_recording_range_when_a_later_cut_splits_it() {
    let span = |live: &Live, id: u64, quote: &str| {
        let sources = Citations::new(&live.rows);
        let at = sources.resolve(id, quote).unwrap();
        (at, sources.span(at, id, quote).unwrap().range())
    };
    let mut live = aligned(&["Plan is", "ready on Friday", "at noon", "Thanks"]);
    editor(
        &mut live,
        boundary(&[2, 3], &["ready on Friday at noon", ""]),
    );
    let said = (1, "00:01–00:03".to_owned());
    assert_eq!(span(&live, 2, "Friday at noon"), said);
    editor(
        &mut live,
        boundary(&[1, 2], &["Plan is ready on Friday", "at noon"]),
    );
    assert_eq!(span(&live, 2, "Friday at noon"), (0, said.1));
    // An earlier caption of the join repeats one of the quoted words.
    let mut live = aligned(&["Friday works", "We meet on", "Friday at noon", "Thanks"]);
    editor(
        &mut live,
        boundary(
            &[1, 2, 3],
            &["Friday works", "We", "meet on Friday at noon"],
        ),
    );
    editor(
        &mut live,
        boundary(
            &[1, 2, 3],
            &["Friday works We meet", "on Friday", "at noon"],
        ),
    );
    let quote = "meet on Friday at";
    assert_eq!(span(&live, 3, quote), (0, "00:01–00:03".into()));
}

#[test]
fn undo_returns_an_answer_with_its_account_to_the_topic_that_asked() {
    let mut live = aligned(&[
        "It costs 40 euro",
        "Where do we meet?",
        "We meet in the library",
        "Who pays?",
        "Ada pays",
    ]);
    let [budget, venue] = create(&mut live, ["Budget", "Venue"]);
    add(
        &mut live,
        &budget,
        "decision",
        "Costs 40 euro",
        1,
        "40 euro",
    );
    let who = ask(&mut live, &budget, "Who pays?", 4);
    let place = ask(&mut live, &venue, "Where do we meet?", 2);
    for (from, to) in [(&venue, &budget), (&budget, &venue)] {
        for own_first in [true, false] {
            let (mut merged, mut apart) = (copy(&live), copy(&live));
            merge::combine(&mut merged.topics, from, to).unwrap();
            for live in [&mut merged, &mut apart] {
                for who_pays in [own_first, !own_first] {
                    if who_pays {
                        answer(live, &who, "answered", "Ada", 5, "Ada pays");
                    } else {
                        answer(
                            live,
                            &place,
                            "answered",
                            "In the library",
                            3,
                            "in the library",
                        );
                    }
                }
            }
            same_as_apart(&mut merged, &apart, &[&budget, &venue]);
            assert_eq!(merged.topic(&budget).fields["known"], "Ada");
            assert_eq!(merged.topic(&venue).fields["known"], "In the library");
        }
    }
    // The export lists the answer under its own topic.
    merge::combine(&mut live.topics, &venue, &budget).unwrap();
    answer(
        &mut live,
        &place,
        "answered",
        "In the library",
        3,
        "in the library",
    );
    undo_reopened(&mut live);
    assert_eq!(quotes(&live, &budget), ["40 euro", "Who pays?"]);
    let dir = tempfile::tempdir().unwrap();
    let meeting = store::Meeting {
        id: "20250102030405006".into(),
        ..Default::default()
    };
    store::save(dir.path(), &meeting).unwrap();
    store::save_topics(dir.path(), &live.topics).unwrap();
    store::export(dir.path()).unwrap();
    let text = std::fs::read_to_string(dir.path().join("Minuta.md")).unwrap();
    let (first, second) = text.split_once("**Venue**").unwrap();
    assert!(!first.contains("In the library"), "{text}");
    assert!(second.contains("In the library"), "{text}");
}

#[test]
fn undo_returns_the_status_that_an_automatic_answer_changed() {
    let mut live = aligned(&["It costs 40 euro", "Where do we meet?", "In the library"]);
    let [budget, venue] = create(&mut live, ["Budget", "Venue"]);
    add(
        &mut live,
        &budget,
        "decision",
        "Costs 40 euro",
        1,
        "40 euro",
    );
    ask(&mut live, &venue, "Where do we meet?", 2);
    let (mut merged, mut apart) = (copy(&live), copy(&live));
    merge::combine(&mut merged.topics, &venue, &budget).unwrap();
    for live in [&mut merged, &mut apart] {
        let before = live.topics.topics.clone();
        let turns = turns(&live.transcript, &live.rows, 0);
        let change = json!({"changes":[{"id":venue,"turn_id":3,"quote":"In the library",
            "intent":"Where do we meet?","state":"answered","known":"The library","gaps":[]}]});
        conversation::merge(&mut live.topics, &before, &turns, 2..3, &change, Some("")).unwrap();
    }
    assert!(matches!(merged.topic(&budget).status, TopicStatus::Covered));
    same_as_apart(&mut merged, &apart, &[&budget]);
    let venue = merged.topic(&venue);
    assert!(matches!(venue.status, TopicStatus::Covered));
    assert_eq!(venue.fields["known"], "The library");
}

#[test]
fn undo_returns_a_replaced_fact_with_its_row_and_keeps_the_other_summary() {
    let mut live = aligned(&[
        "It costs 40 euro",
        "We meet in the library",
        "No, in the park",
    ]);
    let [budget, venue, other] = create(&mut live, ["Budget", "Venue", "Other"]);
    add(
        &mut live,
        &budget,
        "observation",
        "Costs 40 euro",
        1,
        "40 euro",
    );
    add(
        &mut live,
        &venue,
        "observation",
        "In the library",
        2,
        "library",
    );
    add(&mut live, &other, "observation", "Says no", 3, "No");
    for chained in [false, true] {
        for (from, to) in [(&venue, &budget), (&budget, &venue)] {
            let (mut merged, mut apart) = (copy(&live), copy(&live));
            merge::combine(&mut merged.topics, from, to).unwrap();
            let mut last = to;
            if chained {
                merge::combine(&mut merged.topics, to, &other).unwrap();
                last = &other;
            }
            replace(
                &mut merged,
                last,
                "In the library",
                "In the park",
                3,
                "in the park",
            );
            assert!(!merged.topic(last).fields.contains_key("summary"));
            replace(
                &mut apart,
                &venue,
                "In the library",
                "In the park",
                3,
                "in the park",
            );
            same_as_apart(&mut merged, &apart, &[&budget, &venue, &other]);
            assert_eq!(merged.topic(&budget).fields["summary"], "Budget");
            assert_eq!(quotes(&merged, &budget), ["40 euro"]);
            assert_eq!(quotes(&merged, &venue), ["library", "in the park"]);
        }
    }
    // A change of its own fact retires the summary for good.
    merge::combine(&mut live.topics, &venue, &budget).unwrap();
    replace(
        &mut live,
        &budget,
        "Costs 40 euro",
        "Costs a park",
        3,
        "park",
    );
    undo_reopened(&mut live);
    assert!(!live.topic(&budget).fields.contains_key("summary"));
    assert_eq!(live.topic(&venue).fields["summary"], "Venue");
}

#[test]
fn undo_returns_a_row_that_both_topics_came_to_cite() {
    let mut live = aligned(&["It costs 40 euro", "We meet in the library", "It is free"]);
    let [budget, venue] = create(&mut live, ["Budget", "Venue"]);
    add(
        &mut live,
        &budget,
        "observation",
        "Costs 40 euro",
        1,
        "40 euro",
    );
    add(
        &mut live,
        &venue,
        "observation",
        "In the library",
        2,
        "library",
    );
    for (from, to) in [(&venue, &budget), (&budget, &venue)] {
        for venue_first in [true, false] {
            let (mut merged, mut apart) = (copy(&live), copy(&live));
            merge::combine(&mut merged.topics, from, to).unwrap();
            for of_venue in [venue_first, !venue_first] {
                let (own, old, text) = if of_venue {
                    (&venue, "In the library", "Entry is free")
                } else {
                    (&budget, "Costs 40 euro", "Costs nothing")
                };
                replace(&mut merged, to, old, text, 3, "free");
                replace(&mut apart, own, old, text, 3, "free");
            }
            same_as_apart(&mut merged, &apart, &[&budget, &venue]);
        }
    }
}

#[test]
fn undo_leaves_no_progress_of_the_other_topics_questions() {
    let mut live = aligned(&["It costs 40 euro", "Where do we meet?", "Maybe the library"]);
    let [budget, venue] = create(&mut live, ["Budget", "Venue"]);
    add(
        &mut live,
        &budget,
        "decision",
        "Costs 40 euro",
        1,
        "40 euro",
    );
    let place = ask(&mut live, &venue, "Where do we meet?", 2);
    answer(
        &mut live,
        &place,
        "tentative",
        "Library",
        3,
        "Maybe the library",
    );
    let apart = copy(&live);
    merge::combine(&mut live.topics, &venue, &budget).unwrap();
    assert_eq!(live.topic(&budget).fields["progress"], "partial");
    same_as_apart(&mut live, &apart, &[&budget, &venue]);
    assert!(!live.topic(&budget).fields.contains_key("progress"));
}

#[test]
fn undo_keeps_the_owner_that_each_topic_gave_a_shared_action() {
    let mut live = aligned(&["I call the hall", "Ok", "Thanks"]);
    let [budget, venue] = create(&mut live, ["Budget", "Venue"]);
    for (topic, owner) in [(&budget, "Ada"), (&venue, "Ben")] {
        ok(
            &mut live,
            json!([{"op":"add_fact","topic_id":topic,"kind":"action","text":"Call the hall",
            "turn_id":1,"quote":"call the hall","owner":owner}]),
        );
    }
    merge::combine(&mut live.topics, &venue, &budget).unwrap();
    hear(&mut live, 1, "hall", "hotel");
    let entry = entry_of(&live, &budget, "Call the hall");
    ok(
        &mut live,
        json!([{"op":"revise_source","topic_id":budget,"entry_id":entry,"turn_id":1,
        "quote":"call the hotel","reanchor":true}]),
    );
    undo_reopened(&mut live);
    for (topic, owner) in [(&budget, "Ada"), (&venue, "Ben")] {
        let facts = &live.topic(topic).related;
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].owner, owner);
        assert_eq!(facts[0].quote, "call the hotel");
        assert_eq!(quotes(&live, topic), ["call the hotel"]);
    }
}

#[test]
fn undo_keeps_an_earlier_reading_with_its_topic_after_a_withdrawal() {
    let mut live = aligned(&[
        "We expect ten guests",
        "Now twenty guests",
        "Say thirty guests",
    ]);
    let [budget, venue] = create(&mut live, ["Budget", "Venue"]);
    add(
        &mut live,
        &budget,
        "observation",
        "Ten guests",
        1,
        "ten guests",
    );
    replace(
        &mut live,
        &budget,
        "Ten guests",
        "Twenty guests",
        2,
        "twenty guests",
    );
    add(
        &mut live,
        &venue,
        "observation",
        "Twenty guests",
        2,
        "twenty guests",
    );
    for (from, to) in [(&venue, &budget), (&budget, &venue)] {
        let mut live = copy(&live);
        merge::combine(&mut live.topics, from, to).unwrap();
        hear(&mut live, 2, "twenty", "plenty");
        let entry = entry_of(&live, to, "Twenty guests");
        ok(
            &mut live,
            json!([{"op":"revise_source","topic_id":to,"entry_id":entry,"turn_id":2,
            "quote":"plenty guests","retract":true}]),
        );
        replace(
            &mut live,
            to,
            "Ten guests",
            "Thirty guests",
            3,
            "thirty guests",
        );
        undo_reopened(&mut live);
        assert_eq!(
            readings(live.topic(&budget)),
            json!([[
                ["Thirty guests", 3, "thirty guests"],
                [["Ten guests", 1, "ten guests"]]
            ]])
        );
        assert!(live.topic(&venue).related.is_empty());
        assert!(quotes(&live, &venue).is_empty());
    }
}

#[test]
fn a_requoted_fact_gets_its_own_row_beside_the_shared_one() {
    let mut live = aligned(&["We order 20 pumps", "Thanks"]);
    let [budget, venue] = create(&mut live, ["Budget", "Venue"]);
    add(
        &mut live,
        &budget,
        "observation",
        "Order pumps",
        1,
        "20 pumps",
    );
    add(
        &mut live,
        &budget,
        "observation",
        "Twenty are enough",
        1,
        "20 pumps",
    );
    add(
        &mut live,
        &venue,
        "observation",
        "Pumps are big",
        1,
        "pumps",
    );
    let reword = |live: &mut Live, topic: &str| {
        hear(live, 1, "20", "12");
        let entry = entry_of(live, topic, "Twenty are enough");
        ok(
            live,
            json!([{"op":"revise_source","topic_id":topic,"entry_id":entry,"turn_id":1,
            "quote":"12 pumps","text":"Twelve are enough"}]),
        );
    };
    let (mut merged, mut apart) = (copy(&live), copy(&live));
    merge::combine(&mut merged.topics, &budget, &venue).unwrap();
    reword(&mut merged, &venue);
    reword(&mut apart, &budget);
    assert_eq!(quotes(&apart, &budget), ["20 pumps", "12 pumps"]);
    same_as_apart(&mut merged, &apart, &[&budget, &venue]);
    for (mut live, topic) in [(apart, &budget), (merged, &budget)] {
        let entry = entry_of(&live, topic, "Twelve are enough");
        let split = ok(
            &mut live,
            json!([{"op":"split_topic","source_topic_id":topic,"new_title":"Amount",
            "move_entry_ids":[entry]}]),
        );
        let split = split[0]["topic_id"].as_str().unwrap();
        assert_eq!(quotes(&live, split), ["12 pumps"]);
        assert_eq!(live.topic(split).fields["evidence"]["quote"], "12 pumps");
    }
}

fn reanchor(live: &mut Live, topic: &str, text: &str, turn: u64, quote: &str) {
    let entry = entry_of(live, topic, text);
    ok(
        live,
        json!([{"op":"revise_source","topic_id":topic,"entry_id":entry,"turn_id":turn,
        "quote":quote,"reanchor":true}]),
    );
}

/// One change from Astra Live about the last of these captions.
fn listen(live: &mut Live, turn: usize, mut change: Value) {
    let before = live.topics.topics.clone();
    let turns = turns(&live.transcript, &live.rows, 0);
    change["turn_id"] = json!(turn);
    let data = json!({"changes":[change]});
    let board = &mut live.topics;
    conversation::merge(board, &before, &turns, turn - 1..turn, &data, Some("")).unwrap();
}

fn status(live: &Live, topic: &str) -> Value {
    json!(live.topic(topic).status)
}

#[test]
fn facts_reanchored_to_the_same_words_share_one_row() {
    let mut live = aligned(&["We order 20 pumps", "Thanks"]);
    let [budget, venue] = create(&mut live, ["Budget", "Venue"]);
    for (topic, text) in [(&budget, "A"), (&budget, "B"), (&venue, "C"), (&venue, "D")] {
        add(&mut live, topic, "observation", text, 1, "20 pumps");
    }
    for (from, to) in [(&venue, &budget), (&budget, &venue)] {
        for order in [["A", "B", "C", "D"], ["C", "A", "D", "B"]] {
            let (mut merged, mut apart) = (copy(&live), copy(&live));
            merge::combine(&mut merged.topics, from, to).unwrap();
            for live in [&mut merged, &mut apart] {
                hear(live, 1, "20", "12");
            }
            for text in order {
                let own = if "AB".contains(text) { &budget } else { &venue };
                reanchor(&mut merged, to, text, 1, "12 pumps");
                reanchor(&mut apart, own, text, 1, "12 pumps");
            }
            assert_eq!(quotes(&merged, to), ["12 pumps"]);
            assert_eq!(quotes(&apart, &budget), ["12 pumps"]);
            same_as_apart(&mut merged, &apart, &[&budget, &venue]);
        }
    }
}

#[test]
fn undo_does_not_bring_back_a_summary_that_was_cleared() {
    let mut live = aligned(&["It costs 40 euro", "We meet in the library", "Yes"]);
    let [budget, venue, other] = create(&mut live, ["Budget", "Venue", "Other"]);
    add(
        &mut live,
        &budget,
        "observation",
        "Costs 40 euro",
        1,
        "40 euro",
    );
    add(
        &mut live,
        &venue,
        "observation",
        "In the library",
        2,
        "library",
    );
    let cleared = |live: &Live, id: &str| !live.topic(id).fields.contains_key("summary");
    for later in [false, true] {
        let mut live = copy(&live);
        merge::combine(&mut live.topics, &venue, &budget).unwrap();
        if later {
            merge::combine(&mut live.topics, &other, &budget).unwrap();
        }
        ok(
            &mut live,
            json!([{"op":"update_topic","topic_id":budget,"summary":""}]),
        );
        for _ in 0..1 + usize::from(later) {
            undo_reopened(&mut live);
            assert!(cleared(&live, &budget));
        }
        assert!(!cleared(&live, &venue) && !cleared(&live, &other));
    }
    // Astra Live clears it with a fact that only the other topic holds.
    let mut merged = copy(&live);
    merge::combine(&mut merged.topics, &venue, &budget).unwrap();
    let entry = entry_of(&merged, &budget, "In the library");
    listen(
        &mut merged,
        3,
        json!({"id":budget,"replaces_id":entry,"kind":"observation","text":"Confirmed",
            "quote":"Yes","summary":""}),
    );
    undo_reopened(&mut merged);
    assert!(!cleared(&merged, &budget) && cleared(&merged, &venue));
}

#[test]
fn a_quote_has_no_range_if_a_caption_of_its_reading_has_none() {
    let mut live = aligned(&["We meet", "for Friday", "at noon", "Thanks"]);
    for cut in [
        ["for Friday at", "noon"],
        ["for", "Friday at noon"],
        ["for Friday", "at noon"],
    ] {
        editor(&mut live, boundary(&[2, 3], &cut));
    }
    for row in &mut live.rows {
        row.unjoin();
    }
    let range = |live: &Live| {
        let sources = Citations::new(&live.rows);
        let at = sources.resolve(3, "Friday at noon").unwrap();
        sources.span(at, 3, "Friday at noon").map(|s| s.range())
    };
    assert_eq!(range(&live).unwrap(), "00:01–00:03");
    live.rows[2].span = None;
    assert_eq!(range(&live), None);
}

#[test]
fn undo_returns_an_account_that_came_with_a_replaced_fact() {
    let mut live = aligned(&[
        "It costs 40 euro",
        "We meet in the library",
        "No, in the park",
    ]);
    let [budget, venue] = create(&mut live, ["Budget", "Venue"]);
    add(
        &mut live,
        &budget,
        "observation",
        "Costs 40 euro",
        1,
        "40 euro",
    );
    add(
        &mut live,
        &venue,
        "observation",
        "In the library",
        2,
        "library",
    );
    for (from, to) in [(&venue, &budget), (&budget, &venue)] {
        let (mut merged, mut apart) = (copy(&live), copy(&live));
        merge::combine(&mut merged.topics, from, to).unwrap();
        for (live, topic) in [(&mut merged, to), (&mut apart, &venue)] {
            let entry = entry_of(live, topic, "In the library");
            listen(
                live,
                3,
                json!({"id":topic,"replaces_id":entry,"kind":"observation","text":"In the park",
                    "quote":"in the park","known":"The park","state":"open"}),
            );
            // The caller retires a summary that the fact contradicts.
            let item = live.topics.topics.iter_mut();
            let item = item.into_iter().find(|t| topic_key(t) == *topic);
            item.unwrap().fields.remove("summary");
        }
        assert_eq!(merged.topic(to).fields["known"], "The park");
        same_as_apart(&mut merged, &apart, &[&budget, &venue]);
        assert!(!merged.topic(&budget).fields.contains_key("known"));
        assert_eq!(quotes(&merged, &budget), ["40 euro"]);
    }
}

#[test]
fn undo_of_every_merge_returns_the_status_after_one_automatic_answer() {
    let mut live = aligned(&["It costs 40 euro", "Where?", "When?", "In the park"]);
    let [a, b, c] = create(&mut live, ["A", "B", "C"]);
    add(&mut live, &a, "decision", "Costs 40 euro", 1, "40 euro");
    ask(&mut live, &b, "Where?", 2);
    ask(&mut live, &c, "When?", 3);
    for answered in ["Where?", "When?"] {
        for order in [[&b, &c], [&c, &b]] {
            let (mut merged, mut apart) = (copy(&live), copy(&live));
            for from in order {
                merge::combine(&mut merged.topics, from, &a).unwrap();
            }
            let own = if answered == "Where?" { &b } else { &c };
            for (live, topic) in [(&mut merged, &a), (&mut apart, own)] {
                listen(
                    live,
                    4,
                    json!({"id":topic,"quote":"In the park","intent":answered,
                        "state":"answered","known":"The park","gaps":[]}),
                );
            }
            for _ in 0..2 {
                undo_reopened(&mut merged);
            }
            for id in [&a, &b, &c] {
                assert_eq!(status(&merged, id), status(&apart, id), "{answered}");
            }
            assert_eq!(status(&merged, &a), "open");
        }
    }
}

#[test]
fn undo_does_not_bring_back_a_withdrawn_question() {
    let mut live = aligned(&["It costs 40 euro", "Where do we meet?", "Thanks"]);
    let [budget, venue, other] = create(&mut live, ["Budget", "Venue", "Other"]);
    add(
        &mut live,
        &budget,
        "observation",
        "Costs 40 euro",
        1,
        "40 euro",
    );
    add(&mut live, &venue, "observation", "Says thanks", 3, "Thanks");
    let place = ask(&mut live, &venue, "Where do we meet?", 2);
    for chained in [false, true] {
        for (from, to) in [(&venue, &budget), (&budget, &venue)] {
            let (mut merged, mut apart) = (copy(&live), copy(&live));
            merge::combine(&mut merged.topics, from, to).unwrap();
            let mut last = to;
            if chained {
                merge::combine(&mut merged.topics, to, &other).unwrap();
                last = &other;
            }
            for (live, topic) in [(&mut merged, last), (&mut apart, &venue)] {
                hear(live, 2, "Where", "There");
                ok(
                    live,
                    json!([{"op":"revise_source","topic_id":topic,"question_id":place,
                    "turn_id":2,"quote":"There do we meet?","retract":true}]),
                );
            }
            same_as_apart(&mut merged, &apart, &[&budget, &other]);
            assert!(merged.topic(&venue).questions.is_empty());
            assert_eq!(texts(&merged, &venue), ["Says thanks"]);
            assert_eq!(quotes(&merged, &venue), ["Thanks"]);
        }
    }
}

#[test]
fn undo_keeps_different_words_that_topics_cite_for_a_shared_action() {
    let mut live = aligned(&["I call the hall", "Ok", "Thanks"]);
    let [budget, venue] = create(&mut live, ["Budget", "Venue"]);
    add(
        &mut live,
        &budget,
        "action",
        "Call the hall",
        1,
        "call the hall",
    );
    add(&mut live, &venue, "action", "Call the hall", 1, "I call");
    let mut merged = copy(&live);
    merge::combine(&mut merged.topics, &venue, &budget).unwrap();
    hear(&mut merged, 1, "hall", "hotel");
    reanchor(&mut merged, &budget, "Call the hall", 1, "call the hotel");
    undo_reopened(&mut merged);
    assert_eq!(merged.topic(&budget).related[0].quote, "call the hotel");
    assert_eq!(quotes(&merged, &budget), ["call the hotel"]);
    assert_eq!(merged.topic(&venue).related[0].quote, "I call");
    assert_eq!(quotes(&merged, &venue), ["I call"]);
    // Words that the correction took from both move in both.
    let mut merged = copy(&live);
    merge::combine(&mut merged.topics, &venue, &budget).unwrap();
    hear(&mut merged, 1, "I call the hall", "We ring the hotel");
    reanchor(&mut merged, &budget, "Call the hall", 1, "ring the hotel");
    undo_reopened(&mut merged);
    for topic in [&budget, &venue] {
        assert_eq!(quotes(&merged, topic), ["ring the hotel"]);
        let proof = &merged.topic(topic).fields["evidence"];
        assert_eq!(proof["quote"], "ring the hotel");
    }
}

/// The journal of version 0.14.0. It traced rows and shared facts but kept
/// neither the destination's account nor copies.
fn without_sides(live: &mut Live) {
    for merge in live.topics.memory["merges"].as_array_mut().unwrap() {
        assert_eq!(merge["traced"], true);
        merge.as_object_mut().unwrap().remove("target");
        for pair in merge["shared"].as_array_mut().unwrap() {
            pair.as_array_mut().unwrap().truncate(2);
        }
    }
    let saved = json!(live.topics);
    live.topics = serde_json::from_value(saved).unwrap();
}

#[test]
fn undo_of_a_merge_from_before_the_upgrade_returns_later_changes() {
    let mut live = aligned(&[
        "It costs 40 euro",
        "Where do we meet?",
        "I call the hall",
        "In the library",
    ]);
    let [budget, venue, other] = create(&mut live, ["Budget", "Venue", "Other"]);
    add(
        &mut live,
        &budget,
        "decision",
        "Costs 40 euro",
        1,
        "40 euro",
    );
    let place = ask(&mut live, &venue, "Where do we meet?", 2);
    for (topic, owner) in [(&budget, "Ada"), (&venue, "Ben")] {
        ok(
            &mut live,
            json!([{"op":"add_fact","topic_id":topic,"kind":"action","text":"Call the hall",
            "turn_id":3,"quote":"call the hall","owner":owner}]),
        );
    }
    for chained in [false, true] {
        for automatic in [false, true] {
            let (mut merged, mut apart) = (copy(&live), copy(&live));
            merge::combine(&mut merged.topics, &venue, &budget).unwrap();
            let mut last = &budget;
            if chained {
                merge::combine(&mut merged.topics, &budget, &other).unwrap();
                last = &other;
            }
            without_sides(&mut merged);
            for (live, topic) in [(&mut merged, last), (&mut apart, &venue)] {
                if automatic {
                    listen(
                        live,
                        4,
                        json!({"id":topic,"quote":"In the library","intent":"Where do we meet?",
                            "state":"answered","known":"Library","gaps":[]}),
                    );
                } else {
                    answer(live, &place, "answered", "Library", 4, "In the library");
                    hear(live, 3, "hall", "hotel");
                    reanchor(live, topic, "Call the hall", 3, "call the hotel");
                }
            }
            if !automatic {
                reanchor(&mut apart, &budget, "Call the hall", 3, "call the hotel");
            }
            same_as_apart(&mut merged, &apart, &[&budget, &venue, &other]);
            assert!(!merged.topic(&budget).fields.contains_key("known"));
        }
    }
}

#[test]
fn undo_leaves_no_progress_in_a_topic_that_the_user_parked() {
    let mut live = aligned(&["It costs 40 euro", "Where do we meet?", "Maybe the library"]);
    let [budget, venue] = create(&mut live, ["Budget", "Venue"]);
    add(
        &mut live,
        &budget,
        "decision",
        "Costs 40 euro",
        1,
        "40 euro",
    );
    let place = ask(&mut live, &venue, "Where do we meet?", 2);
    answer(
        &mut live,
        &place,
        "tentative",
        "Library",
        3,
        "Maybe the library",
    );
    for older in [false, true] {
        let mut live = copy(&live);
        merge::combine(&mut live.topics, &venue, &budget).unwrap();
        if older {
            without_sides(&mut live);
        }
        let at = live.topics.topics.iter();
        let at = at.into_iter().position(|t| topic_key(t) == budget).unwrap();
        let _ = crate::desktop::A::Later(at).set_topic_status(&mut live.topics);
        undo_reopened(&mut live);
        let topic = live.topic(&budget);
        assert!(!topic.fields.contains_key("progress"));
        assert_eq!(topic.fields["manual"], true);
        assert_eq!(status(&live, &budget), "deferred");
        assert_eq!(live.topic(&venue).fields["progress"], "partial");
    }
}

fn act(live: &mut Live, topic: &str, turn: u64, quote: &str, owner: &str) {
    let op = json!([{"op":"add_fact","topic_id":topic,"kind":"action","text":"Call the hall",
        "turn_id":turn,"quote":quote,"owner":owner}]);
    ok(live, op);
}

#[test]
fn undo_of_older_nested_merges_returns_each_owner() {
    let mut live = aligned(&["I call the hall", "Thanks"]);
    let [a, b, c] = create(&mut live, ["A", "B", "C"]);
    for (topic, owner) in [(&a, "Ada"), (&b, "Ben"), (&c, "Cam")] {
        act(&mut live, topic, 1, "call the hall", owner);
    }
    for older in [false, true] {
        // The last topic holds the action itself, or takes it from A.
        for held in [true, false] {
            let mut live = copy(&live);
            if !held {
                let item = live.topics.topics.iter_mut().find(|t| topic_key(t) == c);
                item.unwrap().related.clear();
            }
            merge::combine(&mut live.topics, &b, &a).unwrap();
            merge::combine(&mut live.topics, &a, &c).unwrap();
            if older {
                without_sides(&mut live);
            }
            hear(&mut live, 1, "hall", "hotel");
            reanchor(&mut live, &c, "Call the hall", 1, "call the hotel");
            for _ in 0..2 {
                undo_reopened(&mut live);
            }
            let cam = if held { &[(&c, "Cam")][..] } else { &[] };
            for (topic, owner) in [(&a, "Ada"), (&b, "Ben")].iter().chain(cam) {
                let fact = &live.topic(topic).related[0];
                assert_eq!((&*fact.owner, &*fact.quote), (*owner, "call the hotel"));
            }
        }
    }
}

#[test]
fn reanchored_facts_keep_the_older_wording_of_their_own_row() {
    let mut live = aligned(&["We order 20 pumps", "Thanks"]);
    let [budget, venue, other] = create(&mut live, ["Budget", "Venue", "Other"]);
    for (topic, text, older) in [(&budget, "A", "Older A"), (&venue, "B", "Older B")] {
        add(&mut live, topic, "observation", text, 1, "20 pumps");
        let item = live
            .topics
            .topics
            .iter_mut()
            .find(|t| topic_key(t) == *topic);
        item.unwrap().fields["timeline"][0]["revisions"] = json!([older]);
    }
    for (from, to) in [(&venue, &budget), (&budget, &venue)] {
        for order in [&["A"][..], &["B"], &["A", "B"], &["B", "A"]] {
            for chained in [false, true] {
                let (mut merged, mut apart) = (copy(&live), copy(&live));
                merge::combine(&mut merged.topics, from, to).unwrap();
                let mut last = to;
                if chained {
                    merge::combine(&mut merged.topics, to, &other).unwrap();
                    last = &other;
                }
                for live in [&mut merged, &mut apart] {
                    hear(live, 1, "20", "12");
                }
                for text in order {
                    let own = if *text == "A" { &budget } else { &venue };
                    reanchor(&mut merged, last, text, 1, "12 pumps");
                    reanchor(&mut apart, own, text, 1, "12 pumps");
                }
                same_as_apart(&mut merged, &apart, &[&budget, &venue]);
                for (topic, older) in [(&budget, "Older A"), (&venue, "Older B")] {
                    let row = &merged.topic(topic).fields["timeline"][0];
                    assert_eq!(row["revisions"], json!([older]), "{order:?}");
                }
            }
        }
    }
}

#[test]
fn undo_returns_the_new_evidence_of_a_replaced_shared_action() {
    let mut live = aligned(&["I call the hall", "Ok", "Ben calls the park"]);
    let [budget, venue] = create(&mut live, ["Budget", "Venue"]);
    act(&mut live, &budget, 1, "call the hall", "");
    act(&mut live, &venue, 1, "I call", "");
    for (from, to) in [(&venue, &budget), (&budget, &venue)] {
        for corrected in [false, true] {
            let (mut merged, mut apart) = (copy(&live), copy(&live));
            merge::combine(&mut merged.topics, from, to).unwrap();
            if corrected {
                // Only the budget cites the corrected word.
                for (live, topic) in [(&mut merged, to), (&mut apart, &budget)] {
                    hear(live, 1, "hall", "hotel");
                    let shown = entry_of(live, topic, "Call the hall");
                    let quote = &live.topic(topic).related.iter();
                    let quote = quote.clone().find(|h| h.entry_id == shown).unwrap();
                    if quote.quote == "call the hall" {
                        reanchor(live, topic, "Call the hall", 1, "call the hotel");
                    }
                }
            }
            replace(
                &mut merged,
                to,
                "Call the hall",
                "Call the park",
                3,
                "the park",
            );
            for topic in [&budget, &venue] {
                replace(
                    &mut apart,
                    topic,
                    "Call the hall",
                    "Call the park",
                    3,
                    "the park",
                );
            }
            undo_reopened(&mut merged);
            for topic in [&budget, &venue] {
                let proof = |live: &Live| live.topic(topic).fields["evidence"].clone();
                assert_eq!(proof(&merged), proof(&apart));
                assert_eq!(proof(&merged)["turn_id"], 3);
            }
        }
    }
}

#[test]
fn undo_returns_a_supporting_citation_that_the_other_topic_also_listed() {
    let mut live = aligned(&[
        "We meet in the library",
        "The park is free",
        "So we meet there",
    ]);
    let [budget, venue, other] = create(&mut live, ["Budget", "Venue", "Other"]);
    add(
        &mut live,
        &budget,
        "observation",
        "Costs nothing",
        2,
        "is free",
    );
    add(
        &mut live,
        &venue,
        "observation",
        "In the library",
        1,
        "library",
    );
    // The other topic cites the same words or others from that caption.
    for support in ["is free", "The park"] {
        for (from, to) in [(&venue, &budget), (&budget, &venue)] {
            for chained in [false, true] {
                let (mut merged, mut apart) = (copy(&live), copy(&live));
                merge::combine(&mut merged.topics, from, to).unwrap();
                let mut last = to;
                if chained {
                    merge::combine(&mut merged.topics, to, &other).unwrap();
                    last = &other;
                }
                for (live, topic) in [(&mut merged, last), (&mut apart, &venue)] {
                    let entry = entry_of(live, topic, "In the library");
                    listen(
                        live,
                        3,
                        json!({"id":topic,"replaces_id":entry,"kind":"observation",
                            "text":"In the park","quote":"we meet there","known":"The park",
                            "state":"open","summary":"",
                            "support":[{"turn_id":2,"quote":support}]}),
                    );
                }
                same_as_apart(&mut merged, &apart, &[&budget, &venue, &other]);
                assert_eq!(quotes(&merged, &budget), ["is free"]);
                let own = ["library", support, "we meet there"];
                assert_eq!(quotes(&merged, &venue), own);
            }
        }
    }
}

#[test]
fn undo_returns_the_latest_summary_of_the_destination() {
    let mut live = aligned(&["It costs 40 euro", "We meet in the library", "No, a park"]);
    let [alpha, beta, other] = create(&mut live, ["Alpha", "Beta", "Other"]);
    add(
        &mut live,
        &alpha,
        "observation",
        "Costs 40 euro",
        1,
        "40 euro",
    );
    add(
        &mut live,
        &beta,
        "observation",
        "In the library",
        2,
        "library",
    );
    let summary = |live: &Live, id: &str| live.topic(id).fields.get("summary").cloned();
    let revise = json!({"op":"update_topic","topic_id":alpha,"summary":"Revised alpha"});
    for later in [false, true] {
        let mut live = copy(&live);
        merge::combine(&mut live.topics, &beta, &alpha).unwrap();
        if later {
            merge::combine(&mut live.topics, &other, &alpha).unwrap();
        }
        // Astra Live can write it with a fact of its own topic.
        for automatic in [false, true] {
            let mut live = copy(&live);
            if automatic {
                let change = json!({"id":alpha,"kind":"observation","text":"Costs 40 euro",
                    "quote":"40 euro","summary":"Revised alpha"});
                listen(&mut live, 1, change);
            } else {
                ok(&mut live, json!([revise]));
            }
            replace(
                &mut live,
                &alpha,
                "In the library",
                "In a park",
                3,
                "a park",
            );
            assert_eq!(summary(&live, &alpha), None);
            if later {
                // The topic still has the replaced fact.
                undo_reopened(&mut live);
                assert_eq!(summary(&live, &alpha), None);
            }
            undo_reopened(&mut live);
            assert_eq!(summary(&live, &alpha), Some(json!("Revised alpha")));
            assert_eq!(summary(&live, &beta), None);
        }
    }
    // The order of operations in one call does not matter.
    merge::combine(&mut live.topics, &beta, &alpha).unwrap();
    let entry = entry_of(&live, &alpha, "Costs 40 euro");
    let fact = json!({"op":"add_fact","topic_id":alpha,"replaces_entry_id":entry,
        "kind":"observation","text":"Costs a park","turn_id":3,"quote":"park"});
    ok(&mut live, json!([revise, fact]));
    replace(
        &mut live,
        &alpha,
        "In the library",
        "In a park",
        3,
        "a park",
    );
    undo_reopened(&mut live);
    assert_eq!(summary(&live, &alpha), Some(json!("Revised alpha")));
}

#[test]
fn undo_returns_the_progress_of_an_answer_beside_a_deferred_question() {
    let mut live = aligned(&["It costs 40 euro", "Where?", "When?", "Later", "No park"]);
    let [budget, venue] = create(&mut live, ["Budget", "Venue"]);
    add(
        &mut live,
        &budget,
        "decision",
        "Costs 40 euro",
        1,
        "40 euro",
    );
    ask(&mut live, &venue, "Where?", 2);
    for parked in [false, true] {
        if parked {
            let when = ask(&mut live, &venue, "When?", 3);
            answer(&mut live, &when, "deferred", "Later", 4, "Later");
        }
        for (from, to) in [(&venue, &budget), (&budget, &venue)] {
            let (mut merged, mut apart) = (copy(&live), copy(&live));
            merge::combine(&mut merged.topics, from, to).unwrap();
            for (live, topic) in [(&mut merged, to), (&mut apart, &venue)] {
                listen(
                    live,
                    5,
                    json!({"id":topic,"quote":"No park","intent":"Where?",
                        "state":"negative","known":"No park","gaps":[]}),
                );
            }
            same_as_apart(&mut merged, &apart, &[&budget, &venue]);
            let progress = if parked { "deferred" } else { "negative" };
            assert_eq!(merged.topic(&venue).fields["progress"], progress);
        }
    }
}

#[test]
fn a_question_that_both_topics_asked_is_revised_in_both() {
    let hall = "Where is the hall?";
    let mut live = aligned(&[hall, hall, hall, "It costs 40 euro"]);
    let topics = create(&mut live, ["Budget", "Venue", "Other"]);
    let [budget, venue, other] = &topics;
    for topic in &topics {
        add(
            &mut live,
            topic,
            "observation",
            "Costs 40 euro",
            4,
            "40 euro",
        );
    }
    // The captions in which each topic asked.
    let cases: [[&[u64]; 3]; 6] = [
        [&[1], &[1], &[]],
        [&[1], &[1], &[1]],
        [&[1], &[2], &[]],
        [&[2], &[1], &[1]],
        [&[1, 3], &[2, 3], &[]],
        [&[1, 3], &[2, 3], &[2]],
    ];
    for (case, turns) in cases.into_iter().enumerate() {
        let mut live = copy(&live);
        let mut ids = vec![];
        for (topic, turns) in topics.iter().zip(turns).filter(|(_, t)| !t.is_empty()) {
            let op = json!([{"op":"open_question","topic_id":topic,"text":hall,
                "intent":hall,"turn_ids":turns}]);
            let id = ok(&mut live, op)[0]["question_id"]
                .as_str()
                .unwrap()
                .to_owned();
            ids.push((topic, turns, id));
        }
        let orders = [
            [venue, budget, other],
            [budget, venue, other],
            [other, venue, budget],
        ];
        for (n, order) in orders.into_iter().enumerate() {
            for chained in [false, true] {
                let older = (case + n + usize::from(chained)) % 2 == 1;
                let mut joined = copy(&live);
                let [from, to, next] = order;
                merge::combine(&mut joined.topics, from, to).unwrap();
                let (mut last, mut held) = (to, &order[..2]);
                if chained {
                    merge::combine(&mut joined.topics, to, next).unwrap();
                    (last, held) = (next, &order[..]);
                }
                if older {
                    without_sides(&mut joined);
                }
                let asked = ids.iter().filter(|(topic, ..)| held.contains(topic));
                let asked = asked.collect::<Vec<_>>();
                for (way, turn) in (0..6).map(|n| (n % 3, 1 + n / 3)) {
                    let citing = asked.iter().filter(|(_, turns, _)| turns.contains(&turn));
                    let citing = citing.collect::<Vec<_>>();
                    // Any of the questions can name the one they share.
                    let named = if way == 1 {
                        asked.first()
                    } else {
                        asked.last()
                    };
                    if let Some((_, _, named)) = named.filter(|_| !citing.is_empty()) {
                        let (mut merged, mut apart) = (copy(&joined), copy(&live));
                        let revise = |live: &mut Live, topic: &str, id: &str, turn: u64| {
                            let mut op = json!({"op":"revise_source","topic_id":topic,
                                "question_id":id,"turn_id":turn,"quote":"Where is the hotel?"});
                            match way {
                                0 => op["reanchor"] = json!(true),
                                1 => op["text"] = json!("Where is the hotel?"),
                                _ => op["retract"] = json!(true),
                            }
                            ok(live, json!([op]));
                        };
                        hear(&mut merged, turn, "hall", "hotel");
                        hear(&mut apart, turn, "hall", "hotel");
                        revise(&mut merged, last, named, turn);
                        for (topic, _, id) in &citing {
                            revise(&mut apart, topic, id, turn);
                        }
                        // Each wording that is left has a question of its own.
                        let questions = |live: &Live, topic: &str| {
                            let asked = live.topic(topic).questions.iter();
                            asked.map(|q| q.text.clone()).collect::<Vec<_>>()
                        };
                        let mut shown = questions(&merged, last);
                        let all = held.iter().flat_map(|topic| questions(&apart, topic));
                        let all = all.collect::<BTreeSet<_>>();
                        shown.sort();
                        assert_eq!(shown, all.into_iter().collect::<Vec<_>>());
                        // The ones that were left can still change.
                        let next = 3 - turn;
                        let left = asked.iter().filter(|(topic, turns, _)| {
                            turns.contains(&next) && !apart.topic(topic).questions.is_empty()
                        });
                        let left = left.collect::<Vec<_>>();
                        if let Some((_, _, id)) = left.first() {
                            hear(&mut merged, next, "hall", "hotel");
                            hear(&mut apart, next, "hall", "hotel");
                            revise(&mut merged, last, id, next);
                            for (topic, _, id) in &left {
                                revise(&mut apart, topic, id, next);
                            }
                        }
                        same_as_apart(&mut merged, &apart, held);
                    }
                }
            }
        }
    }
}

#[test]
fn undo_returns_an_account_that_another_topics_question_could_have_taken() {
    let mut live = aligned(&["In town", "When?", "In the park"]);
    let [venue, time] = create(&mut live, ["Venue", "Time"]);
    add(&mut live, &venue, "observation", "In town", 1, "In town");
    ask(&mut live, &time, "When?", 2);
    for (from, to) in [(&venue, &time), (&time, &venue)] {
        for older in [false, true] {
            for (state, gaps) in [
                ("partial", json!(["Which entrance?"])),
                ("tentative", json!([])),
            ] {
                let (mut merged, mut apart) = (copy(&live), copy(&live));
                merge::combine(&mut merged.topics, from, to).unwrap();
                if older {
                    without_sides(&mut merged);
                }
                for (live, topic) in [(&mut merged, to), (&mut apart, &venue)] {
                    let entry = entry_of(live, topic, "In town");
                    listen(
                        live,
                        3,
                        json!({"id":topic,"replaces_id":entry,"kind":"observation",
                            "text":"In the park","quote":"the park","state":state,
                            "known":"The park","gaps":gaps,"summary":""}),
                    );
                }
                assert_eq!(json!(merged.topic(to).questions[0].state), "open");
                same_as_apart(&mut merged, &apart, &[&venue, &time]);
                let venue = merged.topic(&venue);
                assert_eq!(venue.fields["known"], "The park");
                if state == "partial" {
                    assert_eq!(venue.fields["progress"], state);
                    assert_eq!(venue.fields["gaps"], gaps);
                }
            }
        }
    }
}

#[test]
fn undo_keeps_partial_progress_that_rests_on_gaps() {
    let mut live = aligned(&[
        "It costs 40 euro",
        "Somewhere in town",
        "In the park",
        "When?",
    ]);
    let [budget, venue] = create(&mut live, ["Budget", "Venue"]);
    add(
        &mut live,
        &budget,
        "observation",
        "Costs 40 euro",
        1,
        "40 euro",
    );
    add(&mut live, &venue, "observation", "In town", 2, "in town");
    let note = |live: &mut Live, topic: &str| {
        let entry = entry_of(live, topic, "In town");
        listen(
            live,
            3,
            json!({"id":topic,"replaces_id":entry,"kind":"observation","text":"In the park",
                "quote":"the park","state":"partial","known":"The park",
                "gaps":["Which entrance?"],"summary":""}),
        );
    };
    for (from, to) in [(&venue, &budget), (&budget, &venue)] {
        for (older, during, pending) in (0..8).map(|n| (n & 1 > 0, n & 2 > 0, n & 4 > 0)) {
            let (mut merged, mut apart) = (copy(&live), copy(&live));
            for live in [&mut merged, &mut apart] {
                if pending {
                    ask(live, &budget, "When?", 4);
                }
                if !during {
                    note(live, &venue);
                }
            }
            merge::combine(&mut merged.topics, from, to).unwrap();
            if older {
                without_sides(&mut merged);
            }
            if during {
                note(&mut merged, to);
                note(&mut apart, &venue);
            }
            same_as_apart(&mut merged, &apart, &[&budget, &venue]);
            let venue = merged.topic(&venue);
            assert_eq!(venue.fields["progress"], "partial");
            assert_eq!(venue.fields["gaps"], json!(["Which entrance?"]));
            assert_ne!(
                merged.topic(&budget).fields.get("progress"),
                Some(&json!("partial"))
            );
        }
    }
}

#[test]
fn undo_returns_the_status_beside_a_question_that_two_topics_asked() {
    let mut live = aligned(&["Where?", "When?", "In the park"]);
    let [a, b, c] = create(&mut live, ["A", "B", "C"]);
    ask(&mut live, &a, "Where?", 1);
    for topic in [&b, &c] {
        ask(&mut live, topic, "When?", 2);
    }
    for older in [false, true] {
        let (mut merged, mut apart) = (copy(&live), copy(&live));
        merge::combine(&mut merged.topics, &b, &a).unwrap();
        merge::combine(&mut merged.topics, &a, &c).unwrap();
        if older {
            without_sides(&mut merged);
        }
        for (live, topic) in [(&mut merged, &c), (&mut apart, &a)] {
            listen(
                live,
                3,
                json!({"id":topic,"quote":"In the park","intent":"Where?",
                    "state":"answered","known":"The park","gaps":[]}),
            );
        }
        same_as_apart(&mut merged, &apart, &[&a, &b, &c]);
        assert_eq!(status(&merged, &a), "covered");
        assert_eq!(status(&merged, &b), "open");
    }
}

#[test]
fn a_question_stays_for_the_topic_whose_caption_is_not_muted() {
    let hall = "Where is the hall?";
    let mut live = aligned(&[hall, hall, "It costs 40 euro"]);
    let topics = create(&mut live, ["Budget", "Venue"]);
    let [budget, venue] = &topics;
    for (topic, turn) in topics.iter().zip(1..) {
        add(
            &mut live,
            topic,
            "observation",
            "Costs 40 euro",
            3,
            "40 euro",
        );
        ask(&mut live, topic, hall, turn);
    }
    for (from, to) in [(venue, budget), (budget, venue)] {
        for (older, muted) in [(false, 1), (true, 1), (false, 2), (true, 2)] {
            let (mut merged, mut apart) = (copy(&live), copy(&live));
            merge::combine(&mut merged.topics, from, to).unwrap();
            if older {
                without_sides(&mut merged);
            }
            for live in [&mut merged, &mut apart] {
                let mut lines = live
                    .transcript
                    .lines()
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                lines[muted - 1] = lines[muted - 1].replace("Ada", crate::live::MUTED);
                live.transcript = lines.join("\n");
                conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
            }
            assert_eq!(merged.topic(to).questions.len(), 1);
            same_as_apart(&mut merged, &apart, &[budget, venue]);
        }
    }
}

fn mute(live: &mut Live, turn: usize) {
    let mut lines = live
        .transcript
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    lines[turn - 1] = lines[turn - 1].replace("Ada", crate::live::MUTED);
    live.transcript = lines.join("\n");
    conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
}

/// Correct a caption and revise the question that cites it.
fn revise(live: &mut Live, topic: &str, id: &str, turn: u64, way: Value) -> Value {
    let op = json!({"op":"revise_source","topic_id":topic,"question_id":id,"turn_id":turn,
        "quote":live.rows[turn as usize - 1].visible()});
    let op = [op, way]
        .into_iter()
        .flat_map(|v| v.as_object().unwrap().clone());
    live.board(json!([op.collect::<serde_json::Map<_, _>>()]))
}

/// Two topics that ask the same, each in its own captions.
fn askers(captions: &[&str], turns: [&[u64]; 2]) -> (Live, [String; 2], [String; 2]) {
    let mut live = aligned(captions);
    let topics = create(&mut live, ["A", "B"]);
    let last = captions.len() as u64;
    let ids = [0, 1].map(|n| {
        let topic = &topics[n];
        add(
            &mut live,
            topic,
            "observation",
            topic,
            last,
            captions[captions.len() - 1],
        );
        let op = json!([{"op":"open_question","topic_id":topic,"text":"Where is the hall?",
            "intent":"hall","turn_ids":turns[n]}]);
        ok(&mut live, op)[0]["question_id"]
            .as_str()
            .unwrap()
            .to_owned()
    });
    (live, topics, ids)
}

fn join(live: &Live, older: bool, from: &str, to: &str) -> Live {
    let mut merged = copy(live);
    merge::combine(&mut merged.topics, from, to).unwrap();
    if older {
        without_sides(&mut merged);
    }
    merged
}

const HALL: &str = "Where is the hall?";

#[test]
fn a_muted_question_does_not_take_the_place_of_a_withdrawn_one() {
    let (live, [a, b], [qa, qb]) = askers(&[HALL, HALL, "Ok"], [&[1], &[2]]);
    for older in [false, true] {
        for (from, to, own, other, turn) in [(&b, &a, &qa, 2, 1), (&a, &b, &qb, 1, 2)] {
            let (mut merged, mut apart) = (join(&live, older, from, to), copy(&live));
            for live in [&mut merged, &mut apart] {
                mute(live, other);
                hear(live, turn, "hall", "hotel");
                let reply = revise(live, to, own, turn, json!({"retract":true}));
                assert_eq!(statuses(&reply), ["ok"]);
            }
            assert!(merged.topic(to).questions.is_empty());
            same_as_apart(&mut merged, &apart, &[&a, &b]);
        }
    }
}

#[test]
fn the_id_of_a_withdrawn_question_leads_nowhere() {
    let (live, [a, b], [qa, qb]) = askers(&[HALL, HALL, "On the left"], [&[1], &[2]]);
    for older in [false, true] {
        for (from, to, own, other, turn) in [(&b, &a, &qa, &qb, 2), (&a, &b, &qb, &qa, 1)] {
            for muted in [false, true] {
                let (mut merged, mut apart) = (join(&live, older, from, to), copy(&live));
                for (live, topic) in [(&mut merged, to), (&mut apart, from)] {
                    if muted {
                        mute(live, turn as usize);
                    } else {
                        hear(live, turn, "hall", "hotel");
                        let reply = revise(live, topic, other, turn, json!({"retract":true}));
                        assert_eq!(statuses(&reply), ["ok"]);
                    }
                }
                let refused = |live: &mut Live| {
                    let left = json!(live.topics.topics);
                    let reply = live.board(json!([{"op":"update_question","question_id":other,
                        "state":"answered","answer":"Left","answer_turn_id":3,
                        "answer_quote":"On the left"}]));
                    assert_eq!(reply["results"][0]["code"], "unknown_question");
                    let reply = revise(live, to, other, 3 - turn, json!({"retract":true}));
                    assert_eq!(reply["results"][0]["code"], "unknown_open_question");
                    assert_eq!(json!(live.topics.topics), left);
                };
                refused(&mut merged);
                same_as_apart(&mut merged, &apart, &[&a, &b]);
                refused(&mut merged);
                assert_eq!(merged.topic(to).questions[0].question_id, *own);
            }
        }
    }
    // Undo also forgets one that an earlier version left.
    let mut merged = join(&live, false, &b, &a);
    merged.topics.memory["question_aliases"]["q-9"] = json!(qa);
    undo_reopened(&mut merged);
    assert_eq!(merged.topics.memory["question_aliases"], json!({}));
}

#[test]
fn a_correction_withdraws_only_what_cited_the_old_words() {
    let caption = "The hall, where is the exit";
    let mut live = aligned(&[caption, "Ok"]);
    let [a, b] = create(&mut live, ["A", "B"]);
    for (topic, quote) in [(&a, "The hall"), (&b, "where is the exit")] {
        add(&mut live, topic, "observation", topic, 2, "Ok");
        listen(
            &mut live,
            1,
            json!({"id":topic,"kind":"question","text":HALL,"question_text":HALL,
                "intent":"hall","quote":quote}),
        );
        add(
            &mut live,
            topic,
            "observation",
            "Asks for the way",
            1,
            quote,
        );
    }
    crate::desktop::agent_tools::ensure_ids(&mut live.topics);
    let asked = |live: &Live, topic: &str| live.topic(topic).questions[0].question_id.clone();
    for (older, heard) in [
        (false, "exit"),
        (true, "exit"),
        (false, "hall"),
        (true, "hall"),
    ] {
        for (from, to) in [(&b, &a), (&a, &b)] {
            for way in [
                json!({"retract":true}),
                json!({"reanchor":true}),
                json!({"text":"Where do we go?"}),
            ] {
                let (mut merged, mut apart) = (join(&live, older, from, to), copy(&live));
                let own = if heard == "exit" { &b } else { &a };
                for (live, topic) in [(&mut merged, to), (&mut apart, own)] {
                    hear(live, 1, heard, "door");
                    let id = asked(live, topic);
                    let reply = revise(live, topic, &id, 1, way.clone());
                    assert_eq!(statuses(&reply), ["ok"], "{reply}");
                    // A fact that both topics hold follows the same rule.
                    let mut op = json!({"op":"revise_source","topic_id":topic,"turn_id":1,
                        "entry_id":entry_of(live, topic, "Asks for the way"),
                        "quote":live.rows[0].visible()});
                    op.as_object_mut()
                        .unwrap()
                        .extend(way.as_object().unwrap().clone());
                    if way.get("text").is_some() {
                        op["text"] = json!("Asks where we go");
                    }
                    ok(live, json!([op]));
                }
                let all = [&a, &b].into_iter().flat_map(|topic| texts(&apart, topic));
                let mut all = all.collect::<Vec<_>>();
                let mut shown = texts(&merged, to);
                all.sort();
                all.dedup();
                shown.sort();
                assert_eq!(shown, all, "{way}");
                same_as_apart(&mut merged, &apart, &[&a, &b]);
            }
        }
    }
}

#[test]
fn a_split_leaves_the_entry_of_a_topic_that_still_asks() {
    for turns in [[&[1u64, 3][..], &[2, 3][..]], [&[1], &[2]], [&[1], &[1]]] {
        let (live, [a, b], [qa, qb]) = askers(&[HALL, HALL, HALL, "Ok"], turns);
        for (older, reworded) in [(false, false), (false, true), (true, false), (true, true)] {
            for (from, to, own) in [(&b, &a, &qa), (&a, &b, &qb)] {
                let turn = live.topic(to).questions[0].sources[0]["turn_id"]
                    .as_u64()
                    .unwrap();
                let (mut merged, mut apart) = (join(&live, older, from, to), copy(&live));
                if reworded {
                    hear(&mut merged, turn, "hall", "hotel");
                    hear(&mut apart, turn, "hall", "hotel");
                    let way = json!({"text":"Where is the hotel?"});
                    revise(&mut merged, to, own, turn, way.clone());
                    for (topic, id) in [(&a, &qa), (&b, &qb)] {
                        let asked = &apart.topic(topic).questions[0].sources;
                        if asked.iter().any(|s| s["turn_id"] == turn) {
                            revise(&mut apart, topic, id, turn, way.clone());
                        }
                    }
                }
                let split = |live: &mut Live| {
                    let op = json!([{"op":"split_topic","source_topic_id":to,
                        "new_title":"C","move_entry_ids":[own]}]);
                    ok(live, op)[0]["topic_id"].as_str().unwrap().to_owned()
                };
                let new = [split(&mut merged), split(&mut apart)];
                // Each question that is left has its entry, and no other has.
                let listed = |live: &Live, topic: &str| {
                    let item = live.topic(topic);
                    let asked = item.questions.iter().map(|q| q.text.clone());
                    let entries = item
                        .related
                        .iter()
                        .filter(|h| h.kind == crate::store::Kind::Question);
                    let entries = entries.map(|h| h.text.clone());
                    (asked.collect::<Vec<_>>(), entries.collect::<Vec<_>>())
                };
                let (asked, entries) = listed(&merged, to);
                assert_eq!(asked, entries);
                // The new topic has the entries of everyone who asked.
                let mut moved = listed(&merged, &new[0]);
                moved.1.dedup();
                assert_eq!(moved, listed(&apart, &new[1]));
                undo_reopened(&mut merged);
                for topic in [&a, &b] {
                    assert_eq!(listed(&merged, topic), listed(&apart, topic));
                    let related = |live: &Live| readings(live.topic(topic));
                    assert_eq!(related(&merged), related(&apart), "{turns:?} {reworded}");
                }
            }
        }
    }
}

fn split_question(live: &mut Live, topic: &str, id: &str) -> String {
    let op = json!([{"op":"split_topic","source_topic_id":topic,
        "new_title":"C","move_entry_ids":[id]}]);
    ok(live, op)[0]["topic_id"].as_str().unwrap().to_owned()
}

#[test]
fn a_question_that_was_split_off_does_not_lead_to_the_others() {
    let (live, [a, b], [qa, qb]) = askers(&[HALL, "Ok"], [&[1], &[1]]);
    for older in [false, true] {
        for (from, to, own, other) in [(&b, &a, &qa, &qb), (&a, &b, &qb, &qa)] {
            let (mut merged, mut apart) = (join(&live, older, from, to), copy(&live));
            for live in [&mut merged, &mut apart] {
                let new = split_question(live, to, own);
                hear(live, 1, "hall", "hotel");
                let reply = revise(live, &new, own, 1, json!({"text":"Where is the hotel?"}));
                assert_eq!(statuses(&reply), ["ok"]);
            }
            let reply = merged.board(json!([{"op":"update_question","question_id":other,
                "state":"answered","answer":"Ok","answer_turn_id":2,"answer_quote":"Ok"}]));
            assert_eq!(reply["results"][0]["code"], "unknown_question");
            same_as_apart(&mut merged, &apart, &[&a, &b]);
        }
    }
}

#[test]
fn a_split_leaves_the_entry_of_a_topic_that_no_longer_asks() {
    let (live, [a, b], [qa, qb]) = askers(&[HALL, HALL, HALL, "Ok"], [&[1, 3], &[2, 3]]);
    for older in [false, true] {
        for (from, to, other, muted) in [(&b, &a, &qb, 1), (&a, &b, &qa, 2)] {
            let (mut merged, mut apart) = (join(&live, older, from, to), copy(&live));
            for (live, topic) in [(&mut merged, to), (&mut apart, from)] {
                mute(live, muted);
                split_question(live, topic, other);
            }
            assert!(texts(&merged, to).contains(&HALL.to_owned()));
            same_as_apart(&mut merged, &apart, &[&a, &b]);
        }
    }
}

#[test]
fn a_summary_outlives_evidence_that_was_muted_before_it() {
    let mut live = aligned(&["We rent a hall", "We order pumps", "Thanks"]);
    let [a, b] = create(&mut live, ["A", "B"]);
    add(&mut live, &a, "decision", "Hall", 1, "rent a hall");
    add(&mut live, &b, "observation", "Polite", 3, "Thanks");
    for older in [false, true] {
        let (mut merged, mut apart) = (join(&live, older, &b, &a), copy(&live));
        for live in [&mut merged, &mut apart] {
            mute(live, 1);
            add(live, &a, "decision", "Pumps", 2, "order pumps");
            ok(
                live,
                json!([{"op":"update_topic","topic_id":a,"summary":"We order pumps."}]),
            );
        }
        undo_reopened(&mut merged);
        for live in [&mut merged, &mut apart] {
            conversation::reconcile_turns(&mut live.topics, &live.transcript, &live.rows);
            // The merged topic numbers its entries on.
            let at = live.topics.topics.iter().position(|t| topic_key(t) == a);
            live.topics.topics[at.unwrap()].related[0].entry_id = "e".into();
        }
        same_as_apart(&mut merged, &apart, &[&a, &b]);
        assert_eq!(merged.topic(&a).fields["summary"], "We order pumps.");
    }
}
