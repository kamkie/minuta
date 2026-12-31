//! Opt-in replay of a saved meeting through an Astra Agent thread.
use super::AgentAudio;
use crate::{
    desktop::delta::replay::{Lane, Outcome, PRIVATE, limit, overlap, replay, run, sample, source},
    quality::WebSearch,
    store,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

/// A choice from the environment. A typo must not start a paid run.
fn choice<T: Default + serde::de::DeserializeOwned>(name: &str, allowed: &[&str]) -> T {
    let Ok(value) = std::env::var(name) else {
        return T::default();
    };
    assert!(
        allowed.contains(&value.as_str()),
        "{name} is one of {allowed:?}"
    );
    serde_json::from_value(json!(value)).unwrap()
}

/// The history file of a thread, which Codex Desktop reads too.
fn rollout(dir: &Path, id: &str) -> Option<PathBuf> {
    let mut pending = vec![dir.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if entry.file_name().to_string_lossy().contains(id) {
                return Some(path);
            }
        }
    }
    None
}

/// What the history holds, by the kind of its entries.
fn entries(history: &str) -> BTreeMap<String, usize> {
    let mut kinds = BTreeMap::new();
    for line in history.lines() {
        let Ok(line) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let kind = line["payload"]["type"].as_str().or(line["type"].as_str());
        *kinds.entry(kind.unwrap_or("other").to_owned()).or_default() += 1;
    }
    kinds
}

/// Uses the local Codex ChatGPT plan. The thread stays in Codex Desktop, and
/// the copied meeting stays on disk because the thread refers to it.
#[gpui_kit::test]
#[ignore]
fn astra_agent_replay(cx: &mut gpui_kit::TestAppContext) {
    let audio = choice::<AgentAudio>("MINUTA_AGENT_AUDIO", &["off", "ephemeral", "single"]);
    let persist = match std::env::var("MINUTA_AGENT_PERSIST").as_deref() {
        Ok("0") => false,
        Ok("1") | Err(std::env::VarError::NotPresent) => true,
        _ => panic!("MINUTA_AGENT_PERSIST must be 1 or 0"),
    };
    let search = choice::<WebSearch>("MINUTA_AGENT_WEB_SEARCH", &["disabled", "cached", "live"]);
    // The copied meeting folder already holds the whole transcript. An agent
    // started there could read ahead, so the default folder is empty.
    let context = std::env::var_os("MINUTA_AGENT_CONTEXT_DIR")
        .map_or_else(|| tempfile::tempdir().unwrap().keep(), PathBuf::from);
    assert!(context.is_dir(), "{} is not a folder", context.display());
    println!("context folder       {}", context.display());
    println!("audio, web search    {audio:?}, {search:?}");
    let lane = Lane::Agent {
        context,
        audio,
        persist,
        search,
    };
    let output = std::env::var_os("MINUTA_REPLAY_DIR").map(PathBuf::from);
    let Outcome { meeting, files, .. } = run(
        cx,
        &source(),
        lane,
        limit(),
        output.as_deref(),
        |_, listener| {
            if let Ok(value) = std::env::var("MINUTA_REPLAY_AUDIO_BUDGET_SECONDS") {
                let seconds: usize = value.parse().expect("expected whole seconds");
                assert!((1..=1200).contains(&seconds));
                listener
                    .as_agent()
                    .unwrap()
                    .set_audio_budget(seconds * 48_000);
            }
        },
    );
    println!("meeting copy         {}", files.keep().display());
    if !persist {
        assert!(meeting.codex_thread_id.is_none());
        println!("ephemeral session    no thread saved");
        return;
    }
    let thread = meeting.codex_thread().expect("the thread was not saved");
    println!("codex_thread_id      {}", thread.id);
    println!("thread title         {:?}", thread.title);
    let home = std::env::var_os("CODEX_HOME").map_or_else(
        || PathBuf::from(std::env::var_os("USERPROFILE").unwrap()).join(".codex"),
        PathBuf::from,
    );
    let path = rollout(&home.join("sessions"), &thread.id).expect("the thread has no history file");
    let history = std::fs::read_to_string(&path).unwrap();
    println!("rollout              {}", path.display());
    println!("rollout size         {} bytes", history.len());
    println!("rollout entries      {:?}", entries(&history));
    let audible = ["data:audio", "input_audio", "inputAudio", "localAudio"]
        .iter()
        .any(|kind| history.contains(kind));
    println!("audio in history     {audible}");
    // Only the thread that hears the meeting itself keeps the clips.
    assert_eq!(audible, audio == AgentAudio::Single);
}

