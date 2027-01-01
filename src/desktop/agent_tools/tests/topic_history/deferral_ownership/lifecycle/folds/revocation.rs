use super::*;

fn hidden_owner() -> (Live, String, String) {
    let (mut live, a, b) = fixture();
    ask(&mut live, &b, "Who is covering?", "cover", 1);
    action(&mut live, &a, AID);
    defer(&mut live, "q-1");
    park(&mut live, &a);
    let mut op = answer("q-2", 4, "Nobody is available.");
    op["state"] = json!("deferred");
    apply(&mut live, op);
    park(&mut live, &b);
    merge_topics(&mut live, &a, &b);
    assert!(live.topic(&b).questions[0].follow_up.is_none());
    (live, a, b)
}

fn revised_quote_returns(intermediate: &str, reanchor: bool) {
    let (mut live, a, b) = hidden_owner();
    let key = entry(&live, &b, AID);
    for (quote, preserve) in [
        ("Checking again.", true),
        (intermediate, false),
        ("Checking again.", reanchor),
    ] {
        live.rows[2].edit_wording(quote.into());
        let mut op =
            json!({"op":"revise_source","topic_id":b,"entry_id":key,"turn_id":3,"quote":quote});
        if preserve {
            op["reanchor"] = json!(true);
        } else {
            op["text"] = json!(AID);
        }
        apply(&mut live, op);
    }
    undo(&mut live, true);
    assert!(live.topic(&a).questions[0].follow_up.is_none());
}

#[test]
fn ordinary_revision_back_to_a_reanchored_quote_keeps_the_link_revoked() {
    revised_quote_returns("Checking now.", false);
}

#[test]
fn reanchor_after_an_ordinary_revision_keeps_the_link_revoked() {
    revised_quote_returns("Checking now.", true);
    revised_quote_returns(PARK, true);
}

#[test]
fn reverting_action_text_or_kind_cannot_restore_a_hidden_link() {
    for (kind, text) in [("action", "Arrange new cover."), ("observation", AID)] {
        let (mut live, a, b) = hidden_owner();
        let key = entry(&live, &b, AID);
        apply(
            &mut live,
            json!({"op":"update_topic","topic_id":b,"status":"open"}),
        );
        for (kind, text) in [(kind, text), ("action", AID)] {
            apply(
                &mut live,
                json!({"op":"add_fact","topic_id":b,"replaces_entry_id":key,
                "kind":kind,"text":text,"turn_id":3,"quote":PARK}),
            );
        }
        undo(&mut live, true);
        assert!(live.topic(&a).questions[0].follow_up.is_none(), "{kind}");
    }
}
