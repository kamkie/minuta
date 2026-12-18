use super::{Desktop, Page, Preferences, actions::split_line, backend, view::clock};
use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};

#[test]
fn preference_round_trip_and_caption_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Spotkania");
    let mut prefs = Preferences::load(&root).unwrap();
    prefs.glossary.insert("work".into(), "Minuta".into());
    prefs.save(&root).unwrap();
    let saved = Preferences::load(&root).unwrap();
    assert_eq!(saved.glossary["work"], "Minuta");
    assert_eq!(split_line("[72:25] Jan · A · B"), ("72:25", "Jan", "A · B"));
    assert_eq!(split_line("plain"), ("", "", "plain"));
    let old = ["[00:02] Others · Hello", "[00:04] Ja · Yes"];
    let mut lines = vec![
        "[00:02] Ada · Hello".into(),
        "[00:03] Ewa · More".into(),
        old[1].into(),
    ];
    assert_eq!(
        super::actions::turn_positions(old.into_iter(), &lines),
        Some(vec![0, 2])
    );
    lines[2] = "[00:04] Jan · Yes".into();
    assert_eq!(
        super::actions::turn_positions(old.into_iter(), &lines),
        None
    );
    lines[2] = "[00:04] Ja · No".into();
    assert_eq!(
        super::actions::turn_positions(old.into_iter(), &lines),
        None
    );
    assert_eq!(clock(4_345_900), "01:12:25");
}

#[test]
fn profiles_keep_independent_models_and_vocabulary() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Spotkania");
    let mut prefs = Preferences::default();
    for (profile, speech, terms) in [
        ("personal", "whisper", "Łódź"),
        ("work", "gpt-transcribe", "Acme"),
    ] {
        prefs.account = profile.into();
        prefs.fields.insert("speech".into(), speech.into());
        prefs.glossary.insert(profile.into(), terms.into());
        prefs.remember_profile();
    }
    prefs.save(&root).unwrap();
    let mut saved = Preferences::load(&root).unwrap();
    saved.account = "personal".into();
    saved.restore_profile();
    assert_eq!(saved.fields["speech"], "whisper");
    assert_eq!(saved.glossary["personal"], "Łódź");
    assert_eq!(saved.profiles["work"]["speech"], "gpt-transcribe");
    assert_eq!(saved.glossary["work"], "Acme");
}

#[test]
fn native_workspace_icons_and_prompts() {
    for name in [
        "toolNotes",
        "toolQA",
        "toolHint",
        "toolSummary",
        "toolTopics",
        "toolModels",
        "toolTerms",
        "toolPrompts",
        "mic",
        "toolCosts",
        "toolKeys",
        "wave",
        "testTeams",
        "themeDark",
        "themeLight",
        "settings",
    ] {
        let svg = super::resources::icon_svg(name);
        let doc = roxmltree::Document::parse(svg).unwrap();
        assert!(doc.root_element().first_element_child().is_some(), "{name}");
    }
    for key in [
        "ask_prompt",
        "summary_prompt",
        "hint_prompt",
        "final_prompt",
    ] {
        assert!(!super::prompt(key).trim().is_empty(), "{key}");
    }
}

#[test]
fn unreadable_settings_survive_default_save() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Spotkania");
    std::fs::write(Preferences::path(&root), b"{incomplete").unwrap();
    let (prefs, error) = Preferences::recover(&root);
    assert!(!error.is_empty());
    prefs.save(&root).unwrap();
    assert!(
        std::fs::read_dir(temp.path())
            .unwrap()
            .flatten()
            .any(|entry| std::fs::read(entry.path()).unwrap() == b"{incomplete")
    );
}

