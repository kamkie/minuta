use super::*;
use crate::store::AnswerState;

#[gpui_kit::test]
fn answers_use_saved_corrections_without_losing_sibling_operations(
    cx: &mut gpui_kit::TestAppContext,
) {
    for (case, quote, accepted) in [
        ("corrected", "Beth brings the rice", true),
        ("original", "Ben brings the rice", true),
        ("shared", "brings the rice", true),
        ("partial", "eth brings the rice", false),
        ("invented", "Sue brings the rice", false),
        ("save_failed", "Beth brings the rice", false),
        ("invalid", "Beth brings the rice", false),
        ("mixed", "Beth brings the rice", false),
    ] {
        let (Recording { f, dir, context }, agent) =
            record_with_persistence(cx, AgentAudio::Single, false);
        capture(&dir);
        let mut server = attach(&f, &agent, context.path());
        let script = f.rt.spawn(async move {
            server.temporary_or_resume(false).await;
            server.speech("dinner", &[1,2,3]).await;
            let mut fields = card("Confirm the pickup time", json!([3]));
            fields["hint_ops"][0]["topic_id"]=json!("new-1");
            fields["board_ops"]=json!([
                {"op":"create_topic","title":"Dinner","ref":"new-1","summary":null},
                {"op":"open_question","topic_id":"new-1","text":"Who brings the rice?","intent":"delivery","turn_ids":[2],"ref":"new-2","known":null,"gaps":null},
                {"op":"update_question","question_id":"new-2","state":"answered","answer":"Beth","answer_turn_id":3,"answer_quote":quote,"known":null,"gaps":null,"speaker_independent":null},
                {"op":"add_fact","topic_id":"new-1","kind":"action","text":"Collect rice on Friday.","turn_id":3,"quote":"rice on Friday","replaces_entry_id":null,"owner":null,"deadline":null},
                {"op":"add_fact","topic_id":"new-1","kind":"action","text":"Ask Beth.","turn_id":3,"quote":"Beth brings","replaces_entry_id":null,"owner":null,"deadline":null}
            ]);
            fields["note_ops"]=complete_note();
            fields["transcript_ops"]=json!([
                {"op":"correct","turn_id":3,"heard":"Ben","likely":"Beth","reason":"Audio",
                 "confidence":if case=="invalid" {0.5} else {1.0},"vocabulary":null},
                {"op":"correct","turn_id":1,"heard":"missing","likely":"absent","reason":"Audio","confidence":1.0,"vocabulary":null}
            ]);
            if case=="mixed" {
                fields["transcript_ops"][1]=json!({"op":"attribute","turn_id":99,"speaker":"Ada","parts":null,"reason":"Audio"});
            }
            server.answer("dinner",&update(fields),100).await;
            let p=server.begin("next").await;
            let results = &state(&p)["last_results"];
            let board=&results["board_ops"];
            assert_eq!(board[2]["status"]=="ok",accepted,"{case} {results}");
            if !accepted {assert_eq!(board[2]["code"],"quote_not_found","{case} {results}");}
            assert_eq!(board[3]["status"],"ok","{results}");
            assert_eq!(board[4]["code"],"quote_not_found","{results}");
            assert_eq!(results["hint_ops"][0]["status"],"ok","{case} {results}");
            assert_eq!(results["note_ops"][2]["status"],"ok","{results}");
            let transcript=&results["transcript_ops"];
            if case=="save_failed" {
                assert_eq!(transcript["code"],"save_failed","{results}");
            } else {
                assert_eq!(transcript[0]["status"]=="ok",case!="invalid","{results}");
                assert_eq!(transcript[1]["status"],"invalid","{results}");
            }
            server.answer("next",&update(json!({})),200).await;
            assert!(server.receive().await.is_none());
        });
        spin(&f);
        let blocker = dir.join("turns.tmp");
        if case == "save_failed" {
            std::fs::create_dir(&blocker).unwrap();
        }
        update_hint(&f, cx);
        f.until(cx, idle);
        if case == "save_failed" {
            std::fs::remove_dir(blocker).unwrap();
        }
        act(&f, cx, |v, _, cx| {
            assert_eq!(
                v.transcript.contains("Beth"),
                !matches!(case, "invalid" | "save_failed"),
                "{case}"
            );
            let q = &v.topics.topics[0].questions[0];
            assert_eq!(q.state == AnswerState::Answered, accepted, "{case}");
            if accepted {
                let expected = if case == "shared" {
                    "brings the rice"
                } else {
                    "Ben brings the rice"
                };
                assert_eq!(q.answer.as_ref().unwrap()["quote"], expected);
            }
            assert_eq!(visible(v), ["Confirm the pickup time"], "{case}");
            say(v, LATER, 60_000, cx);
        });
        update_now(&f, cx);
        f.until(cx, idle);
        end(&f, cx, agent);
        f.rt.block_on(script).unwrap();
    }
}
