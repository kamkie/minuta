//! Opt-in comparison of full snapshots and tool patches on a saved meeting.
//! Every mode runs through the same Desktop scheduler on a disposable copy.
use super::{override_mode, tests::attach};
use crate::{
    desktop::{
        A, Mode,
        agent::AgentAudio,
        tests::{Fixture, ID},
    },
    quality::{Listener, WebSearch},
    store::{self, TranscriptTurn},
};
use serde_json::json;
mod telemetry;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use telemetry::Trace;

pub(in crate::desktop) enum Lane {
    Baseline,
    Delta,
    Agent {
        context: PathBuf,
        audio: AgentAudio,
        persist: bool,
        search: WebSearch,
    },
}

pub(in crate::desktop) struct Outcome {
    pub requests: usize,
    pub doc: store::Document,
    pub meeting: store::Meeting,
    /// Time spent in live updates, and in any lane including them.
    pub busy: Duration,
    pub active: Duration,
    /// The copy, removed with this value unless the caller keeps it.
    pub files: tempfile::TempDir,
}

struct Source {
    text: Vec<String>,
    rows: Vec<TranscriptTurn>,
    ends: Vec<u64>,
    remote: Vec<(u64, u64)>,
    duration: u64,
}

pub(in crate::desktop) fn source() -> PathBuf {
    if let Some(dir) = std::env::var_os("MINUTA_SUSHI_DIR") {
        return dir.into();
    }
    let meeting = std::env::var_os("MINUTA_LIVE_MEETING")
        .expect("set MINUTA_SUSHI_DIR, or MINUTA_LIVE_MEETING with MINUTA_PROFILE_ROOT");
    // An absolute meeting path replaces the root.
    PathBuf::from(std::env::var_os("MINUTA_PROFILE_ROOT").unwrap_or_default()).join(meeting)
}

/// Copy audio and recognition into `dir`, without earlier corrections, topics,
/// notes, costs or the user's personal text. The original is only read.
fn copy(from: &Path, dir: &Path, limit: u64) -> Source {
    let mut meeting = store::read(from).unwrap();
    let doc = store::document(from).unwrap();
    let archive =
        crate::quality::Archive::load(from, &doc.transcript, meeting.duration, &meeting.language)
            .unwrap();
    let mut archive = json!(archive);
    let earlier = archive["undo"].take();
    if earlier.is_object() {
        archive["sheet"] = earlier;
    }
    let mut result = Source {
        text: vec![],
        rows: vec![],
        ends: vec![],
        remote: vec![],
        duration: meeting.duration.min(limit),
    };
    meeting.duration = result.duration;
    let turns = archive["sheet"]["turns"].as_array_mut().unwrap();
    turns.retain(|turn| turn["end"].as_u64() <= Some(result.duration));
    for turn in turns {
        let line = turn["line"].as_str().unwrap().to_owned();
        if line.is_empty() {
            continue;
        }
        let (label, spoken) = line.split_once(" · ").unwrap_or((&line, ""));
        let mut row = serde_json::from_value::<TranscriptTurn>(turn["layer"].clone())
            .unwrap_or_else(|_| TranscriptTurn::new(result.rows.len() as u64 + 1, spoken));
        row.audio_file = turn["file"].as_str().unwrap_or_default().into();
        row.private_audio = turn["private_audio"] == true;
        let mut line = line.clone();
        if row.manual_edit.is_none() {
            row.correction = None;
            row.resegment = None;
            row.memory_edits.clear();
            row.display_text.clone_from(&row.raw_text);
            line = format!("{label} · {}", row.raw_text);
            row.reconcile_dialogue(&line);
        }
        turn["line"] = json!(line);
        turn["layer"] = json!(row);
        result.ends.push(turn["end"].as_u64().unwrap());
        if turn["source"] == 1 {
            result.remote.push((
                turn["start"].as_u64().unwrap(),
                *result.ends.last().unwrap(),
            ));
        }
        result.text.push(line);
        result.rows.push(row);
    }
    archive["sheet"]["crlf"] = json!(false);
    archive["sheet"]["trailing"] = json!(false);
    for file in std::fs::read_dir(from).unwrap() {
        let file = file.unwrap().path();
        if file
            .extension()
            .is_some_and(|kind| kind == "flac" || kind == "wav")
        {
            std::fs::copy(&file, dir.join(file.file_name().unwrap())).unwrap();
        }
    }
    meeting.id = ID.into();
    meeting.title.clear();
    meeting.manual.clear();
    meeting.context.clear();
    // Otherwise the replay would write into the thread of the real meeting.
    meeting.codex_thread_id = None;
    meeting.codex_thread_cwd = None;
    meeting.codex_thread_title = None;
    store::save(dir, &meeting).unwrap();
    std::fs::write(dir.join("quality.json"), archive.to_string()).unwrap();
    store::recover_transcript(dir, &result.text.join("\n")).unwrap();
    store::save_turns(dir, &result.rows).unwrap();
    result
}