const ORIENTATION: Duration = Duration::from_millis(200);

#[gpui_kit::test]
fn agent_replay_uses_wall_time_and_separate_evidence(cx: &mut gpui_kit::TestAppContext) {
    for budget in [None, Some(60 * 48_000)] {
        check_replay_config(cx, budget);
    }
}

fn check_replay_config(cx: &mut gpui_kit::TestAppContext, budget: Option<usize>) {
    let from = sample();
    let text = super::tests::TALK;
    store::recover_transcript(from.path(), text).unwrap();
    store::save_turns(from.path(), &store::TranscriptTurn::legacy(text)).unwrap();
    super::tests::capture(from.path());
    let context = tempfile::tempdir().unwrap();
    let cwd = context.path().to_owned();
    let lane = Lane::Agent {
        context: cwd.clone(),
        audio: AgentAudio::Single,
        persist: true,
        search: WebSearch::Disabled,
    };
    let root = tempfile::tempdir().unwrap();
    let output = root.path().join("run");
    let result = run(cx, from.path(), lane, 4000, Some(&output), |f, listener| {
        if let Some(bytes) = budget {
            listener.as_agent().unwrap().set_audio_budget(bytes);
        }
        let mut server = super::tests::attach(f, listener.as_agent().unwrap(), &cwd);
        f.rt.spawn(async move {
            server.persist().await;
            let mut n=0;
            while let Some(request)=server.receive().await {
                let id=&request["id"];
                if request["method"]!="turn/start" {
                    server.send(json!({"id":id,"result":{}})).await;
                    continue;
                }
                n+=1;
                let name=format!("t{n}");
                server.send(json!({"id":id,"result":{"turn":{"id":name}}})).await;
                let reply=if n==1 {super::tests::update(json!({}))} else {
                    super::tests::update(json!({"note_ops":[
                        {"op":"set_tldr","markdown":"Stock checked."},
                        {"op":"upsert_section","layer":"note","section_id":"stock","heading":"Stock","markdown":"One item","after_section_id":null},
                        {"op":"upsert_section","layer":"details","section_id":"log","heading":"Log","markdown":"[00:00] Ada · First item","after_section_id":null}
                    ]}))
                };
                server.answer(&name,&reply,n*100).await;
            }
        });
    });
    let summary: Value =
        serde_json::from_slice(&std::fs::read(output.join("summary.json")).unwrap()).unwrap();
    assert!(summary["live_ms"].as_u64().unwrap() >= 4000);
    assert!(output.join(summary["meeting"].as_str().unwrap()).is_dir());
    assert_eq!(summary["board"]["remaining"], json!([]));
    assert_eq!(summary["config"]["eligible"], 1);
    let log = std::fs::read_to_string(output.join("events.jsonl")).unwrap();
    let config: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    let bytes = budget.unwrap_or(57_600_000);
    for row in [&config, &summary["config"]] {
        assert_eq!(row["audio_budget_bytes"], bytes);
        assert_eq!(row["audio_hard_limit_bytes"], bytes + bytes / 12);
        assert_eq!(row["audio_budget_overridden"], budget.is_some());
    }
    assert_eq!(summary["audio_rotations"], 0);
    assert_eq!(summary["audio"]["remaining"], json!([]));
    assert_eq!(summary["missing_clips"], json!([]));
    assert_eq!(summary["duplicate_clips"], json!({}));
    assert!(summary["input"].as_u64().unwrap() > 0);
    let (overview, details) = store::note_parts(&result.doc.summary);
    let (intro, body) = store::note_layers(overview);
    assert!(intro.contains("Stock checked."), "{summary}");
    assert!(body.contains("One item"));
    assert!(details.contains("First item"));
}