#[gpui_kit::test]
fn controls_and_archive(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    // GPUI's deterministic scheduler must also receive Tokio wakeups on this thread.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let app = backend(temp.path().join("Spotkania")).unwrap();
    let prefs = Preferences {
        polish: false,
        ..Default::default()
    };
    prefs.save(&app.root).unwrap();
    let id = "20250102030405006";
    let dir = app.root.join(id);
    std::fs::create_dir(&dir).unwrap();
    crate::store::save(
        &dir,
        &crate::store::Meeting {
            id: id.into(),
            title: "Review".into(),
            language: "pl".into(),
            duration: 8200,
            context: "Agenda".into(),
            manual: "Draft".into(),
        },
    )
    .unwrap();
    crate::store::recover_transcript(&dir, "[00:02] Ja · Test").unwrap();
    cx.update(gpui_kit::init);
    let mut entity = None;
    let handle = cx.open_window(size(px(760.), px(600.)), |w, cx| {
        let view = cx.new(|cx| Desktop::new(app.clone(), rt.handle().clone(), w, cx));
        entity = Some(view.clone());
        Root::new(view, w, cx)
    });
    let entity = entity.unwrap();
    let settle = |cx: &mut TestAppContext| {
        for _ in 0..250 {
            rt.block_on(tokio::task::yield_now());
            cx.run_until_parked();
            if cx.update(|cx| entity.read(cx).pending == 0) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("desktop worker did not finish")
    };
    settle(cx);
    cx.update_window(handle.into(), |_, w, cx| {
        w.render_frame(cx);
        w.within("toolbar").click("panel/audio", cx);
        assert!(entity.read(cx).ui.visible(Page::Audio));
        let original = entity.read(cx).prefs.ids.clone();
        w.click("device/0", cx);
        assert_eq!(entity.read(cx).prefs.ids, original);
        assert_ne!(entity.read(cx).ui.devices, original);
        w.click("apply-audio", cx);
        assert!(!entity.read(cx).ui.docked());
        w.within("rail").click("panel/terms", cx);
        entity.update(cx, |v, cx| v.click("language-add/en", w, cx));
        assert!(
            entity
                .read(cx)
                .config(cx)
                .languages
                .iter()
                .any(|k| k == "en")
        );
        w.within("rail").click("panel/prompts", cx);
        assert_eq!(entity.read(cx).ui.panels.len(), 2);
        w.within("rail").click("panel/models", cx);
        assert_eq!(entity.read(cx).ui.panels, [Page::Prompts, Page::Models]);
        w.within("toolbar").click("settings", cx);
        assert!(!entity.read(cx).ui.docked());
        assert_eq!(entity.read(cx).history.len(), 1);
        w.click("open/20250102030405006", cx);
    })
    .unwrap();
    settle(cx);
    cx.update_window(handle.into(), |_, w, cx| {
        let v = entity.read(cx);
        assert_eq!(v.id.as_deref(), Some(id), "{}", v.message);
        assert_eq!(v.get("manual", cx), "Draft");
        assert_eq!(v.meeting_heading(cx), "Review");
        assert_eq!(v.lines.len(), 1);
        entity.update(cx, |v, cx| {
            v.set("openai_key", "sensitive", w, cx);
            v.set("goal", "Test goal", w, cx);
            v.save_topics(cx).unwrap();
            v.persist(cx).unwrap();
            v.topic_error = Some("broken".into());
            v.set("topic", "Keep draft", w, cx);
            v.click("topic", w, cx);
            assert!(v.topics.topics.is_empty());
            assert_eq!(v.get("topic", cx), "Keep draft");
            v.topic_error = None;
            let ttl = std::time::Duration::from_secs(120);
            v.hints.push(super::assistant::Hint {
                text: "Test".into(),
                topic: String::new(),
                intent: String::new(),
                kind: "ask".into(),
                why: String::new(),
                hidden: true,
                pinned: false,
                remaining: std::time::Duration::ZERO,
                lifetime: ttl,
            });
            v.click("hide/0", w, cx);
            assert_eq!(v.hints[0].remaining, ttl);
            v.click("pin/0", w, cx);
            assert!(!v.hints[0].topic.is_empty());
            assert_eq!(v.topics.topics.len(), 1);
            v.click("later/0", w, cx);
            assert!(matches!(
                v.topics.topics[0].status,
                crate::store::TopicStatus::Deferred
            ));
            v.topics.memory["cursor"] = serde_json::json!([19, 22]);
            v.click("undo-topic", w, cx);
            v.click("later/0", w, cx);
            v.set("topic", "Another", w, cx);
            v.click("topic", w, cx);
            assert!(v.ui.undo_topic.is_none());
            v.click("undo-topic", w, cx);
            assert!(matches!(
                v.topics.topics[0].status,
                crate::store::TopicStatus::Deferred
            ));
            v.click("reopen/0", w, cx);
            v.click("delete-topic/1", w, cx);
            v.set("topic", "Another?", w, cx);
            v.click("topic", w, cx);
            assert_eq!(v.topics.memory["removed"], serde_json::json!([]));
            v.set("topic", "Another", w, cx);
            v.click("topic", w, cx);
            assert_eq!(v.topics.topics.len(), 2);
            assert_eq!(v.topics.memory["cursor"], serde_json::json!([19, 22]));
            assert_eq!(v.topics.topics[1].title, "Another?");
            v.click("delete-topic/1", w, cx);
            v.topics.memory["phase"] = serde_json::json!("listening");
            v.click("undo-topic", w, cx);
            assert_eq!(v.topics.memory["phase"], "listening");
            assert_eq!(v.topics.topics[1].title, "Another?");
            v.hints[0].pinned = false;
            v.recording = true;
            v.paused = true;
            v.hover = true;
            for text in ["Question A", "Question B"] {
                v.ui.held_hints.push((
                    serde_json::json!({"text":text,"kind":"ask"}).to_string(),
                    super::hints::HintRun{invited:true,goal:v.get("goal",cx),..Default::default()},
                ));
            }
            v.automate(std::time::Duration::ZERO, w, cx);
            assert_eq!(v.hints.len(), 1);
            v.hover = false;
            v.hints[0].pinned = true;
            v.automate(std::time::Duration::ZERO, w, cx);
            assert_eq!(v.hints.len(), 3);
            v.captions("[00:01] Ada · Hello\n[00:02] Ja · Test".into(), cx);
            assert!(!v.hints[1].hidden);
            v.captions("[00:02] Ja · Test".into(),cx);
            assert!(v.hints[1].hidden);
            v.hints[1].hidden=false;
            v.hints[2].hidden=false;
            let automatic=v.prefs.automatic;
            v.prefs.automatic=true;
            let now=std::time::Instant::now();
            for attempt in 1..=2{
                v.missed_hint(now);
                assert_eq!(v.ui.retry_hint_at,Some(now+std::time::Duration::from_secs(attempt*5)));
                assert!(!v.ui.failed.contains(&"hint"));
            }
            v.missed_hint(now);
            assert!(v.ui.failed.contains(&"hint"));
            assert!(!v.ui.failed.contains(&"memory"));
            v.prefs.automatic=automatic;
            v.ui.failed.clear();
            v.ui.hint_misses=0;
            v.recording = false;
            v.paused = false;
            let addressed=serde_json::json!({"addressed":[{"index":0,"turn":0,"quote":"Test"},{"index":1,"turn":0,"quote":"Test"}]});
            let submitted=[(1,"Question A".into(),String::new()),(2,"Question B".into(),String::new())];
            v.ui.addressed=super::assistant::addressed_hints(&addressed,&submitted,&v.transcript,0..1);
            v.hover=true;
            v.hints[2].pinned=true;
            v.retire_addressed();
            assert!(!v.hints[1].hidden);
            v.hover=false;
            v.retire_addressed();
            assert!(v.hints[1].hidden && !v.hints[2].hidden);
            v.hints[2].pinned=false;
            let mut run=super::hints::HintRun{invited:true,..Default::default()};
            let raw=r#"{"kind":"reply","text":"Streamed answer"}"#;
            run.preview(raw,&v.topics,&mut v.hints);
            let idx=run.preview[0];
            v.ui.hint_run=Some(run);
            v.click(&format!("pin/{idx}"),w,cx);
            let run=v.ui.hint_run.take().unwrap();
            run.publish(raw,&mut v.topics,&mut v.hints,0);
            assert_eq!(v.topics.memory["history"].as_array().unwrap().iter().filter(|h|h["text"]=="Streamed answer").count(),1);
            v.click(&format!("pin/{idx}"),w,cx);
            assert_eq!(v.hints[idx].remaining,v.hints[idx].lifetime);
            v.set("ask_prompt", "custom text", w, cx);
            v.persist(cx).unwrap();
            assert!(!v.prefs.fields.contains_key("hint_prompt"));
            assert_eq!(v.prefs.fields["ask_prompt"], "custom text");
            assert!(v.prefs.analysis);
            assert!(matches!(
                v.topics.topics[0].status,
                crate::store::TopicStatus::Open
            ));
            v.click("hide/0", w, cx);
            assert!(v.hints[0].hidden);
            v.click("undo-hint", w, cx);
            v.restore_hints();
            assert!(
                v.hints
                    .iter()
                    .any(|h| h.pinned && !h.hidden && h.text == "Test")
            );
            v.suggestions = vec![
                serde_json::json!({"kind":"language","value":"ru","confident":true}),
                serde_json::json!({"kind":"term","value":"GPUI","confident":true}),
            ];
            v.learn(w, cx);
            assert_eq!(v.get("words", cx), "GPUI");
            assert!(!v.get("languages", cx).contains("ru"));
            v.click("forget/0", w, cx);
            v.learn(w, cx);
            assert!(v.get("words", cx).is_empty());
            v.prefs.account="personal".into();
            v.accounts=serde_json::json!({"personal":["","","configured"]});
            v.models.insert("claude-haiku-5".into(),"analysis");
            v.models.insert("gpt-10-mini".into(),"analysis");
            v.set("final_model","saved",w,cx);
            v.suggest_models(w,cx);
            assert_eq!(v.get("ask_model",cx),"claude-haiku-5");
            assert_eq!(v.get("final_model",cx),"saved");
            v.ui.picker = "ask_model".into();
            v.set("model_search","WHISPER",w,cx);
            v.click("custom-model",w,cx);
            assert_eq!(v.get("ask_model",cx),"claude-haiku-5");
            v.set("model_search", "custom-1", w, cx);
            v.click("custom-model", w, cx);
            assert_eq!(v.get("ask_model", cx), "custom-1");
            v.processing=Some("summary");
            v.set("question","First",w,cx);
            v.ui.image=Some(vec![5,7]);
            v.click("ask",w,cx);
            assert!(v.get("question",cx).is_empty() && v.ui.image.is_none());
            let sent=v.ui.queued_question.take().unwrap();
            assert!(sent.request_id.is_some());
            v.ui.queued=None;
            v.ui.failed_questions.push(sent.clone());
            v.set("question","Next draft",w,cx);
            v.ui.image=Some(vec![3]);
            v.click("retry-failed/0",w,cx);
            assert_eq!(v.ui.queued_question.take(),Some(sent));
            assert_eq!(v.get("question",cx),"Next draft");
            assert_eq!(v.ui.image.take(),Some(vec![3]));
            v.ui.queued=None;
            v.processing=None;
            v.set("question","",w,cx);
        });
        w.render_frame(cx);
        w.click("tab/full", cx);
        assert!(entity.read(cx).ui.tab == super::Tab::Full);
        w.click("tab/questions", cx);
        assert!(entity.read(cx).ui.tab == super::Tab::Questions);
        for page in [
            Page::Topics,
            Page::Language,
            Page::Models,
            Page::Prompts,
            Page::Costs,
            Page::Keys,
        ] {
            entity.update(cx, |v, cx| v.select_panel(page, w, cx));
            w.render_frame(cx);
        }
        entity.update(cx, |v, _| {
            v.ui.hidden = true;
            v.processing = Some("final");
            v.ui.finishing = true;
        });
        w.render_frame(cx);
        w.click("tab/quality", cx);
        entity.update(cx, |v, cx| {
            assert!(v.ui.inspect_pending && v.busy.is_none());
            v.processing = None;
            v.ui.finishing = false;
            v.inspect_if_ready(w, cx);
        });
        assert!(entity.read(cx).ui.tab == super::Tab::Quality);
        assert!(entity.read(cx).ui.modal.is_none());
    })
    .unwrap();
    settle(cx);
    cx.update_window(handle.into(), |_, w, cx| {
        w.render_frame(cx);
        assert!(entity.read(cx).review.is_object());
        assert_eq!(w.find_all("quality-tab").len(), 1);
        w.click("tab/history", cx);
        w.render_frame(cx);
        assert!(entity.read(cx).ui.tab == super::Tab::History);
        assert!(entity.read(cx).ui.modal.is_none());
        assert_eq!(w.find_all("history-tab").len(), 1);
        assert!(w.find_all("quality-tab").is_empty());
        w.click("tab/brief", cx);
        assert!(entity.read(cx).ui.tab == super::Tab::Brief);
        entity.update(cx, |v, cx| {
            v.recording = true;
            assert!(!v.can_close(cx));
            assert!(v.close_warning().unwrap().starts_with("Stop recording"));
            v.ui.stopping = true;
            v.busy = Some("Saving…");
            assert!(v.close_warning().unwrap().contains("processing"));
            assert!(v.phase().unwrap().contains("saving audio"));
            v.ui.stopping = false;
            v.recording = false;
            v.busy = None;
            v.processing = Some("final");
            v.ui.finishing = true;
            v.set("title", "", w, cx);
            assert_eq!(v.meeting_heading(cx), "Review");
            let saved = std::mem::take(&mut v.history);
            assert_eq!(v.meeting_heading(cx), "Meeting 2025-01-02 · 03:04");
            assert!(v.get("title", cx).is_empty());
            v.history = saved;
            v.set("title", "Entered title", w, cx);
            assert_eq!(v.meeting_heading(cx), "Entered title");
            v.ui.work_started = Some(std::time::Instant::now() - std::time::Duration::from_secs(8));
            v.update_activity(std::time::Instant::now(), cx);
            assert!(!v.can_close(cx));
            assert!(v.ui.work_seconds >= 8);
            assert!(v.close_warning().unwrap().contains("processing"));
            assert!(v.phase().unwrap().contains("notes"));
        });
        w.render_frame(cx);
        assert_eq!(w.find_all("processing-status").len(), 1);
        assert_eq!(w.find_all("meeting-notice").len(), 1);
        w.click("dismiss", cx);
        w.render_frame(cx);
        assert!(w.find_all("meeting-notice").is_empty());
        assert_eq!(w.find_all("processing-status").len(), 1);
        entity.update(cx, |v, cx| {
            assert!(!v.can_close(cx));
            v.processing = None;
            v.ui.finishing = false;
            v.update_activity(std::time::Instant::now(), cx);
            assert!(v.close_warning().is_none());
        });
        w.render_frame(cx);
        assert!(w.find_all("processing-status").is_empty());
        assert!(w.find_all("meeting-notice").is_empty());
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.sidebar = false;
            v.prefs.analysis = true;
            v.meter = serde_json::json!({"preview":"Others · Next question?","ms":45000});
            v.captions("[00:02] Ja · Test".into(), cx);
            v.prefs.automatic = false;
            v.prefs.auto_notes = false;
            v.hints.sort_by_key(|h| !h.pinned);
            assert!(v.hints[0].pinned);
            v.hints[1].remaining = std::time::Duration::from_secs(30);
        });
        w.render_frame(cx);
        let preview_height = |view: &Desktop| {
            view.list
                .bounds_for_item(view.lines.len())
                .unwrap()
                .size
                .height
        };
        let single = preview_height(entity.read(cx));
        entity.update(cx, |v, cx| {
            v.meter["preview"] = serde_json::json!(format!(
                "Others · {}",
                "The speaker continues talking. ".repeat(5)
            ));
            cx.notify();
        });
        w.render_frame(cx);
        assert!(preview_height(entity.read(cx)) > single);
        entity.update(cx, |v, cx| {
            v.meter["preview"] = serde_json::json!("Others · Next question?");
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(preview_height(entity.read(cx)), single);
        let second = std::time::Duration::from_secs(1);
        assert!(w.find_all("hints-paused").is_empty());
        w.hover("hint-list", cx);
        w.render_frame(cx);
        assert!(entity.read(cx).hover);
        assert!(w.find_all("hints-paused").is_empty());
        entity.update(cx, |v, cx| {
            assert!(!v.reading_hints());
            v.hints[1].hidden = false;
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find_all("hints-paused").len(), 1);
        assert!(w.find_all(("hint-pause", 0usize)).is_empty());
        assert_eq!(w.find_all(("hint-pause", 1usize)).len(), 1);
        entity.update(cx, |v, cx| {
            v.automate(second, w, cx);
            assert_eq!(v.hints[1].remaining.as_secs(), 30);
            v.hints[1].pinned = true;
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all("hints-paused").is_empty());
        entity.update(cx, |v, cx| {
            assert!(!v.reading_hints());
            v.hints[1].pinned = false;
            v.prefs.metrics = true;
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find_all("hints-paused").len(), 1);
        assert!(w.find_all("notes-paused").is_empty());
        let paused_hint = w.find("hints-paused").bounds();
        let track = w.find(("hint-track", 1usize)).bounds();
        w.hover("pause", cx);
        w.render_frame(cx);
        assert!(w.find_all("hints-paused").is_empty());
        assert_eq!(w.find("hints-timer").bounds(), paused_hint);
        assert_eq!(w.find(("hint-track", 1usize)).bounds(), track);
        let layout = |w: &gpui_kit::Window| {
            ["hints-timer", "notes-timer", "hint", "fold", "hint-list"]
                .map(|id| w.find(id).bounds())
        };
        let idle = layout(w);
        for (mode, timer, seconds) in [
            ("hint", "hints-timer", 1),
            ("memory", "hints-timer", 12),
            ("summary", "notes-timer", 123),
        ] {
            entity.update(cx, |v, cx| {
                v.processing = Some(mode);
                v.ui.work_seconds = seconds;
                cx.notify();
            });
            w.render_frame(cx);
            let label = format!("{seconds} s");
            assert_eq!(w.find(timer).label(), Some(label.as_str()));
            assert_eq!(layout(w), idle);
        }
        entity.update(cx, |v, cx| {
            v.processing = None;
            v.ui.work_seconds = 0;
            v.automate(second, w, cx);
            assert_eq!(v.hints[1].remaining.as_secs(), 29);
            v.paused = true;
        });
        w.render_frame(cx);
        assert_eq!(w.find_all(("hint-pause", 1usize)).len(), 1);
        entity.update(cx, |v, _| {
            v.paused = false;
            v.prefs.metrics = false;
        });
        w.render_frame(cx);
        w.click("hide-hints", cx);
        assert!(entity.read(cx).ui.no_hints);
        w.click("hide-hints", cx);
        w.click("fold", cx);
        assert!(entity.read(cx).ui.folded);
        w.within("rail").click("panel/notes", cx);
        w.within("rail").click("panel/qa", cx);
        assert!(entity.read(cx).ui.visible(Page::Notes) && entity.read(cx).ui.visible(Page::Ask));
        w.render_frame(cx);
        entity.update(cx, |v, cx| {
            assert!(!v.can_close(cx));
            v.recording = false;
            v.prefs.automatic = true;
            v.ui.finishing = true;
            v.ui.failed = vec!["hint"];
            v.last_analysis = v.transcript.clone();
            v.topics.memory["reviews"] = serde_json::json!([{"id":"pending"}]);
            v.automate(std::time::Duration::ZERO, w, cx);
            assert!(v.processing.is_none() && !v.ui.finishing);

            // A late caption still requires memory even after hints have failed.
            // Inspect dispatch before the single-threaded runtime polls the request.
            v.ui.finishing = true;
            v.captions(format!("{}\n[00:45] Ada · Last word", v.transcript), cx);
            v.automate(std::time::Duration::ZERO, w, cx);
            assert_eq!(v.processing, Some("memory"));
        });
    })
    .unwrap();
    assert_eq!(crate::store::topics(&dir).unwrap().goal, "Test goal");
    let persisted = std::fs::read_to_string(Preferences::path(&app.root)).unwrap();
    assert!(!persisted.contains("sensitive"));
    assert!(!persisted.contains("Test goal"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "short Windows output capture with a local Whisper installation"]
async fn record_and_resume_loopback() {
    use crate::live::Settings;
    use std::time::Duration;
    let temp = tempfile::tempdir().unwrap();
    let app = backend(temp.path().join("Spotkania")).unwrap();
    let mut resume = None;
    let mut previous = 0;
    for _ in 0..2 {
        let cfg = Settings {
            model: "whisper".into(),
            account: "personal".into(),
            languages: vec!["pl".into()],
            delay: "medium".into(),
            keywords: vec![],
            context: String::new(),
            polish_context: false,
            adaptive: true,
            voices: false,
        };
        let id = crate::start(
            &app,
            "Loopback".into(),
            cfg,
            vec!["default-output".into()],
            false,
            None,
            resume.clone(),
        )
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(360)).await;
        crate::pause(&app, true);
        let at = crate::meter(&app, 0, 0).unwrap()["ms"].as_u64().unwrap();
        assert!(at > previous);
        tokio::time::sleep(Duration::from_millis(180)).await;
        assert_eq!(crate::meter(&app, 0, 0).unwrap()["ms"], at);
        crate::pause(&app, false);
        crate::switch_audio(&app, id.clone(), vec!["default-output".into()])
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(320)).await;
        let result = crate::stop(&app, "Draft".into()).await.unwrap();
        assert!(result["error"].is_null(), "{result}");
        let m = crate::store::read(&app.root.join(&id)).unwrap();
        assert!(m.duration > at);
        assert_eq!(m.manual, "Draft");
        previous = m.duration;
        resume = Some(id);
    }
    let dir = app.root.join(resume.unwrap());
    assert!(dir.join("Minuta.md").is_file());
    assert_eq!(
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|f| f.path().extension().is_some_and(|x| x == "wav"))
            .count(),
        2
    );
}
