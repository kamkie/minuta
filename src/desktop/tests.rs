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
    assert_eq!(split_line("legacy"), ("", "", "legacy"));
    assert_eq!(clock(4_345_900), "01:12:25");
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
        w.click("lang/en", cx);
        assert_eq!(entity.read(cx).config(cx).languages, ["en"]);
        w.click("lang/pl", cx);
        assert_eq!(entity.read(cx).config(cx).languages, ["pl"]);
        w.click("audio", cx);
        assert_eq!(entity.read(cx).page, Page::Audio);
        w.click("tab-Notes", cx);
        assert_eq!(entity.read(cx).page, Page::Notes);
        w.click("tab-Setup", cx);
        assert_eq!(entity.read(cx).history.len(), 1);
        w.click("open/20250102030405006", cx);
    })
    .unwrap();
    settle(cx);
    cx.update_window(handle.into(), |_, w, cx| {
        let v = entity.read(cx);
        assert_eq!(v.id.as_deref(), Some(id), "{}", v.message);
        assert_eq!(v.get("manual", cx), "Draft");
        assert_eq!(v.lines.len(), 1);
        entity.update(cx, |v, cx| {
            v.set("key", "sensitive", w, cx);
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
                kind: "ask".into(),
                why: String::new(),
                hidden: true,
                pinned: false,
                details: false,
                remaining: std::time::Duration::ZERO,
                lifetime: ttl,
            });
            v.click("hide/0", w, cx);
            assert_eq!(v.hints[0].remaining, ttl);
        });
        for page in [
            Page::Hints,
            Page::Topics,
            Page::Ask,
            Page::Language,
            Page::Models,
            Page::Prompts,
            Page::Costs,
            Page::Tools,
            Page::Review,
        ] {
            entity.update(cx, |v, cx| v.navigate(page, w, cx));
            w.render_frame(cx);
        }
    })
    .unwrap();
    settle(cx);
    assert_eq!(crate::store::topics(&dir).unwrap().goal, "Test goal");
    let persisted = std::fs::read_to_string(Preferences::path(&app.root)).unwrap();
    assert!(!persisted.contains("sensitive"));
    assert!(!persisted.contains("Test goal"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "short Windows output capture with a local Whisper installation"]
async fn record_and_resume_loopback() {
    use crate::{State, live::Settings};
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
            State(&app),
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
        crate::pause(State(&app), true);
        let at = crate::meter(State(&app), 0, 0).unwrap()["ms"]
            .as_u64()
            .unwrap();
        assert!(at > previous);
        tokio::time::sleep(Duration::from_millis(180)).await;
        assert_eq!(crate::meter(State(&app), 0, 0).unwrap()["ms"], at);
        crate::pause(State(&app), false);
        crate::switch_audio(State(&app), id.clone(), vec!["default-output".into()])
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(320)).await;
        let result = crate::stop(State(&app), "Draft".into()).await.unwrap();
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
