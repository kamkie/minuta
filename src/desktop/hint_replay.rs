//! Compare providers at recorded request boundaries using one evolving board.
use super::*;
use crate::notes::{Account, Extra, ask};

#[tokio::test]
#[ignore = "uses the personal OpenAI and Gemini profiles with a saved transcript"]
async fn saved_hint_comparison() {
    replay(false).await;
}

#[tokio::test]
#[ignore = "uses the personal OpenAI profile for a shared board and hint socket"]
async fn saved_socket_replay() {
    replay(true).await;
}

async fn replay(socket: bool) {
    let scratch = tempfile::tempdir().unwrap();
    let session = crate::notes::Session::default();
    let dir = PathBuf::from(std::env::var_os("MINUTA_HINT_REPLAY").unwrap());
    let read = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap();
    let rows: Vec<TranscriptTurn> = serde_json::from_str(&read("turns.json")).unwrap();
    let account = Account {
        root: dir.parent().unwrap(),
        profile: "personal",
    };
    let mut board = store::MeetingTopics::default();
    let mut runs = ["gemini-4-helium", "gpt-6.1-terra"]
        .map(|model| (model, store::MeetingTopics::default(), Vec::<Hint>::new()));
    let mut previous = 0;
    let mut costs = 0.;
    let mut input = 0;
    let mut cached = 0;
    let mut calls = 0;
    let mut last_ms = 0;
    for line in read("app.log").lines() {
        let log: Value = serde_json::from_str(line).unwrap();
        let event = &log["event"];
        if event["kind"] != "hint_started" {
            continue;
        }
        let ms = event["ms"].as_u64().unwrap();
        let count = event["turns"].as_u64().unwrap() as usize;
        let batch = rows
            .iter()
            .filter(|r| r.turn_id <= count as u64)
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(batch.len(), count);
        let text = batch
            .iter()
            .map(|r| {
                let span = r.span.unwrap();
                let sec = span.start / 1000;
                format!(
                    "[{:02}:{:02}] {} · {}",
                    sec / 60,
                    sec % 60,
                    if span.source == 0 { "Ja" } else { "Rozmówcy" },
                    r.visible()
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        if count > previous {
            let first = batch
                .iter()
                .position(|r| r.turn_id > previous as u64)
                .unwrap();
            let extra = Extra {
                turns: turns(&text, &batch, 0),
                first_new: first,
                live: socket.then(|| {
                    (
                        session.clone(),
                        scratch.path().to_owned(),
                        turns(&text, &batch, count.saturating_sub(12).min(first)),
                    )
                }),
                topics: board.topics.clone(),
                effort: "none".into(),
                ..Default::default()
            };
            let raw = ask(
                &account,
                "gpt-6.1-terra",
                "memory",
                prompt("summary_prompt"),
                "",
                &text,
                "",
                &extra,
                |_| {},
            )
            .await
            .unwrap_or_else(|e| panic!("{}", e.message()))
            .text
            .unwrap();
            merge_memory(
                &mut board,
                &text,
                &batch,
                &raw,
                first..count,
                MemoryContext {
                    before: &extra.topics,
                    active: &[],
                    notes: Some(""),
                },
            )
            .unwrap();
            previous = count;
        }
        for (model, state, live) in &mut runs {
            if socket && *model != "gpt-6.1-terra" {
                continue;
            }
            state.topics.clone_from(&board.topics);
            for h in &mut *live {
                h.remaining = h
                    .remaining
                    .saturating_sub(Duration::from_millis(ms.saturating_sub(last_ms)));
                h.hidden |= h.remaining.is_zero() || !hints::subject_open(state, h);
            }
            let focus = hint_focus(&batch, "", false);
            let mut run = hints::HintRun {
                prior: live
                    .iter()
                    .filter(|h| !h.hidden)
                    .map(|h| (h.hint_id, h.clone()))
                    .collect(),
                invited: true,
                commentary: focus.is_some(),
                echoes: hints::spoken(&text),
                ..Default::default()
            };
            let current = run
                .prior
                .iter()
                .enumerate()
                .map(|(i, (_, h))| {
                    let mut v = snapshot(h);
                    v["index"] = json!(i);
                    v
                })
                .collect::<Vec<_>>();
            let history = state.memory["history"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let extra = Extra {
                topics: state.topics.clone(),
                live: socket.then(|| {
                    (
                        session.clone(),
                        scratch.path().to_owned(),
                        turns(
                            &text,
                            &batch,
                            history_start(&text, 6000).min(count.saturating_sub(12)),
                        ),
                    )
                }),
                effort: if model.starts_with("gpt") {
                    "none"
                } else {
                    "minimal"
                }
                .into(),
                recent_hints: history
                    .iter()
                    .rev()
                    .take(12)
                    .rev()
                    .map(|h| format!("{} [{}]", h["text"], h["intent"]))
                    .collect(),
                guidance: json!({"commentary":focus.map(|r|json!({"turn_id":r.turn_id,"text":r.visible()})),
                "current":current,"resolved":state.memory["resolved_hints"],"while_listening":true,
                "recent_evidence":batch.iter().rev().take(3).map(|r|json!({"turn_id":r.turn_id,"text":r.visible()})).collect::<Vec<_>>(),
                "minuta":{"models":[{"task":"memory","model":"gpt-6.1-terra"},{"task":"hint","model":model}],"elapsed_ms":ms,"transcription":"gpt-live-transcribe"}}),
                ..Default::default()
            };
            let start = Instant::now();
            let reply = ask(
                &account,
                model,
                "hint",
                prompt("hint_prompt"),
                "",
                &text,
                "",
                &extra,
                |_| {},
            )
            .await
            .unwrap_or_else(|e| panic!("{}", e.message()));
            calls += 1;
            if let Some(usd) = reply.charge.usd {
                costs += usd;
            } else if socket {
                panic!("missing hint charge");
            }
            input += reply.charge.input;
            cached += reply.charge.cached;
            let raw = reply.text.unwrap();
            let items = hints::records(&raw);
            assert!(!items.is_empty(), "{raw}");
            run.dismiss(&items, &batch, &batch, state, live);
            let outcome = run.publish(&raw, state, live, ms);
            println!(
                "REPLAY {}",
                json!({"ms":ms,"model":model,"latency":start.elapsed().as_millis(),"usd":reply.charge.usd,"input":reply.charge.input,"cached":reply.charge.cached,"outcome":outcome,"shown":state.memory["history"].as_array().into_iter().flatten().skip(history.len()).collect::<Vec<_>>()})
            );
        }
        last_ms = ms;
    }
    assert!(previous > 0);
    if socket {
        crate::diagnostics::flush();
        let log = std::fs::read_to_string(scratch.path().join("app.log")).unwrap();
        let hits = log
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|row| row["event"]["event"] == "fork_hit")
            .count();
        println!(
            "HINTS {calls} calls, {hits} fork hits, {input} input, {cached} cached, {costs:.5} USD"
        );
        assert!(hits > 0 && input > 0);
    }
}