/// One folder contains the other, however their paths are written.
pub(in crate::desktop) fn overlap(a: &Path, b: &Path) -> bool {
    let (a, b) = (a.canonicalize().unwrap(), b.canonicalize().unwrap());
    a.starts_with(&b) || b.starts_with(&a)
}

/// Files, sizes and modification times, to prove the original was not touched.
fn state(dir: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    let mut files = std::fs::read_dir(dir)
        .unwrap()
        .map(|file| {
            let file = file.unwrap();
            let meta = file.metadata().unwrap();
            (file.path(), meta.len(), meta.modified().unwrap())
        })
        .collect::<Vec<_>>();
    files.sort();
    files
}

/// Uses the local Codex ChatGPT plan. MINUTA_ASTRA_DELTA selects the mode.
#[gpui_kit::test]
#[ignore]
fn astra_live_delta_sushi_replay(cx: &mut gpui_kit::TestAppContext) {
    let lane = if override_mode().unwrap_or(false) {
        Lane::Delta
    } else {
        Lane::Baseline
    };
    replay(cx, &source(), lane, limit(), |_, _| {});
}

/// How much of the recording to replay.
pub(in crate::desktop) fn limit() -> u64 {
    std::env::var("MINUTA_REPLAY_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .unwrap_or(u64::MAX)
}

pub(in crate::desktop) fn replay(
    cx: &mut gpui_kit::TestAppContext,
    from: &Path,
    lane: Lane,
    limit: u64,
    connect: impl FnOnce(&Fixture, &Listener),
) -> Outcome {
    run(cx, from, lane, limit, None, connect)
}

pub(in crate::desktop) fn run(
    cx: &mut gpui_kit::TestAppContext,
    from: &Path,
    lane: Lane,
    limit: u64,
    output: Option<&Path>,
    connect: impl FnOnce(&Fixture, &Listener),
) -> Outcome {
    let before = state(from);
    let f = if let Some(output) = output {
        let Lane::Agent { context, .. } = &lane else {
            unreachable!()
        };
        let parent = output.parent().unwrap().canonicalize().unwrap();
        assert!(!parent.starts_with(from.canonicalize().unwrap()));
        assert!(!parent.starts_with(context.canonicalize().unwrap()));
        std::fs::create_dir(output).unwrap();
        Fixture::in_dir(cx, false, tempfile::tempdir_in(output).unwrap())
    } else {
        Fixture::new(cx, false)
    };
    let mut dir = PathBuf::new();
    f.run(cx, |entity, _, cx| {
        dir = store::folder(&entity.read(cx).backend.root, ID).unwrap();
    });
    if let Lane::Agent { context, .. } = &lane {
        // Both folders hold the whole transcript, so the agent could read ahead.
        for meeting in [from, &dir] {
            assert!(
                !overlap(context, meeting),
                "the context folder {} overlaps the meeting folder {}",
                context.display(),
                meeting.display()
            );
        }
    }
    for old in std::fs::read_dir(&dir).unwrap() {
        std::fs::remove_file(old.unwrap().path()).unwrap();
    }
    let talk = copy(from, &dir, limit);
    let mut trace = output.map(|path| Trace::new(path, &dir, &talk, &lane));
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| v.click(A::Open(ID.into()), w, cx))
    });
    f.until(cx, |v| v.pending == 0);
    let mut listener = None;
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.prefs.account = "personal".into();
            v.prefs.astra_live_delta = matches!(lane, Lane::Delta);
            v.session.mode = Some(Mode::Device);
            v.set("final_model", "gpt-6.3-astra", w, cx);
            let notes = match &lane {
                Lane::Agent {
                    context,
                    audio,
                    persist,
                    search,
                } => {
                    v.prefs.agent_context_dir = Some(context.clone());
                    v.prefs.agent_audio = *audio;
                    v.prefs.agent_persist = *persist;
                    v.prefs.agent_web_search = *search;
                    "agent"
                }
                _ => "session",
            };
            v.click(A::AstraNotes(notes.into()), w, cx);
            v.update_captions(String::new(), vec![], cx);
            v.recording = true;
            v.begin_session();
            match &lane {
                Lane::Agent { .. } => v.start_agent(w, cx),
                Lane::Delta => v.start_delta(w, cx),
                Lane::Baseline => v.session.drafts.listener = Some(Default::default()),
            }
            listener = v.session.drafts.listener.clone();
            // The fields that either mode puts into its requests.
            assert_eq!(
                (v.get("manual", cx), v.get("context", cx)),
                Default::default()
            );
        })
    });

    let listener = listener.unwrap();
    connect(&f, &listener);
    let agent = listener.as_agent().cloned();
    drop(listener);
    f.poll(cx);
    let wall = Instant::now();
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| v.open_agent(w, cx))
    });
    let end = talk.duration;
    let mut now = 0u64;
    let mut busy = Duration::ZERO;
    let mut active = Duration::ZERO;
    let mut was_active = false;
    let mut requests = 0;
    let mut was_busy = false;
    let mut waiting = false;
    let mut shown = 0;
    let mut calls = BTreeMap::new();
    let mut rejected = BTreeMap::new();
    let mut last = wall;
    loop {
        let instant = Instant::now();
        let step = instant.duration_since(last);
        last = instant;
        if was_busy {
            busy += step;
        }
        if was_active {
            active += step;
        }
        if trace.is_some() {
            now = instant.duration_since(wall).as_millis() as u64;
        } else if waiting {
            now += step.as_millis() as u64;
        } else {
            now += 500;
        }
        now = now.min(end);
        let heard = if now == end {
            talk.ends.iter().filter(|t| **t <= end).count()
        } else {
            // Recognition commits a turn about a second after it ends.
            talk.ends.iter().take_while(|t| **t + 1_000 <= now).count()
        };
        let mut running = false;
        waiting = false;
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.meter["ms"] = json!(now);
                if trace.is_some() {
                    v.meter["remote_processed"] = json!(now);
                    v.meter["remote_speech_end"] = json!(
                        talk.remote
                            .iter()
                            .filter(|(start, _)| *start <= now)
                            .map(|(_, end)| (*end).min(now))
                            .max()
                    );
                }
                if heard > shown {
                    // Keep corrections already applied to earlier captions.
                    let mut text = (*v.lines).clone();
                    let mut rows = (*v.turns).clone();
                    text.extend_from_slice(&talk.text[shown..heard]);
                    rows.extend_from_slice(&talk.rows[shown..heard]);
                    v.update_captions(text.join("\n"), rows, cx);
                    if let Some(trace) = &mut trace {
                        trace.arrive(&talk, shown..heard, wall.elapsed().as_millis() as u64);
                    }
                    shown = heard;
                }
                let idle = v.streams.is_empty();
                v.automate(
                    if trace.is_some() {
                        step
                    } else {
                        Duration::from_millis(500)
                    },
                    w,
                    cx,
                );
                if let Some(trace) = &mut trace {
                    trace.observe(v, agent.as_ref().unwrap(), wall, false);
                }
                running = !v.streams.is_empty();
                // Orientation and audio corrections of an agent take time too.
                waiting = running || v.agent().is_some() && v.pending > 0;
                was_active = running || v.agent_working();
                requests += usize::from(idle && running);
                if let Some(delta) = &v.session.drafts.delta {
                    calls.clone_from(&delta.engine.calls);
                    rejected.clone_from(&delta.engine.rejected);
                }
            })
        });
        was_busy = running;
        f.poll(cx);
        if now == end {
            break;
        }
        if trace.is_some() {
            // Fixture uses a current-thread runtime. Pump it frequently even
            // between arrivals so RPC, previews and backoff all make progress.
            std::thread::sleep(Duration::from_millis(25).saturating_sub(last.elapsed()));
        }
    }

    let mut seen = String::new();
    f.run(cx, |entity, _, cx| {
        entity.update(cx, |v, _| {
            seen.clone_from(&v.message);
            v.recording = false;
            v.end_after = true;
            v.session.finishing = true;
            v.limit_editor();
        })
    });
    let stop = Instant::now();
    let live_ms = stop.duration_since(wall).as_millis() as u64;
    if let Some(trace) = &mut trace {
        trace.stop(live_ms);
    }
    let mut saved = None;
    f.finish_within(cx, Duration::from_secs(600), |v| {
        if let Some(trace) = &mut trace {
            trace.observe(v, agent.as_ref().unwrap(), wall, true);
        }
        if !v.session.finishing {
            saved.get_or_insert_with(|| stop.elapsed());
        }
        if let Some(delta) = &v.session.drafts.delta {
            calls.clone_from(&delta.engine.calls);
            rejected.clone_from(&delta.engine.rejected);
        }
    });
    let whole = stop.elapsed();
    let stop = saved.unwrap_or(whole);

    // The editor normally closes in the background. Include its last usage
    // notifications before reading the cost ledger, outside the user's wait.
    if let Some(trace) = &mut trace
        && let Some(agent) = &agent
        && let Some(editor) = agent.editor()
    {
        f.rt.block_on(editor.finish_replay());
        f.run(cx, |entity, _, cx| {
            trace.observe(entity.read(cx), agent, wall, true)
        });
    }

    let topics = store::topics(&dir).unwrap();
    let doc = store::document(&dir).unwrap();
    let questions = topics
        .topics
        .iter()
        .flat_map(|t| &t.questions)
        .collect::<Vec<_>>();
    let resolved = questions.iter().filter(|q| !q.pending()).count();
    let costs = json!(doc.costs);
    let sum = |key: &str| {
        costs["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t[key].as_u64())
            .sum::<u64>()
    };
    let usd = costs["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["plan_equivalent"]["usd"].as_f64())
        .sum::<f64>();
    let facts = topics
        .topics
        .iter()
        .map(|t| {
            t.related
                .iter()
                .filter(|h| h.kind != store::Kind::Question)
                .count()
        })
        .max()
        .unwrap_or_default();
    let mode = match lane {
        Lane::Baseline => "baseline",
        Lane::Delta => "delta",
        Lane::Agent { .. } => "agent",
    };
    if let Some(trace) = trace {
        trace.finish(&doc, json!({
            "live_ms":live_ms,"stop_ms":stop.as_millis(),"handover_ms":(whole-stop).as_millis(),
            "busy_ms":busy.as_millis(),"active_ms":active.as_millis(),"live_requests":requests,
            "input":sum("input"),"cached":sum("cached"),"output":sum("output"),"reasoning":sum("reasoning"),
            "calls":sum("calls"),"api_equivalent_usd":usd,"tasks":costs["tasks"],
            "tool_calls":calls,"rejected":rejected,"topics":topics.topics.len(),
            "questions":questions.len(),"resolved":resolved
        }));
    }
    println!("mode                 {mode}");
    println!("meeting              {:.1} min", end as f64 / 60_000.);
    println!("replay wall time     {:.1} s", wall.elapsed().as_secs_f64());
    println!("live requests        {requests}");
    let share = |time: Duration| time.as_secs_f64() * 1e5 / end.max(1) as f64;
    println!("live updates busy    {:.1} %", share(busy));
    // Orientation, live updates and audio corrections, counted once.
    println!("any lane busy        {:.1} %", share(active));
    println!("Stop wait            {:.0} ms", stop.as_secs_f64() * 1e3);
    println!(
        "after the note       {:.0} ms",
        (whole - stop).as_secs_f64() * 1e3
    );
    println!("tool calls           {calls:?}");
    println!("rejected operations  {rejected:?}");
    println!(
        "topics               {}, max facts per topic {facts}",
        topics.topics.len()
    );
    println!(
        "questions            {} open, {resolved} resolved",
        questions.len() - resolved
    );
    println!(
        "tokens               {} input, {} cached, {} output",
        sum("input"),
        sum("cached"),
        sum("output")
    );
    // A lane that never ran is missing here.
    let tasks = costs["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| (t["mode"].as_str(), t["calls"].as_u64()))
        .filter_map(|(mode, calls)| Some((mode?, calls?)))
        .collect::<BTreeMap<_, _>>();
    println!("requests by task     {tasks:?}");
    println!("API equivalent       ${usd:.4}");
    println!("last message         {seen:?}");
    println!(
        "note\n{}",
        doc.summary.chars().take(1_500).collect::<String>()
    );
    assert_eq!(state(from), before, "the original meeting changed");
    let content = doc.summary.replace(store::NOTE_MARKER, "");
    assert!(!content.trim().is_empty(), "the note has no content");
    Outcome {
        requests,
        doc,
        busy,
        active,
        meeting: store::read(&dir).unwrap(),
        files: f.into_files(),
    }
}

pub(in crate::desktop) const PRIVATE: &str = "Sentinel";

/// A one-minute meeting whose personal text must not reach a request.
pub(in crate::desktop) fn sample() -> tempfile::TempDir {
    let from = tempfile::tempdir().unwrap();
    let mut rows = Vec::new();
    let mut lines = Vec::new();
    for i in 0..12u64 {
        let mut row = TranscriptTurn::new(i + 1, &format!("Item {i} is redy"));
        row.span = Some(store::TurnSpan {
            start: i * 5_000,
            end: i * 5_000 + 3_000,
            source: 1,
        });
        if i == 0 {
            row.display_text = "Item 0 is ready".into();
            row.correction = Some(store::Correction {
                vocabulary: false,
                heard: "redy".into(),
                likely: "ready".into(),
                reason: "clip".into(),
                confidence: 1.,
                source: "memory".into(),
            });
        }
        lines.push(format!("[00:{:02}] Ada · {}", i * 5, row.visible()));
        rows.push(row);
    }
    let meeting = store::Meeting {
        private_meeting: false,
        id: ID.into(),
        title: format!("{PRIVATE} title"),
        language: "en".into(),
        duration: 60_000,
        context: format!("{PRIVATE} context"),
        manual: format!("{PRIVATE} manual"),
        ..Default::default()
    };
    store::save(from.path(), &meeting).unwrap();
    store::recover_transcript(from.path(), &lines.join("\n")).unwrap();
    store::save_turns(from.path(), &rows).unwrap();
    from
}

/// The harness itself, with a scripted server and a synthetic meeting.
#[gpui_kit::test]
fn delta_replay_runs_the_scheduler_on_an_untouched_source(cx: &mut gpui_kit::TestAppContext) {
    let from = sample();

    // Both modes read their requests from this copy.
    let copied = tempfile::tempdir().unwrap();
    copy(from.path(), copied.path(), u64::MAX);
    for file in std::fs::read_dir(copied.path()).unwrap() {
        let file = file.unwrap().path();
        let text = String::from_utf8_lossy(&std::fs::read(&file).unwrap()).into_owned();
        assert!(!text.contains(PRIVATE), "{} is not clean", file.display());
    }

    let Outcome { requests, doc, .. } = replay(
        cx,
        from.path(),
        Lane::Delta,
        45_000,
        |f, listener| {
            let (connect, mut peer) = attach(listener);
            f.rt.spawn(connect);
            f.rt.spawn(async move {
            peer.open().await;
            let mut heard = 0;
            let mut rev = json!(0);
            let mut turn = 0u64;
            while let Some(request) = peer.receive().await {
                assert_eq!(request["method"], "turn/start");
                turn += 1;
                let id = format!("t{turn}");
                peer.send(json!({"id":request["id"],"result":{"turn":{"id":id}}}))
                    .await;
                assert!(!request.to_string().contains(PRIVATE), "{request}");
                let text = request["params"]["input"][0]["text"].as_str().unwrap();
                let batch: serde_json::Value = serde_json::from_str(text).unwrap();
                // Each caption arrives once, in order, as it was recognized.
                for row in batch["turns"].as_array().unwrap() {
                    heard += 1;
                    assert_eq!(row["turn_id"], heard);
                    assert!(row["text"].as_str().unwrap().ends_with("redy"));
                }
                let reply = peer
                    .call(&id, "note_patch", json!({"base_rev":rev,"ops":[
                        {"op":"upsert_section","section_id":"stock","heading":"Stock","markdown":format!("- {heard} items")}
                    ]}))
                    .await;
                assert_eq!(reply["status"], "ok", "{reply}");
                rev = reply["new_rev"].clone();
                peer.usage(&id, [turn * 100, 0, turn * 10], [100, 0, 10]).await;
                peer.finish(&id, "completed").await;
            }
        });
        },
    );
    assert!((2..=5).contains(&requests), "{requests} live requests");
    assert_eq!(doc.turns.len(), 9);
    assert!(doc.turns.iter().all(|r| r.correction.is_none()));
    assert!(
        doc.summary.ends_with("### Stock\n\n- 9 items"),
        "{}",
        doc.summary
    );
}