/// The harness itself, with a scripted server and a synthetic meeting.
#[gpui_kit::test]
fn agent_replay_hands_over_a_thread_and_leaves_the_source(cx: &mut gpui_kit::TestAppContext) {
    let from = sample();
    // The meeting was recorded in agent mode before.
    let real = store::CodexThread {
        id: "real-thread".into(),
        cwd: from.path().to_owned(),
        title: "Minuta · Real".into(),
    };
    let mut meeting = store::read(from.path()).unwrap();
    meeting.set_codex_thread(&real);
    store::save(from.path(), &meeting).unwrap();
    let context = tempfile::tempdir().unwrap();
    let cwd = context.path().to_owned();
    let lane = Lane::Agent {
        context: cwd.clone(),
        audio: AgentAudio::Off,
        persist: true,
        search: WebSearch::Disabled,
    };
    let result = replay(cx, from.path(), lane, 45_000, |f, listener| {
        let mut server = super::tests::attach(f, listener.as_agent().unwrap(), &cwd);
        f.rt.spawn(async move {
            // This accepts thread/start only, never thread/resume.
            server.persist().await;
            let mut heard = 0;
            let mut turn = 0;
            while let Some(request) = server.receive().await {
                assert!(!request.to_string().contains(PRIVATE), "{request}");
                assert!(!request.to_string().contains("real-thread"), "{request}");
                assert_ne!(request["method"], "thread/resume");
                let id = &request["id"];
                if request["method"] != "turn/start" {
                    server.send(json!({"id":id,"result":{}})).await;
                    continue;
                }
                turn += 1;
                let name = format!("t{turn}");
                server
                    .send(json!({"id":id,"result":{"turn":{"id":name}}}))
                    .await;
                let p = &request["params"];
                let text = p["input"][0]["text"].as_str().unwrap();
                let reply = if !text.starts_with("### Meeting starting") {
                    // Captions arrive once, in the order they were heard.
                    for line in text.lines().filter(|l| l.contains("Item ")) {
                        assert!(line.contains(&format!("Item {heard} is redy")), "{line}");
                        heard += 1;
                    }
                    super::tests::update(json!({"transcript_ops":[],"note_ops":[
                        {"op":"upsert_section","layer":"note","section_id":"stock","heading":"Stock",
                            "markdown":format!("- {heard} items"),"after_section_id":null}
                    ]}))
                } else {
                    // Only the orientation. The handover runs no turn.
                    assert!(text.starts_with("### Meeting starting"), "{text}");
                    tokio::time::sleep(ORIENTATION).await;
                    super::tests::update(json!({}))
                };
                server.answer(&name, &reply, turn * 100).await;
            }
        });
    });
    assert!(
        (2..=5).contains(&result.requests),
        "{} requests",
        result.requests
    );
    assert_eq!(result.meeting.codex_thread().unwrap().id, "a");
    let source = store::read(from.path()).unwrap();
    assert_eq!(source.codex_thread(), Some(real));
    // The orientation turn is work too, but not a live update.
    assert!(result.active >= result.busy + ORIENTATION / 2);
    assert!(
        result.doc.summary.ends_with("### Stock\n\n- 9 items"),
        "{}",
        result.doc.summary
    );
}

#[test]
fn history_is_found_by_thread_id_and_counted_by_kind() {
    let home = tempfile::tempdir().unwrap();
    let day = home.path().join("2026/12/30");
    std::fs::create_dir_all(&day).unwrap();
    std::fs::write(day.join("rollout-other.jsonl"), "").unwrap();
    let file = day.join("rollout-2026-abc.jsonl");
    std::fs::write(&file, "").unwrap();
    assert_eq!(rollout(home.path(), "abc"), Some(file));
    assert_eq!(rollout(home.path(), "missing"), None);
    let kinds = entries(
        "{\"type\":\"turn_context\"}\n{\"type\":\"x\",\"payload\":{\"type\":\"message\"}}\nbroken",
    );
    assert_eq!(json!(kinds), json!({"message":1,"turn_context":1}));
}

#[test]
fn context_folders_overlap_in_either_direction() {
    let root = tempfile::tempdir().unwrap();
    let meeting = root.path().join("meetings/one");
    let context = root.path().join("context");
    std::fs::create_dir_all(meeting.join("notes")).unwrap();
    std::fs::create_dir(&context).unwrap();
    assert!(!overlap(&context, &meeting));
    assert!(!overlap(&root.path().join("meetings/../context"), &meeting));
    for shared in [
        meeting.clone(),
        meeting.join("notes"),
        root.path().to_owned(),
        context.join("../meetings"),
    ] {
        assert!(overlap(&shared, &meeting), "{}", shared.display());
    }
}
