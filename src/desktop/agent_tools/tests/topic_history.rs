use super::*;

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
