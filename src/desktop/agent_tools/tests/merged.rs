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
    let mut topic = json!(topic);
    topic.as_object_mut().unwrap().remove("next_entry");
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
