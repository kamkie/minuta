use super::{A, Desktop, Page, Preferences, actions::split_line, backend, view::clock};
use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};

use super::actions::{Intent, VoiceAction};

#[test]
fn recognizes_running_minuta_across_builds() {
    assert!(super::is_minuta_title(crate::WINDOW_TITLE));
    assert!(super::is_minuta_title("Minuta 0.9.1"));
    assert!(super::is_minuta_title(
        "Minuta 0.9.2-pr54+1.g5632dffb8c.dirty"
    ));
    assert!(!super::is_minuta_title("Minuta notes"));
    assert!(!super::is_minuta_title("Other 0.9.1"));
}

#[gpui_kit::test]
fn muted_mic_preview_skips_empty_hint_without_disabling_hints(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.prefs.voice_commands = true;
            v.prefs.analysis = true;
            v.recording = true;
            v.captions(String::new(), cx);
            v.meter = serde_json::json!({"preview":"Ja · Draft", "ms":3000});
            v.session.hint_requested = true;
            v.request("memory", w, cx).unwrap();
            assert_eq!(v.session.hint_block, Some("no_turn"));
            assert!(!v.session.hint_requested);
            assert!(!v.session.failed.contains(&"memory"));
            assert!(!v.streams.contains_key("memory"));
        })
    });
}

#[gpui_kit::test]
fn muted_tail_preserves_answered_question_timer_after_late_remote_turn(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, _, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            let text = "[01:06] Ada · Can we ship?\n[01:10] Ja (muted) · Hmm";
            v.captions(text.into(), cx);
            v.session.hint_due = None;
            v.session.urgent = false;
            let mut rows = (*v.turns).clone();
            rows.insert(0, crate::store::TranscriptTurn::new(3, "OK"));
            v.update_captions(format!("[01:04] Bob · OK\n{text}"), rows, cx);
            assert_eq!(v.session.hint_due, None);
            assert!(!v.session.urgent);
        })
    });
}

#[test]
fn muted_intents_are_typed() {
    for action in ["ask", "note", "add_topic", "hint", "ignore"] {
        assert!(
            Intent::parse(&serde_json::json!({"action":action,"text":"Test"}).to_string()).is_ok()
        );
    }
    assert!(Intent::parse(r#"{"action":"stop","text":""}"#).is_err());
    assert_eq!(
        Intent::parse(r#"{"action":"ask","text":" "}"#)
            .unwrap()
            .action,
        VoiceAction::Ignore
    );
}

#[gpui_kit::test]
fn intentional_speech_keeps_reply_and_retroactive_actions_separate(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    cx.simulate_window_resize(f.handle, size(px(1400.), px(1080.)));
    f.run(cx,|entity,w,cx|{
        entity.update(cx,|v,cx|{
            v.recording=true;v.begin_session();v.prefs.analysis=true;v.sidebar=false;
            v.questions=serde_json::from_value(serde_json::json!([
                {"at":"now","model":"test","topic_id":"fire","question":"Who?","answer":"A","image":false,"after":false},
                {"at":"now","model":"test","topic_id":"tools","question":"When?","answer":"B","image":false,"after":false}
            ])).unwrap();
            v.click(A::FollowUp(0),w,cx);
            v.set("question","unfinished",w,cx);
            let target=v.voice_target(cx);
            assert_eq!(target.topic_id.as_deref(),Some("fire"));
            assert_eq!(target.reply,Some(0));
            assert!(target.text.is_empty());
            let fresh=v.fresh_voice_question(cx);
            assert!(fresh.reply.is_none() && fresh.topic_id.is_none());
            v.captions("[00:00] Ja · Check the export".into(),cx);
            v.click(A::Edit(0),w,cx);
            v.click(A::UseTurn(super::talk::UseTurn::Action),w,cx);
            assert_eq!(v.action_count(),1);
            assert_eq!(v.get("question",cx),"unfinished");
            let id=v.topics.memory["personal_tasks"][0]["id"].as_str().unwrap().to_owned();
            v.click(A::ToggleTask(id.clone()),w,cx);
            assert_eq!(v.topics.memory["task_results"][&id]["outcome"],"completed");
            assert!(v.transcript.contains("Ja · Check"));
            v.hints=vec![sample_hint("Keep"),sample_hint("Clear")];
            v.click(A::Pin(0),w,cx);
            v.dismiss_cues(cx).unwrap();
            assert!(v.hints[0].pinned && !v.hints[0].hidden);
            assert!(v.hints[1].hidden);
        });
        w.render_frame(cx);
        assert_eq!(w.find("hold-talk").label(),Some("Hold for command"));
        assert_eq!(w.find_all("hold-ask").len(),1);
    });
}

#[gpui_kit::test]
fn muted_voice_preserves_drafts(cx: &mut gpui_kit::TestAppContext) {
    let fixture = super::tests::Fixture::new(cx, true);
    fixture.run(cx,|entity,w,cx|{
        entity.update(cx,|v,cx|{
            v.set("manual","Draft",w,cx);
            v.set("topic","Unfinished",w,cx);
            for (action,text) in [(VoiceAction::Note,"44 ms"),(VoiceAction::AddTopic,"Budget")] {
                v.execute_voice(Intent{action,text:text.into(),topic_ids:vec![]},w,cx).unwrap();
            }
            assert_eq!(v.get("manual",cx),"Draft\n44 ms");
            assert_eq!(v.get("topic",cx),"Unfinished");
            assert!(v.topics.topics.iter().any(|t|t.title=="Budget"));
            v.prefs.voice_commands=true;
            v.recording=true;
            v.meter=serde_json::json!({"muted":true,"ms":69000});
            v.captions("[01:03] Ja (muted) · Just a second.".into(),cx);
            assert!(!v.has_meeting_speech());
            v.captions(String::new(),cx);
            v.captions("[01:06] Ada · Can we ship?".into(),cx);
            assert!(v.session.hint_due.is_some());
            let due=v.session.hint_due;
            v.meter["ms"]=serde_json::json!(74000);
            v.captions("[01:03] Ja (muted) · Just a second.\n[01:06] Ada · Can we ship?".into(),cx);
            assert_eq!(v.session.hint_due,due);
            assert_eq!(v.session.latest_change_ms,69000);
            v.captions("[01:00] Ja · Let's start.\n[01:03] Ja (muted) · Just a second.\n[01:08] Ja → Minuta · Add a topic about budget.".into(),cx);
        });
        w.render_frame(cx);
    });
}

#[test]
fn preference_round_trip_and_caption_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Spotkania");
    let mut prefs = Preferences::load(&root).unwrap();
    assert!(!prefs.voice_commands);
    prefs.voice_commands = true;
    prefs.glossary.insert("work".into(), "Minuta".into());
    prefs.save(&root).unwrap();
    let saved = Preferences::load(&root).unwrap();
    assert!(saved.voice_commands);
    assert_eq!(saved.glossary["work"], "Minuta");
    assert_eq!(split_line("[72:25] Jan · A · B"), ("72:25", "Jan", "A · B"));
    assert_eq!(split_line("plain"), ("", "", "plain"));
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

#[gpui_kit::test]
fn switching_profiles_resets_vocabulary_additions(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.prefs.account = "personal".into();
            v.session.initial_words = Some(Default::default());
            v.prefs.glossary.insert("work".into(), "GPUI, Serde".into());
            v.set_profile("work", w, cx).unwrap();
            assert_eq!(v.vocabulary_count(cx), (2, 0));
        })
    });
}

#[gpui_kit::test]
fn effort_and_prompts_are_independent_per_task(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.prefs.account = "personal".into();
            let model = "gpt-6.1-terra";
            for field in ["memory_model", "hint_model"] {
                v.set(field, model, w, cx);
            }
            v.set("summary_prompt", "Keep milestones", w, cx);
            v.set("hint_prompt", "Suggest an owner", w, cx);
            v.click(A::Effort("memory_model", "high".into()), w, cx);
            v.click(A::Effort("hint_model", "none".into()), w, cx);
            let mut p = Preferences::load(&v.backend.root).unwrap();
            assert_eq!(p.effort("memory_model", model), "high");
            assert_eq!(p.effort("hint_model", model), "none");
            assert_eq!(p.effort("hint_model", "gemini-4-helium"), "auto");
            assert_eq!(p.fields["summary_prompt"], "Keep milestones");
            assert_eq!(p.fields["hint_prompt"], "Suggest an owner");
            p.account = "work".into();
            assert_eq!(p.effort("memory_model", model), "auto");
            v.select_panel(Page::Models, w, cx);
            cx.notify();
        });
        w.render_frame(cx);
        entity.update(cx, |v, cx| {
            v.select_panel(Page::Prompts, w, cx);
            v.click(A::Prompt("summary"), w, cx);
            v.click(A::Prompt("hint"), w, cx);
            cx.notify();
        });
        w.render_frame(cx);
    });
}

#[test]
fn every_polish_label_has_a_translation() {
    crate::i18n::set_ui_language("pl");
    let literal = regex::Regex::new(r#"\bt\(\s*"([^"]+)""#).unwrap();
    let catalog = include_str!("resources.rs").split_once("fn t(").unwrap().1;
    let check = |key: &str| {
        let translated = super::t(key);
        assert_ne!(translated, key, "{key}");
        assert!(
            !translated.is_empty() && !translated.starts_with("<svg"),
            "{key}"
        );
    };
    for key in catalog
        .lines()
        .filter_map(|s| s.trim().strip_prefix('"')?.split_once("\" =>").map(|x| x.0))
    {
        check(key);
    }
    for path in std::fs::read_dir("src/desktop")
        .unwrap()
        .map(|p| p.unwrap().path())
        .filter(|p| !p.ends_with("tests.rs") && p.extension().is_some_and(|x| x == "rs"))
    {
        let source = std::fs::read_to_string(path).unwrap();
        for label in literal.captures_iter(&source) {
            check(&label[1]);
        }
    }
}
#[test]
fn native_workspace_icons_and_prompts() {
    use gpui_kit::AssetSource;
    let paths = super::resources::Icons.list("").unwrap();
    assert!(!paths.is_empty());
    for path in paths {
        let data = super::resources::icon_svg(&path);
        let svg = std::str::from_utf8(&data).unwrap();
        assert!(svg.trim_start().starts_with("<svg"), "{path}");
        assert!(
            roxmltree::Document::parse(svg)
                .unwrap()
                .root_element()
                .first_element_child()
                .is_some(),
            "{path}"
        );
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

pub(super) const ID: &str = "20250102030405006";
pub(super) struct Fixture {
    _temp: tempfile::TempDir,
    pub(super) rt: tokio::runtime::Runtime,
    handle: gpui_kit::AnyWindowHandle,
    entity: gpui_kit::Entity<Desktop>,
}
impl Fixture {
    pub(super) fn new(cx: &mut TestAppContext, open: bool) -> Self {
        Self::in_dir(cx, open, tempfile::tempdir().unwrap())
    }
    pub(super) fn in_dir(cx: &mut TestAppContext, open: bool, temp: tempfile::TempDir) -> Self {
        // GPUI's deterministic scheduler must also receive Tokio wakeups on this thread.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let app = backend(temp.path().join("Spotkania")).unwrap();
        Preferences::default().save(&app.root).unwrap();
        let id = ID;
        let dir = app.root.join(id);
        std::fs::create_dir(&dir).unwrap();
        crate::store::save(
            &dir,
            &crate::store::Meeting {
                private_meeting: false,
                id: id.into(),
                title: "Review".into(),
                language: "pl".into(),
                duration: 8200,
                context: "Agenda".into(),
                manual: "Draft".into(),
                ..Default::default()
            },
        )
        .unwrap();
        crate::store::recover_transcript(&dir, "[00:02] Ja · Test").unwrap();
        cx.update(gpui_kit::init);
        let mut entity = None;
        let handle = cx.open_window(size(px(760.), px(600.)), |w, cx| {
            let view = cx.new(|cx| Desktop::new(app.clone(), rt.handle().clone(), w, cx));
            entity = Some(view.clone());
            let shell = cx.new(|cx| super::Shell::new(view, cx));
            Root::new(shell, w, cx)
        });

        let f = Self {
            _temp: temp,
            rt,
            handle: handle.into(),
            entity: entity.unwrap(),
        };
        f.settle(cx);
        if open {
            f.run(cx, |entity, w, cx| {
                entity.update(cx, |v, cx| v.click(A::Open(ID.into()), w, cx))
            });
            f.settle(cx);
        }
        f
    }
    pub(super) fn entity(&self) -> &gpui_kit::Entity<Desktop> {
        &self.entity
    }
    pub(super) fn window(&self) -> gpui_kit::AnyWindowHandle {
        self.handle
    }
    pub(super) fn resize(&self, cx: &mut TestAppContext, width: f32, height: f32) {
        cx.simulate_window_resize(self.handle, size(px(width), px(height)));
    }
    fn settle(&self, cx: &mut TestAppContext) {
        for _ in 0..250 {
            self.rt.block_on(tokio::task::yield_now());
            cx.run_until_parked();
            if cx.update(|cx| self.entity.read(cx).pending == 0) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("desktop worker did not finish")
    }
    /// Advance both schedulers once.
    pub(super) fn poll(&self, cx: &mut TestAppContext) {
        for _ in 0..8 {
            self.rt.block_on(tokio::task::yield_now());
            cx.run_until_parked();
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    pub(super) fn until(&self, cx: &mut TestAppContext, done: impl Fn(&Desktop) -> bool) {
        self.wait_within(cx, std::time::Duration::from_secs(20), done);
    }
    pub(super) fn wait_within(
        &self,
        cx: &mut TestAppContext,
        limit: std::time::Duration,
        done: impl Fn(&Desktop) -> bool,
    ) {
        let limit = std::time::Instant::now() + limit;
        while !cx.update(|cx| done(self.entity.read(cx))) {
            assert!(std::time::Instant::now() < limit, "desktop did not settle");
            self.poll(cx);
        }
    }
    /// Run the normal Stop sequence after recording has ended.
    pub(super) fn finish_within(
        &self,
        cx: &mut TestAppContext,
        limit: std::time::Duration,
        mut watch: impl FnMut(&Desktop),
    ) {
        let limit = std::time::Instant::now() + limit;
        loop {
            let (mut finishing, mut busy) = (false, false);
            self.run(cx, |entity, w, cx| {
                entity.update(cx, |v, cx| {
                    v.automate(std::time::Duration::ZERO, w, cx);
                    watch(v);
                    finishing = v.session.finishing || v.pending > 0;
                    busy = v.busy.is_some();
                })
            });
            if !finishing {
                return;
            }
            assert!(std::time::Instant::now() < limit, "Stop did not finish");
            if busy {
                // Tool calls wait on the UI clock while a file is read.
                cx.executor()
                    .advance_clock(std::time::Duration::from_millis(25));
            }
            self.poll(cx);
        }
    }
    /// The files outlive the window, for example to be read by a Codex thread.
    pub(super) fn into_files(self) -> tempfile::TempDir {
        self._temp
    }
    pub(super) fn finish(&self, cx: &mut TestAppContext) {
        self.finish_within(cx, std::time::Duration::from_secs(20), |_| {});
    }
    pub(super) fn run(
        &self,
        cx: &mut TestAppContext,
        test: impl FnOnce(&gpui_kit::Entity<Desktop>, &mut gpui_kit::Window, &mut gpui_kit::App),
    ) {
        cx.update_window(self.handle, |_, w, cx| {
            w.render_frame(cx);
            test(&self.entity, w, cx)
        })
        .unwrap();
    }
}
#[gpui_kit::test]
fn meeting_mode_overrides_only_the_active_account_and_preserves_advanced(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.prefs.account = "personal".into();
            v.prefs.analysis = true;
            v.set("speech", "whisper", w, cx);
            v.click(A::MeetingMode("private".into()), w, cx);
            assert!(v.private_meeting());
            assert!(!v.analysis_enabled());
            assert_eq!(v.config(cx).model, crate::cohere::ID);
            v.click(A::SaveMode, w, cx);
            let (p, error) = Preferences::recover(&v.backend.root);
            assert!(error.is_empty());
            assert_eq!(p.profiles["personal"]["meeting_mode"], "private");
            assert_eq!(p.fields["speech"], "whisper");
            assert!(p.analysis);
            v.click(A::MeetingMode("custom".into()), w, cx);
            assert_eq!(v.config(cx).model, "whisper");
            assert!(v.analysis_enabled());
            v.click(A::MeetingMode("cloud".into()), w, cx);
            assert_eq!(v.config(cx).model, "gemini-transcribe-live-1");
            v.click(A::MeetingMode("reset".into()), w, cx);
            assert!(v.config(cx).private_meeting);
            v.set_profile("work", w, cx).unwrap();
            assert!(v.private_meeting());
            assert_eq!(v.default_mode(), super::Mode::Custom);
            v.click(A::MeetingMode("reset".into()), w, cx);
            assert_eq!(v.mode(), super::Mode::Custom);
            v.set_profile("personal", w, cx).unwrap();
            assert!(v.private_meeting());
            assert_eq!(v.saved_field("speech", cx), "whisper");
        })
    });
}

#[gpui_kit::test]
fn live_astra_profile_and_draft_lifecycle(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.prefs.account = "personal".into();
            v.prefs.analysis = true;
            v.prefs.final_notes = true;
            v.session.mode = Some(super::Mode::Device);
            v.set("final_model", "gpt-6.3-astra", w, cx);
            v.accounts = serde_json::json!({"chatgpt":{"personal":{"plan":true}}});
            assert_eq!(v.draft_mode(), "after");
            assert!(!v.live_drafts(cx));
            v.click(A::AstraNotes("session".into()), w, cx);
            assert_eq!(v.draft_mode(), "session");
            assert!(v.live_drafts(cx));
            v.click(A::AstraNotes("audio".into()), w, cx);
            assert_eq!(v.draft_mode(), "audio");
            let (prefs, error) = Preferences::recover(&v.backend.root);
            assert!(error.is_empty());
            assert_eq!(prefs.profiles["personal"]["astra_notes"], "audio");
            v.click(A::AstraNotes("after".into()), w, cx);
            assert!(!v.live_drafts(cx));
            v.click(A::AstraNotes("live".into()), w, cx);
            v.session.mode = Some(super::Mode::Private);
            assert!(!v.live_drafts(cx));
            v.session.mode = Some(super::Mode::Device);
            v.recording = true;
            v.begin_session();
            v.click(A::AstraNotes("audio".into()), w, cx);
            assert_eq!(v.draft_mode(), "live");
            v.captions("[00:00] Ja · Spoken".into(), cx);
            v.session.drafts.ready = Some(crate::notes::Draft {
                speech: v.transcript.clone(),
                text: "Draft".into(),
            });
            v.captions("[00:00] Ja · Spoken\n[00:03] Ada · New".into(), cx);
            assert!(v.session.drafts.ready.is_some());
            v.captions("[00:00] Ja (muted) · Spoken\n[00:03] Ada · New".into(), cx);
            assert!(v.session.drafts.ready.is_none());
            v.session.drafts.writing = true;
            v.recording = false;
            v.end_after = true;
            v.session.finishing = true;
            assert!(v.accepting_drafts());
            v.end_after = false;
            assert!(!v.accepting_drafts());
            v.session.finishing = false;
            assert!(!v.working());
            v.session.drafts.refining = true;
            assert!(v.working());
            assert!(v.phase().is_some());
        });
    });
}

#[gpui_kit::test]
fn device_setup_and_private_override_survive_account_selection(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.prefs
                .profiles
                .entry(String::new())
                .or_default()
                .insert("meeting_mode".into(), "device".into());
            v.set_profile("personal", w, cx).unwrap();
            assert_eq!(v.mode(), super::Mode::Device);
            assert_eq!(v.config(cx).model, crate::cohere::ID);
            v.click(A::MeetingMode("private".into()), w, cx);
            v.set_profile("work", w, cx).unwrap();
            assert!(v.config(cx).private_meeting);
            assert!(!v.analysis_enabled());
        })
    });
}

#[gpui_kit::test]
fn history_preserves_prepared_private_mode(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.click(A::MeetingMode("private".into()), w, cx);
            v.click(A::Open(ID.into()), w, cx);
        })
    });
    f.settle(cx);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            assert_eq!(v.id.as_deref(), Some(ID));
            assert!(!v.private_meeting());
            v.click(A::New, w, cx);
            assert!(v.id.is_none());
            assert!(v.config(cx).private_meeting);
        })
    });
}

#[gpui_kit::test]
fn failed_astra_save_can_be_retried_without_another_request(cx: &mut TestAppContext) {
    use super::astra_review::ReviewState;
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            let archive =
                crate::quality::Archive::load(&v.backend.root.join(ID), &v.transcript, 8200, "pl")
                    .unwrap();
            let review = crate::quality::Review::fixture(archive);
            v.ui.reviews
                .insert(ID.into(), ReviewState::Ready(Box::new(review)));
            *v.backend.processing.lock().unwrap() = true;
            v.click(A::ApplyReview, w, cx);
        })
    });
    f.settle(cx);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            assert!(matches!(v.ui.reviews.get(ID), Some(ReviewState::Ready(_))));
            assert!(v.transcript.contains("Test"));
            *v.backend.processing.lock().unwrap() = false;
            v.click(A::ApplyReview, w, cx);
        })
    });
    f.settle(cx);
    f.run(cx, |entity, _, cx| {
        let v = entity.read(cx);
        assert!(v.transcript.contains("Revised"), "{}", v.message);
        assert!(!v.ui.reviews.contains_key(ID));
    });
}

#[gpui_kit::test]
fn private_archive_stays_offline_on_reopen_and_resume(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            let dir = v.backend.root.join(ID);
            let mut m = crate::store::read(&dir).unwrap();
            m.private_meeting = true;
            crate::store::save(&dir, &m).unwrap();
            v.click(A::Open(ID.into()), w, cx);
        })
    });
    f.settle(cx);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.prefs.analysis = true;
            v.click(A::MeetingMode("cloud".into()), w, cx);
            v.click(A::ReviewLogin, w, cx);
            assert!(v.ui.reviews.is_empty());
            assert!(!v.analysis_enabled());
            v.begin_session();
            assert!(v.config(cx).private_meeting);
            assert_eq!(v.config(cx).model, crate::cohere::ID);
        })
    });
}

#[gpui_kit::test]
fn incomplete_local_question_defers_only_its_own_hint(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, _, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.meter = serde_json::json!({"ms":3600,"defer_turn":17});
            let first = crate::store::TranscriptTurn::new(17, "How?");
            v.update_captions("[00:01] Ada · How?".into(), vec![first.clone()], cx);
            assert!(v.transcript.contains("How?"));
            assert!(!v.session.urgent);
            assert_eq!(
                v.session.hint_due,
                Some(v.ms() + v.prefs.turn_delay() + 500)
            );
            v.update_captions(
                "[00:01] Ada · How?\n[00:04] Ada · How soon?".into(),
                vec![first, crate::store::TranscriptTurn::new(18, "How soon?")],
                cx,
            );
            assert!(v.session.urgent);
            assert_eq!(v.session.hint_due, Some(v.ms() + v.prefs.turn_delay()));
        })
    });
}

#[test]
fn dock_slots_are_independent_and_ordered() {
    let mut ui = super::Workspace::default();
    ui.show(Page::Audio);
    ui.show(Page::Ask);
    for bottom in [
        Page::Models,
        Page::Costs,
        Page::Language,
        Page::Prompts,
        Page::Keys,
    ] {
        ui.show(bottom);
        assert_eq!((ui.meeting, ui.settings), (Some(Page::Ask), Some(bottom)));
    }
    ui.show(Page::Topics);
    ui.remove(Page::Ask);
    assert!(ui.visible(Page::Topics) && ui.visible(Page::Keys));
    ui.start_notes();
    assert!(ui.visible(Page::Keys) && ui.meeting.is_none());
}

#[gpui_kit::test]
fn live_evidence_stays_in_view_until_follow_is_restored(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 960., 720.);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.sidebar = false;
            v.prefs.analysis = true;
            v.begin_session();
            let text = (0..80)
                .map(|i| format!("[{:02}:{:02}] Ada · Turn {i}", i / 60, i % 60))
                .collect::<Vec<_>>()
                .join("\n");
            v.captions(text, cx);
            let proof = serde_json::json!({
                "turn_id": 2, "time": "00:01", "speaker": "Ada", "quote": "Turn 1"
            });
            v.topics.topics.push(
                serde_json::from_value(serde_json::json!({
                    "title": "Review", "status": "open", "evidence": proof
                }))
                .unwrap(),
            );
            v.click(A::Follow, w, cx);
        });
        w.render_frame(cx);
        for hidden in [false, true] {
            for topic in [false, true] {
                assert!(entity.read(cx).list.is_following_tail());
                if hidden {
                    w.click("rail/HideTranscript", cx);
                    w.render_frame(cx);
                    assert!(w.find_all("live-transcript").is_empty());
                }
                let index = if topic { 1 } else { 12 };
                entity.update(cx, |v, cx| {
                    let action = if topic {
                        assert_eq!(
                            v.topics.topics[0].fields["evidence"]["turn_id"],
                            v.turns[index].turn_id
                        );
                        A::Evidence(0)
                    } else {
                        A::TurnEvidence(v.turns[index].turn_id)
                    };
                    v.click(action, w, cx);
                });
                w.render_frame(cx);
                entity.update(cx, |v, cx| {
                    v.captions(format!("{}\n[01:25] Ada · Another turn", v.transcript), cx);
                    cx.notify();
                });
                for _ in 0..3 {
                    w.render_frame(cx);
                }
                let panel = w.find("live-transcript").bounds();
                let row = w.find(("caption-body", index)).bounds();
                assert!(
                    row.top() >= panel.top() && row.bottom() <= panel.bottom(),
                    "{row:?} in {panel:?}"
                );
                assert!(!entity.read(cx).list.is_following_tail());
                w.click("Follow", cx);
                w.render_frame(cx);
                assert!(entity.read(cx).list.is_following_tail());
                assert!(w.find_all(("caption-body", index)).is_empty());
            }
        }
    });
}

#[gpui_kit::test]
fn rail_remembers_activation_across_dialogs_and_discards_hidden_slots(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| cost_review(v, w, cx));
        w.render_frame(cx);
        w.click("rail/Panel(Audio)", cx);
        w.click("rail/Panel(Ask)", cx);
        entity.update(cx, |v, cx| v.click(A::Modal(Page::History), w, cx));
        w.render_frame(cx);
        assert_eq!(entity.read(cx).ui.modal, Some(Page::History));
        w.press("escape", cx);
        w.render_frame(cx);
        assert!(entity.read(cx).ui.modal.is_none());
        assert!(entity.read(cx).ui.visible(Page::Ask));
        w.press("escape", cx);
        assert!(entity.read(cx).ui.visible(Page::Audio));
        assert!(entity.read(cx).ui.meeting.is_none());
        w.click("rail/Panel(Models)", cx);
        w.click("rail/Panel(Ask)", cx);
        w.click("Sidebar", cx);
        assert!(entity.read(cx).ui.hidden);
        w.click("rail/Panel(Audio)", cx);
        w.render_frame(cx);
        assert!(entity.read(cx).ui.visible(Page::Audio));
        assert!(entity.read(cx).ui.meeting.is_none());
        assert!(w.find_all("divider-Tools").is_empty());
    });
}

#[gpui_kit::test]
fn home_setup_opens_models_and_keeps_topics(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        w.click("rail/Panel(Topics)", cx);
        w.click("rail/Panel(Audio)", cx);
        for _ in 0..2 {
            entity.update(cx, |v, cx| v.click(A::Settings, w, cx));
            assert!(entity.read(cx).ui.visible(Page::Models));
            assert!(entity.read(cx).ui.visible(Page::Topics));
        }
    });
}

#[gpui_kit::test]
fn rail_switches_only_the_selected_slot(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 1280., 800.);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| cost_review(v, w, cx));
        w.render_frame(cx);
        w.click("rail/Panel(Ask)", cx);
        for (page, id) in [
            (Page::Audio, "rail/Panel(Audio)"),
            (Page::Models, "rail/Panel(Models)"),
            (Page::Costs, "rail/Panel(Costs)"),
        ] {
            w.click(id, cx);
            w.render_frame(cx);
            w.render_frame(cx);
            let ui = &entity.read(cx).ui;
            assert_eq!((ui.meeting, ui.settings), (Some(Page::Ask), Some(page)));
            let divider = w.find("divider-Tools").bounds();
            assert!(w.find("ClosePanel(Ask)").bounds().bottom() < divider.top());
            assert!(w.find(format!("ClosePanel({page:?})")).bounds().top() > divider.bottom());
        }
        w.click("rail/Panel(Costs)", cx);
        assert!(entity.read(cx).ui.visible(Page::Ask));
        assert!(entity.read(cx).ui.settings.is_none());
        w.click("rail/Panel(Ask)", cx);
        assert!(!entity.read(cx).ui.docked());

        entity.update(cx, |v, cx| v.click(A::Settings, w, cx));
        w.render_frame(cx);
        assert!(entity.read(cx).ui.visible(Page::Models));
        w.click("rail/Panel(Ask)", cx);
        w.click("Zoom", cx);
        assert!(!entity.read(cx).ui.visible(Page::Models));
        w.click("rail/Panel(Audio)", cx);
        assert!(entity.read(cx).ui.visible(Page::Ask));
        w.click("ClosePanel(Ask)", cx);
        assert!(entity.read(cx).ui.visible(Page::Audio));
        w.click("rail/Panel(Ask)", cx);
        w.press("escape", cx);
        assert!(entity.read(cx).ui.visible(Page::Audio));
        assert!(entity.read(cx).ui.meeting.is_none());
        w.click("rail/Panel(Ask)", cx);
        w.click("ClosePanel(Audio)", cx);
        assert!(entity.read(cx).ui.visible(Page::Ask));
        w.click("rail/Panel(Models)", cx);
        w.press("escape", cx);
        assert!(entity.read(cx).ui.visible(Page::Ask));
        assert!(entity.read(cx).ui.settings.is_none());
        w.press("escape", cx);
        assert!(!entity.read(cx).ui.docked());
    });
}

#[gpui_kit::test]
fn rail_never_hides_the_last_live_pane(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| cost_review(v, w, cx));
        w.render_frame(cx);
        for (first, second, last, pane) in [
            (
                "rail/HideNotes",
                "rail/HideHints",
                "rail/HideTranscript",
                "live-transcript",
            ),
            (
                "rail/HideTranscript",
                "rail/HideNotes",
                "rail/HideHints",
                "live-hints",
            ),
            (
                "rail/HideHints",
                "rail/HideTranscript",
                "rail/HideNotes",
                "live-notes",
            ),
        ] {
            w.click(first, cx);
            w.click(second, cx);
            w.render_frame(cx);
            assert_eq!(w.find(last).disabled(), Some(true));
            w.click(last, cx);
            w.render_frame(cx);
            assert_eq!(w.find(last).checked(), Some(true));
            assert!(w.find(pane).bounds().size.width > px(650.));
            w.click(second, cx);
            w.click(first, cx);
        }
        w.click("rail/HideTranscript", cx);
        entity.update(cx, |v, cx| {
            v.click(A::TurnEvidence(v.turns[0].turn_id), w, cx)
        });
        w.render_frame(cx);
        assert_eq!(w.find_all("live-transcript").len(), 1);
        w.click("rail/HideNotes", cx);
        w.click("rail/HideTranscript", cx);
        entity.update(cx, |v, cx| {
            v.prefs.analysis = false;
            v.begin_session();
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all("rail/HideHints").is_empty());
        assert!(w.find_all("rail/Panel(Ask)").is_empty());
        assert_eq!(w.find("rail/HideTranscript").checked(), Some(true));
        w.click("rail/HideTranscript", cx);
        assert_eq!(w.find_all("live-transcript").len(), 1);
    });
}

#[gpui_kit::test]
fn live_notes_visibility_belongs_to_the_rail_in_each_layout(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            cost_review(v, w, cx);
            v.prefs.metrics = false;
            v.click(A::ToggleNotes(super::NotesSection::Personal), w, cx);
            v.click(A::ToggleSubject(1), w, cx);
        });
    });
    for width in [600., 960., 1400.] {
        f.resize(cx, width, 1050.);
        f.run(cx, |_, w, cx| {
            let rail = "rail/HideNotes";
            let title = "live-notes-title";
            assert_eq!(w.find(title).expanded(), None);
            assert!(w.try_find("Fold").is_none());
            w.click(title, cx);
            w.render_frame(cx);
            assert_eq!(w.find(rail).checked(), Some(true));
            assert!(w.find("notes-body").bounds().size.height > px(0.));
            w.click("ToggleNotes(Topics)", cx);
            w.click(rail, cx);
            w.render_frame(cx);
            assert_eq!(w.find(rail).checked(), Some(false));
            assert!(w.try_find("live-notes").is_none());
            assert!(w.try_find("notes-body").is_none());
            w.click(rail, cx);
            w.render_frame(cx);
            assert_eq!(w.find(rail).checked(), Some(true));
            assert_eq!(w.find("ToggleNotes(Topics)").expanded(), Some(false));
            w.click("ToggleNotes(Topics)", cx);
            w.render_frame(cx);
            assert_eq!(w.find("ToggleSubject(0)").expanded(), Some(true));
            assert_eq!(w.find("ToggleSubject(1)").expanded(), Some(false));
        });
    }
}

#[gpui_kit::test]
fn audio_and_two_panel_navigation(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        w.within("rail").click("rail/Panel(Audio)", cx);
        assert!(entity.read(cx).ui.visible(Page::Audio));
        w.within("rail").click("rail/Panel(Audio)", cx);
        assert!(!entity.read(cx).ui.docked());
        w.within("rail").click("rail/Panel(Language)", cx);
        entity.update(cx, |v, cx| v.click(A::LanguageAdd("en"), w, cx));
        assert!(
            entity
                .read(cx)
                .config(cx)
                .languages
                .iter()
                .any(|k| k == "en")
        );
        w.within("rail").click("rail/Panel(Prompts)", cx);
        assert_eq!(entity.read(cx).ui.settings, Some(Page::Prompts));
        w.within("rail").click("rail/Panel(Models)", cx);
        assert_eq!(entity.read(cx).ui.settings, Some(Page::Models));
        w.within("rail").click("rail/Panel(Models)", cx);
        assert!(!entity.read(cx).ui.docked());
        assert_eq!(entity.read(cx).history.len(), 1);
        w.click("library/Open(\"20250102030405006\")", cx);
    });
    f.settle(cx);
    f.run(cx, |entity, _w, cx| {
        let v = entity.read(cx);
        assert_eq!(v.id.as_deref(), Some(ID), "{}", v.message);
        assert_eq!(v.get("manual", cx), "Draft");
        assert_eq!(v.meeting_heading(cx), "Review");
        assert_eq!(v.lines.len(), 1);
    });
}
#[gpui_kit::test]
fn meeting_list_loads_apart_from_startup_and_ignores_late_results(cx: &mut TestAppContext) {
    use super::Library;
    let status = |w: &gpui_kit::Window| w.find("library-status").label().unwrap().to_string();
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        assert!(w.find_all("library-status").is_empty());
        entity.update(cx, |v, cx| {
            // Startup again, with a list that takes longer than everything else.
            v.accounts = serde_json::Value::Null;
            v.history.clear();
            v.library = Library::Loading;
            v.refresh(w, cx);
            v.history_request += 1;
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(status(w), "Loading meetings…");
    });
    f.settle(cx);
    f.run(cx, |entity, w, cx| {
        // Devices and accounts arrived, so recording can start.
        assert!(entity.read(cx).accounts.is_object());
        assert!(entity.read(cx).idle());
        assert_eq!(status(w), "Loading meetings…");
        entity.update(cx, |v, cx| {
            let request = v.history_request;
            // A failed first read is not an empty library.
            v.show_history(request, Err("Meeting file error.".into()));
            assert_eq!(v.message, "Meeting file error.");
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(status(w), "Could not load meetings.");
        entity.update(cx, |v, cx| {
            v.show_history(v.history_request, Ok(vec![]));
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(status(w), "Your recordings and notes will appear here.");
        entity.update(cx, |v, cx| v.refresh_history(w, cx));
    });
    f.settle(cx);
    f.run(cx, |entity, w, cx| {
        assert!(w.find_all("library-status").is_empty());
        entity.update(cx, |v, _| {
            let late = v.history_request - 1;
            v.message.clear();
            v.show_history(late, Ok(vec![]));
            v.show_history(late, Err("Late".into()));
            assert_eq!((v.history.len(), v.library), (1, Library::Ready));
            assert!(v.message.is_empty());
        });
    });
}

#[gpui_kit::test]
fn start_time_includes_saving_the_settings(cx: &mut TestAppContext) {
    use std::time::{Duration, Instant};
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.prefs.account = "personal".into();
            v.prefs.analysis = false;
            v.accounts = serde_json::json!({"whisper":true});
            v.set("speech", "whisper", w, cx);
            v.prefs.slow_disk = Duration::from_millis(80);
            // Stops before devices are opened.
            let clicked = Instant::now();
            let request = v.prepare_start(clicked, w, cx).unwrap();
            assert_eq!(request.clicked, clicked);
            assert!(request.prepared - request.clicked >= Duration::from_millis(80));
            assert!(request.prepared <= Instant::now());
        });
    });
}

#[gpui_kit::test]
fn recording_says_that_transcription_is_starting(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        for (starting, text) in [
            (true, "Recording. Transcription is starting…"),
            (false, "Waiting for the first turn…"),
        ] {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.captions(String::new(), cx);
                v.meter = serde_json::json!({"starting":starting});
                cx.notify();
            });
            w.render_frame(cx);
            assert_eq!(w.find("transcript-empty").label().unwrap(), text);
        }
    });
}

// Measures the real path on this PC. It opens the default output only and
// deletes the short recording.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Windows output capture and the Cohere runtime in MINUTA_TEST_HOME"]
async fn capture_starts_before_the_local_model() {
    use std::time::{Duration, Instant};
    let temp = tempfile::tempdir().unwrap();
    let app = backend(temp.path().join("Spotkania")).unwrap();
    for _ in 0..3 {
        let clicked = Instant::now();
        let output = crate::audio::devices().defaults[1].clone().unwrap();
        let settings = serde_json::from_value(serde_json::json!({
            "account":"personal","model":crate::cohere::ID,"languages":["en"],"delay":"minimal",
            "keywords":[],"context":"","adaptive":true
        }))
        .unwrap();
        let recording = crate::Recording {
            title: "Start".into(),
            settings,
            ids: [vec![], vec![output]],
            teams: Default::default(),
            pair: None,
            resume: None,
            clicked,
            prepared: clicked,
        };
        let id = crate::start(&app, recording).unwrap();
        assert_eq!(crate::meter(&app, 0, 0).unwrap().status["starting"], true);
        while crate::meter(&app, 0, 0).unwrap().status["starting"] == true {
            assert!(clicked.elapsed() < Duration::from_secs(60));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let result = crate::stop(&app, String::new()).await.unwrap();
        assert!(result["error"].is_null(), "{result}");
        crate::diagnostics::flush();
        let log = std::fs::read_to_string(app.root.join(id).join("app.log")).unwrap();
        for line in log.lines().filter(|l| l.contains("_ms\"")) {
            println!("{line}");
        }
    }
}

#[gpui_kit::test]
fn topics_undo_and_settings_persistence(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.set("openai_key", "sensitive", w, cx);
            v.set("goal", "Test goal", w, cx);
            v.save_topics(cx).unwrap();
            v.persist(cx).unwrap();
            v.topic_error = Some("broken".into());
            v.set("topic", "Keep draft", w, cx);
            v.click(A::Topic, w, cx);
            assert!(v.topics.topics.is_empty());
            assert_eq!(v.get("topic", cx), "Keep draft");
            v.topic_error = None;
            let ttl = std::time::Duration::from_secs(120);
            v.hints.push(super::assistant::Hint {
                hint_id: usize::MAX,
                covered_follow_up: false,
                record: None,
                qa: None,
                subject: String::new(),
                text: "Test".into(),
                topic: String::new(),
                intent: String::new(),
                experiment: String::new(),
                merge_targets: vec![],
                sources: Default::default(),
                requested: false,
                stale: false,
                retried: false,
                kind: "ask".into(),
                why: String::new(),
                hidden: true,
                pinned: false,
                remaining: std::time::Duration::ZERO,
                lifetime: ttl,
            });
            v.click(A::Hide(0), w, cx);
            assert_eq!(v.hints[0].remaining, ttl);
            v.click(A::Pin(0), w, cx);
            assert!(!v.hints[0].topic.is_empty());
            assert_eq!(v.topics.topics.len(), 1);
            v.click(A::Later(0), w, cx);
            assert!(matches!(
                v.topics.topics[0].status,
                crate::store::TopicStatus::Deferred
            ));
            v.topics.memory["cursor"] = serde_json::json!([19, 22]);
            v.click(A::UndoTopic, w, cx);
            v.click(A::Later(0), w, cx);
            v.set("topic", "Another", w, cx);
            v.click(A::Topic, w, cx);
            assert!(v.session.undo_topic.is_none());
            v.click(A::UndoTopic, w, cx);
            assert!(matches!(
                v.topics.topics[0].status,
                crate::store::TopicStatus::Deferred
            ));
            v.click(A::Reopen(0), w, cx);
            v.click(A::DeleteTopic(1), w, cx);
            v.set("topic", "Another?", w, cx);
            v.click(A::Topic, w, cx);
            assert_eq!(v.topics.memory["removed"], serde_json::json!([]));
            v.set("topic", "Another", w, cx);
            v.click(A::Topic, w, cx);
            assert_eq!(v.topics.topics.len(), 2);
            assert_eq!(v.topics.memory["cursor"], serde_json::json!([19, 22]));
            assert_eq!(v.topics.topics[1].title, "Another?");
            v.click(A::DeleteTopic(1), w, cx);
            v.topics.memory["phase"] = serde_json::json!("listening");
            v.click(A::UndoTopic, w, cx);
            assert_eq!(v.topics.memory["phase"], "listening");
            assert_eq!(v.topics.topics[1].title, "Another?");
            v.set("ask_prompt", "custom text", w, cx);
            v.persist(cx).unwrap();
            assert!(!v.prefs.fields.contains_key("hint_prompt"));
            assert_eq!(v.prefs.fields["ask_prompt"], "custom text");
            assert!(v.prefs.analysis);
            assert!(matches!(
                v.topics.topics[0].status,
                crate::store::TopicStatus::Open
            ));
            v.click(A::Hide(0), w, cx);
            assert!(v.hints[0].hidden);
            v.click(A::UndoHint, w, cx);
            v.restore_hints();
            assert!(
                v.hints
                    .iter()
                    .any(|h| h.pinned && !h.hidden && h.text == "Test")
            );
            let app = &v.backend;
            let dir = app.root.join(ID);
            assert_eq!(crate::store::topics(&dir).unwrap().goal, "Test goal");
            let persisted = std::fs::read_to_string(Preferences::path(&app.root)).unwrap();
            assert!(!persisted.contains("sensitive"));
            assert!(!persisted.contains("Test goal"));
        });
    });
}
#[gpui_kit::test]
fn hover_revisions_retries_and_pins(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx,|entity,w,cx|{
 entity.update(cx,|v,cx|{v.hints.push(sample_hint("Test"));            v.hints[0].pinned = false;
            v.recording = true;
            v.paused = true;
            v.hover = true;
            for text in ["Question A", "Question B"] {
                v.session.held_hints.push((
                    vec![serde_json::json!({"text":text,"kind":"ask"})],
                    super::hints::HintRun{invited:true,goal:v.get("goal",cx),..Default::default()},
                ));
            }
            v.automate(std::time::Duration::ZERO, w, cx);
            assert_eq!(v.hints.len(), 1);
            v.hover = false;
            v.hints[0].pinned = true;
            v.automate(std::time::Duration::ZERO, w, cx);
            assert_eq!(v.hints.len(), 3);
            v.update_captions("[00:01] Ada · Hello\n[00:02] Ja · Test".into(),vec![crate::store::TranscriptTurn::new(2,"Hello"),v.turns[0].clone()],cx);
            assert!(!v.hints[1].hidden);
            v.captions("[00:02] Ja · Test".into(),cx);
            assert!(v.hints[1].hidden);
            v.hints[1].hidden=false;
            v.hints[2].hidden=false;
            v.recording = false;
            v.paused = false;
            v.captions("[00:02] Ja · Question answered".into(),cx);
            let addressed=serde_json::json!({"addressed":[{"resolution":"answered","reason":"Direct answer","intent":"approver","index":0,"turn_id":1,"quote":"Question answered"},{"resolution":"answered","reason":"Direct answer","intent":"approver","index":1,"turn_id":1,"quote":"Question answered"}]});
            let submitted=[(v.hints[1].hint_id,"Question A".into(),String::new()),(v.hints[2].hint_id,"Question B".into(),String::new())];
            v.session.addressed=super::assistant::addressed_hints(&addressed,&submitted,&v.turns,0..1);
            v.hover=true;
            v.hints[2].pinned=true;
            v.retire_addressed();
            assert!(v.hints[1].hidden);
            v.hover=false;
            v.retire_addressed();
            assert!(v.hints[1].hidden && !v.hints[2].hidden);
            v.hints[2].pinned=false;
            let mut run=super::hints::HintRun{invited:true,..Default::default()};
            let raw=r#"{"kind":"reply","text":"Streamed answer"}"#;
            run.preview(raw,&v.topics,&mut v.hints);
            let idx=v.hints.iter().position(|h|h.hint_id==run.preview[0]).unwrap();
            v.session.hint_run=Some(run);
            v.click(A::Pin(idx),w,cx);
            let mut run=v.session.hint_run.take().unwrap();
            run.publish(raw,&mut v.topics,&mut v.hints,0);
            assert_eq!(v.topics.memory["history"].as_array().unwrap().iter().filter(|h|h["text"]=="Streamed answer").count(),1);
            v.click(A::Pin(idx),w,cx);
            assert_eq!(v.hints[idx].remaining,v.hints[idx].lifetime);
});
 });
}
#[gpui_kit::test]
fn vocabulary_strip_adapts_adds_skips_and_undoes(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.sidebar = false;
            v.begin_session();
            v.session.initial_words = Some(
                super::actions::entries(&v.get("words", cx))
                    .iter()
                    .map(|w| super::settings::norm(w))
                    .collect(),
            );
            v.suggestions = [
                "Minuta",
                "GPUI",
                "Tokio",
                "Serde",
                "Whisper",
                "ExtraLongVocabularyCandidateWithNoSpaces",
                "Rust",
            ]
            .into_iter()
            .map(|s| serde_json::json!({"kind":"term","value":s}))
            .collect();
            v.prefs.term_mode = "ask".into();
            cx.notify();
        });
        w.render_frame(cx);
        let strip = w.find("term-strip").bounds();
        let visible = (0..7usize)
            .filter(|i| !w.find_all(("term-pill", *i)).is_empty())
            .count();
        assert!((2..=5).contains(&visible));
        let more = w.find("strip/Panel(Language)");
        assert_eq!(more.label(), Some(format!("1–{visible} of 7").as_str()));
        assert!(more.bounds().bottom() <= strip.bottom());
        w.click("next/TermPage(1)", cx);
        w.render_frame(cx);
        assert!(w.find_all(("term-pill", 0usize)).is_empty());
        assert_eq!(w.find_all(("term-pill", visible)).len(), 1);
        w.click("previous/TermPage(0)", cx);
        w.render_frame(cx);
        w.click("pill/Add(1)", cx);
        w.render_frame(cx);
        assert!(entity.read(cx).get("words", cx).contains("GPUI"));
        assert_eq!(entity.read(cx).vocabulary_count(cx).1, 1);
        assert_eq!(
            entity.read(cx).word_badge("GPUI"),
            Some("Added this session")
        );
        w.click("pill/Ignore(0)", cx);
        w.render_frame(cx);
        w.click("strip/Forget(0)", cx);
        w.render_frame(cx);
        assert!(!entity.read(cx).get("words", cx).contains("GPUI"));
        assert_eq!(entity.read(cx).pending_terms(cx)[0].1, "Tokio");
        assert_eq!(entity.read(cx).vocabulary_count(cx).1, 0);
        entity.update(cx, |v, cx| {
            v.ui.no_notes = true;
            v.ui.no_hints = true;
            cx.notify();
        });
        w.render_frame(cx);
        let visible = (2..7usize)
            .filter(|i| !w.find_all(("term-pill", *i)).is_empty())
            .count();
        let last = w.find(("term-pill", visible + 1)).bounds();
        let more = w.find("strip/Panel(Language)").bounds();
        assert!(
            last.right() <= more.left() && more.right() <= w.find("term-strip").bounds().right()
        );
        w.click("strip/Panel(Language)", cx);
        assert!(entity.read(cx).ui.visible(Page::Language));
    });
}
#[test]
fn suggestion_pages_cover_all_items_and_clamp_after_removal_or_resize() {
    use super::settings::term_page;
    assert_eq!(term_page(420., 6, 0), (0, 0..3));
    assert_eq!(term_page(420., 6, 1), (1, 3..6));
    assert_eq!(term_page(420., 3, 1), (0, 0..3));
    assert_eq!(term_page(800., 7, 3), (1, 5..7));
    assert_eq!(term_page(180., 7, 3), (3, 3..4));
    assert_eq!(term_page(180., 0, 3), (0, 0..0));
}

#[gpui_kit::test]
fn vocabulary_and_provider_models(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.suggestions = vec![
                serde_json::json!({"kind":"language","value":"ru","confident":true}),
                serde_json::json!({"kind":"term","value":"GPUI","confident":true}),
            ];
            v.learn(w, cx);
            assert_eq!(v.get("words", cx), "GPUI");
            assert_eq!(v.word_badge("GPUI"), Some("Added automatically"));
            assert!(!v.get("languages", cx).contains("ru"));
            v.click(A::Forget(0), w, cx);
            assert_eq!(v.word_badge("GPUI"), None);
            v.learn(w, cx);
            assert!(v.get("words", cx).is_empty());
            v.prefs.account = "personal".into();
            v.accounts = serde_json::json!({"personal":["","","configured"]});
            v.models.insert("claude-haiku-5".into(), "analysis");
            v.models.insert("gpt-10-mini".into(), "analysis");
            v.set("final_model", "saved", w, cx);
            v.suggest_models(w, cx);
            assert_eq!(v.get("ask_model", cx), "claude-haiku-5");
            assert_eq!(v.get("final_model", cx), "saved");
            v.ui.picker = "ask_model".into();
            v.set("model_search", "WHISPER", w, cx);
            v.click(A::CustomModel, w, cx);
            assert_eq!(v.get("ask_model", cx), "claude-haiku-5");
            v.set("model_search", "custom-1", w, cx);
            v.click(A::CustomModel, w, cx);
            assert_eq!(v.get("ask_model", cx), "custom-1");
        });
    });
}
#[gpui_kit::test]
fn theme_buttons_match_the_rail_and_switch_by_mouse_and_keyboard(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.sidebar = false;
            crate::i18n::set_ui_language("en");
            cx.notify();
        });
        w.render_frame(cx);
        let sun = w.find("Theme(true)");
        let moon = w.find("Theme(false)");
        let rail = w.find("rail/Panel(Topics)").bounds();
        assert_eq!(sun.label(), Some("Light theme"));
        assert_eq!(moon.label(), Some("Dark theme"));
        assert_eq!(sun.bounds().size, moon.bounds().size);
        assert_eq!(sun.bounds().size.width, rail.size.width);
        assert!(sun.bounds().size.height >= px(30.));
        assert!(sun.bounds().right() < moon.bounds().left());
        assert!(moon.bounds().right() < rail.left());

        w.click("Theme(true)", cx);
        w.render_frame(cx);
        assert_eq!(w.find("Theme(true)").checked(), Some(true));
        assert_eq!(w.find("Theme(false)").checked(), Some(false));
        // GPUI buttons leave keyboard focus where it was on a mouse click.
        w.blur(cx);
        for _ in 0..5 {
            w.focus_next(cx);
            w.render_frame(cx);
            if w.find("Theme(true)").focused() == Some(true) {
                break;
            }
        }
        assert_eq!(w.find("Theme(true)").focused(), Some(true));
        w.focus_next(cx);
        w.render_frame(cx);
        assert_eq!(w.find("Theme(false)").focused(), Some(true));
        w.press("enter", cx);
        w.render_frame(cx);
        assert_eq!(w.find("Theme(true)").checked(), Some(false));
        assert_eq!(w.find("Theme(false)").checked(), Some(true));
        assert_eq!(entity.read(cx).prefs.light, Some(false));
    });
}

#[gpui_kit::test]
fn clean_live_toolbar_in_both_languages(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    for width in [600., 760., 960., 1250.] {
        cx.simulate_window_resize(f.handle, size(px(width), px(720.)));
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.sidebar = false;
                v.begin_session();
                v.set("title", "Cloud review", w, cx);
                v.set("goal", "", w, cx);
                cx.notify();
            });
            for _ in 0..2 {
                w.render_frame(cx);
                let copy = w.find("CopyMeetingPath");
                assert_eq!(copy.label(), Some(super::t("Copy meeting path")));
                // It sits before the title in the bar above the recording controls.
                assert!(copy.bounds().bottom() <= w.find("energy-graph").bounds().top());
                assert!(copy.bounds().left() >= w.find("Sidebar").bounds().right());
                assert!(copy.bounds().right() < px(width / 3.));
                let title = w.find("toolbar-title");
                assert_eq!(title.label(), Some("Cloud review"));
                assert!(title.bounds().left() >= copy.bounds().right());
                assert!(title.bounds().size.width >= px(150.));
                assert!(title.bounds().right() <= w.find("Theme(true)").bounds().left());
                assert_eq!(w.find("Theme(true)").label(), Some(super::t("Light theme")));
                assert_eq!(w.find("Theme(false)").label(), Some(super::t("Dark theme")));
                assert!(
                    w.find("Theme(false)").bounds().right()
                        <= w.find("rail/HideTranscript").bounds().left()
                );
                for id in [
                    "toolbar/Panel(Ask)",
                    "toolbar/Toggle(Metrics)",
                    "toolbar/Panel(Audio)",
                    "toolbar/Panel(Prompts)",
                    "toolbar/Settings",
                ] {
                    assert!(w.find_all(id).is_empty());
                }
                w.click("CopyMeetingPath", cx);
                assert_eq!(
                    cx.read_from_clipboard().and_then(|v| v.text()),
                    Some(entity.read(cx).backend.root.join(ID).display().to_string())
                );
                assert_eq!(
                    entity.read(cx).ui.notice,
                    Some(super::t("Meeting path copied"))
                );
                entity.update(cx, |v, cx| v.click(A::Toggle(super::Flag::Ui), w, cx));
            }
        });
    }
}
#[gpui_kit::test]
fn copy_meeting_path_uses_the_open_recording(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        let expected = entity.read(cx).backend.root.join(ID);
        w.click("CopyMeetingPath", cx);
        w.render_frame(cx);
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some(expected.display().to_string())
        );
        assert_eq!(
            entity.read(cx).ui.notice,
            Some(super::t("Meeting path copied"))
        );
        assert!(w.find("Folder").bounds().right() <= w.find("CopyMeetingPath").bounds().left());
    });
}

#[gpui_kit::test]
fn saved_note_tabs_separate_the_summary_from_topic_cards(cx: &mut TestAppContext) {
    use super::Tab;
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.summary = "## Release plan\n\nReady for review.".into();
            v.topics.topics = serde_json::from_value(serde_json::json!([
                {"title":"Release date","status":"open","detail":"Confirm Friday."}
            ]))
            .unwrap();
            v.session.tab = Tab::Brief;
            v.select_saved_notes(cx);
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find_all("brief").len(), 1);
        assert!(w.find_all(("topic-title", 0usize)).is_empty());
        w.click("Tab(Details)", cx);
        w.render_frame(cx);
        assert_eq!(w.find_all("saved-details").len(), 1);
        assert!(w.find_all(("topic-title", 0usize)).is_empty());
        w.click("Tab(Topics)", cx);
        w.render_frame(cx);
        assert_eq!(w.find_all("saved-topics").len(), 1);
        assert_eq!(w.find_all(("topic-title", 0usize)).len(), 1);
        assert!(w.find_all("brief").is_empty());
        w.click("Tab(Brief)", cx);
        entity.update(cx, |v, cx| {
            v.summary.clear();
            v.select_saved_notes(cx);
            assert_eq!(v.session.tab, Tab::Topics);
        });
    });
}

#[gpui_kit::test]
fn notes_conflict_preserves_draft_and_allows_navigation_and_discard(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            let dir = v.backend.root.join(ID);
            v.click(A::Tab(super::Tab::Personal), w, cx);
            v.set("manual", "Local changes", w, cx);
            let mut disk = crate::store::read(&dir).unwrap();
            disk.manual = "Other window".into();
            crate::store::save(&dir, &disk).unwrap();
            v.click(A::Tab(super::Tab::Full), w, cx);
            assert_eq!(v.session.tab, super::Tab::Full);
            assert!(!v.can_close(cx));
            assert_eq!(v.session.tab, super::Tab::Personal);
            assert!(v.session.manual_save_failed);
            assert_eq!(v.get("manual", cx), "Local changes");
            v.click(A::RevertPersonal, w, cx);
            assert_eq!(v.get("manual", cx), "Other window");
            assert!(v.can_close(cx));
            assert_eq!(crate::store::read(&dir).unwrap().manual, "Other window");
        })
    });
}
#[gpui_kit::test]
fn post_meeting_personal_notes_autosave_and_flush_on_navigation(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    cx.simulate_window_resize(f.handle, size(px(1400.), px(840.)));
    f.run(cx, |entity, w, cx| {
        w.click("Tab(Personal)", cx);
        w.render_frame(cx);
        assert!(entity.read(cx).session.tab == super::Tab::Personal);
        assert_eq!(w.find_all("saved-manual").len(), 1);
    });
    cx.simulate_input(f.handle, "Follow up. ");
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            let dir = v.backend.root.join(ID);
            let note = v.get("manual", cx);
            assert!(note.contains("Follow up."), "{note}");
            assert!(v.session.manual_due.is_some());
            v.session.manual_due = Some(std::time::Instant::now());
            v.tick(w, cx);
            assert_eq!(crate::store::read(&dir).unwrap().manual, note);
            assert!(
                std::fs::read_to_string(dir.join("Minuta.md"))
                    .unwrap()
                    .contains("Follow up.")
            );
            v.set("manual", "Review tomorrow\nŁódź", w, cx);
            v.click(A::Tab(super::Tab::Full), w, cx);
            assert_eq!(
                crate::store::read(&dir).unwrap().manual,
                "Review tomorrow\nŁódź"
            );
            v.click(A::Open(ID.into()), w, cx);
        })
    });
    f.settle(cx);
    f.run(cx, |entity, _, cx| {
        let v = entity.read(cx);
        assert_eq!(v.get("manual", cx), "Review tomorrow\nŁódź");
        assert_eq!(
            v.session.saved_manual.as_deref(),
            Some("Review tomorrow\nŁódź")
        );
    });
}

#[gpui_kit::test]
fn archived_transcript_scrollbar_moves_and_exposes_audio_retry(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            let lines = (0..150)
                .map(|i| format!("[{:02}:{:02}] Ada · Example {i}", i / 60, i % 60))
                .collect::<Vec<_>>()
                .join("\n");
            v.captions(lines, cx);
            v.saved_transcript();
            v.click(A::Tab(super::Tab::Full), w, cx);
        });
        w.render_frame(cx);
        let list = entity.read(cx).list.clone();
        let max = list.max_offset_for_scrollbar();
        assert!(max.y > px(1000.));
        list.scrollbar_drag_started();
        list.set_offset_from_scrollbar(gpui_kit::point(px(0.), -max.y));
        list.scrollbar_drag_ended();
        w.render_frame(cx);
        assert!(list.scroll_px_offset_for_scrollbar().y.abs() > px(500.));
        list.scroll_to_reveal_item(12);
        w.render_frame(cx);
        w.click(("speaker", 12usize), cx);
        w.render_frame(cx);
        assert_eq!(entity.read(cx).editing, Some(12));
        assert!(entity.read(cx).ui.modal.is_none());
        assert!(w.find_all("RetryAudio").is_empty());
        w.click("TurnActions(true)", cx);
        w.render_frame(cx);
        assert_eq!(w.find_all("RetryAudio").len(), 1);
        assert_eq!(w.find_all("RetryAstra").len(), 1);
        w.press("escape", cx);
        assert!(entity.read(cx).session.turn_menu.is_none());
    });
}

#[gpui_kit::test]
fn saved_tabs_defer_inspection_and_reset_review(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    // Exercise every tab directly, including those in the overflow menu on small windows.
    cx.simulate_window_resize(f.handle, size(px(1200.), px(800.)));
    f.run(cx, |entity, w, cx| {
        w.click("Tab(Full)", cx);
        assert!(entity.read(cx).session.tab == super::Tab::Full);
        w.click("Tab(Questions)", cx);
        assert!(entity.read(cx).session.tab == super::Tab::Questions);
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
            v.streams
                .insert("final", super::Reply::new(std::sync::mpsc::channel().1));
            v.session.finishing = true;
        });
        w.render_frame(cx);
        w.click("Tab(Quality)", cx);
        entity.update(cx, |v, cx| {
            assert!(v.session.inspect_pending && v.busy.is_none());
            v.streams.clear();
            v.session.finishing = false;
            v.inspect_if_ready(w, cx);
        });
        assert!(entity.read(cx).session.tab == super::Tab::Quality);
        assert!(entity.read(cx).ui.modal.is_none());
    });
    f.settle(cx);
    f.run(cx, |entity, w, cx| {
        w.render_frame(cx);
        assert!(entity.read(cx).review.is_object());
        assert_eq!(w.find_all("quality-tab").len(), 1);
        w.click("Tab(History)", cx);
        w.render_frame(cx);
        assert!(entity.read(cx).session.tab == super::Tab::History);
        assert!(entity.read(cx).ui.modal.is_none());
        assert_eq!(w.find_all("history-tab").len(), 1);
        assert!(w.find_all("quality-tab").is_empty());
        w.click("Tab(Brief)", cx);
        assert!(entity.read(cx).session.tab == super::Tab::Brief);
        entity.update(cx, |v, cx| {
            v.session.quality_filter = "teams".into();
            v.session
                .comparison
                .gaps
                .push((0, "Ada".into(), "Example".into()));
            v.click(A::Tab(super::Tab::Quality), w, cx);
            assert!(v.session.comparison.gaps.is_empty() && v.session.quality_filter.is_empty());
        });
    });
}
#[gpui_kit::test]
fn processing_and_close_warnings(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            assert!(!v.can_close(cx));
            assert!(v.close_warning().unwrap().starts_with("Stop recording"));
            v.session.stopping = true;
            v.busy = Some("Saving…");
            assert!(v.close_warning().unwrap().contains("processing"));
            assert!(v.phase().unwrap().contains("saving audio"));
            v.session.stopping = false;
            v.recording = false;
            v.busy = None;
            v.streams
                .insert("final", super::Reply::new(std::sync::mpsc::channel().1));
            v.session.finishing = true;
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
        w.click("Dismiss", cx);
        w.render_frame(cx);
        assert!(w.find_all("meeting-notice").is_empty());
        assert_eq!(w.find_all("processing-status").len(), 1);
        entity.update(cx, |v, cx| {
            assert!(!v.can_close(cx));
            v.streams.clear();
            v.session.finishing = false;
            v.update_activity(std::time::Instant::now(), cx);
            assert!(v.close_warning().is_none());
        });
        w.render_frame(cx);
        assert!(w.find_all("processing-status").is_empty());
        assert!(w.find_all("meeting-notice").is_empty());
    });
}
#[gpui_kit::test]
fn live_notes_keep_manual_text_and_track_reviewed_topics(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let note = "Plan środy\nŁódź i Gdańsk\nAdres biura";
    let line = "Łódź i Gdańsk";
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.select_panel(Page::Topics, w, cx);
            v.recording = true;
            v.sidebar = false;
            v.prefs.analysis = false;
            v.begin_session();
            v.set("manual", note, w, cx);
            let start = note.find(line).unwrap();
            v.areas["manual"].update(cx, |editor, cx| {
                editor.set_selections(vec![(start..start + line.len(), false)], cx);
            });
        });
        w.render_frame(cx);
        assert!(w.find_all("rail/Panel(Topics)").is_empty());
        assert_eq!(w.find_all("Goal").len(), 1);
        assert!(w.find_all("Summary").is_empty());
        w.click("ToggleNotes(Goal)", cx);
        w.render_frame(cx);
        w.click("TrackNote", cx);
        w.render_frame(cx);
        entity.update(cx, |v, cx| {
            assert_eq!(v.get("topic", cx), line);
            assert!(v.topics.topics.is_empty());
            v.set("topic", "Uzgodnić trasę", w, cx);
        });
        w.click("Topic", cx);
        w.render_frame(cx);
        entity.update(cx, |v, cx| {
            assert_eq!(v.topics.topics[0].title, "Uzgodnić trasę");
            assert_eq!(v.get("manual", cx), note);
            assert_eq!(
                crate::store::topics(&v.backend.root.join(ID))
                    .unwrap()
                    .topics
                    .len(),
                1
            );
            let cursor = note.find("Gdańsk").unwrap();
            v.areas["manual"].update(cx, |editor, cx| {
                editor.set_selections(vec![(cursor..cursor, false)], cx);
            });
            v.click(A::TrackNote, w, cx);
            assert!(v.get("topic", cx).is_empty());
            assert!(!v.ui.add_topic);
            v.prefs.analysis = true;
            v.ui.no_hints = true;
            v.summary = "## Plan\n- Uzgodnić trasę\n- Kolejne kroki".into();
            v.session.selected = None;
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all("TrackHighlight(1)").is_empty());
        w.click("TrackHighlight(2)", cx);
        w.render_frame(cx);
        entity.update(cx, |v, cx| {
            assert_eq!(v.get("topic", cx), "Kolejne kroki");
            v.summary = "- Updated automatically".into();
            v.click(A::TrackHighlight(0), w, cx);
            assert_eq!(v.get("topic", cx), "Kolejne kroki");
            v.click(A::Topic, w, cx);
            assert_eq!(v.topics.topics[1].title, "Kolejne kroki");
            v.click(A::Later(1), w, cx);
            v.click(A::ToggleNotes(super::NotesSection::Topics), w, cx);
            v.click(A::HideNotes, w, cx);
            v.reveal_topic(1, w);
            assert!(v.session.expanded_covered.is_none());
            assert!(!v.ui.docked());
        });
        w.render_frame(cx);
        assert_eq!(w.find_all(("topic-detail", 1usize)).len(), 1);
        w.click("rail/HideNotes", cx);
        w.render_frame(cx);
        assert!(w.find_all("manual-editor").is_empty());
        w.click("rail/HideNotes", cx);
        w.render_frame(cx);
        assert_eq!(entity.read(cx).get("manual", cx), note);
        assert_eq!(entity.read(cx).summary, "- Updated automatically");
    });
}

#[gpui_kit::test]
fn hint_reveals_offscreen_evidence_in_the_shared_notes_panel(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.prefs.analysis = true;
            v.sidebar = false;
            v.begin_session();
            v.ui.no_notes = true;
            v.prefs.automatic = false;
            v.topics.topics = (0..20)
                .map(|i| {
                    let raw = serde_json::json!({
                        "title":format!("Follow up {i}"),"id":format!("item-{i}"),
                        "status":"open","detail":"Check schedule"
                    });
                    serde_json::from_value(raw).unwrap()
                })
                .collect();
            let mut hint = sample_hint("When does it start?");
            hint.topic = "item-19".into();
            v.hints = vec![hint];
            cx.notify();
        });
        w.render_frame(cx);
        w.click(("idea", 0usize), cx);
        for _ in 0..2 {
            w.simulate_next_frame(cx);
            w.render_frame(cx);
        }
        let card = w.find(("topic-title", 19usize)).bounds();
        let body = w.find("notes-body").bounds();
        assert!(
            card.top() >= body.top() && card.bottom() <= body.bottom(),
            "{card:?} in {body:?}"
        );
        assert_eq!(entity.read(cx).session.selected, Some(19));
        assert!(!entity.read(cx).ui.docked());
    });
}

#[gpui_kit::test]
fn drafts_and_open_topic_titles_wrap_without_hiding_details(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.sidebar = false;
            v.prefs.analysis = false;
            v.begin_session();
            let long = concat!(
                "The opening date of the library and the schedule of ",
                "upcoming events for local schools and families"
            );
            v.meter =
                serde_json::json!({"preview":format!("Ja · A comment\nRozmówcy · {long} {long}")});
            v.captions("[00:02] Ja · Test".into(), cx);
            let topic = serde_json::json!({
                "title":long, "status":"open", "id":"a", "detail":"When does the library open?"
            });
            v.topics.topics = vec![serde_json::from_value(topic).unwrap()];
            cx.notify();
        });
        w.render_frame(cx);
        let draft = w.find(("draft", 1usize)).bounds();
        let words = w.find(("draft-text", 1usize)).bounds();
        assert!(words.size.height > px(22.) && words.right() <= draft.right());
        let view = entity.read(cx);
        assert!(
            draft.size.width
                <= view
                    .list
                    .bounds_for_item(view.lines.len())
                    .unwrap()
                    .size
                    .width
        );
        let title = w.find(("topic-title", 0usize)).bounds();
        assert!(title.size.height > px(23.));
        assert!(title.right() <= w.find(("topic-card", 0usize)).bounds().right());
        assert!(title.bottom() <= w.find("Cover(0)").bounds().top());
        assert!(w.find_all("Bring(0)").is_empty());
        assert_eq!(w.find_all(("topic-detail", 0usize)).len(), 1);
    });
}

#[gpui_kit::test]
fn topic_disclosures_keep_wrapped_peers_separate_across_filters(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 760., 1500.);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.sidebar = false;
            v.prefs.analysis = false;
            v.begin_session();
            v.click(A::ToggleNotes(super::NotesSection::Personal), w, cx);
            v.topics.topics = (0..4)
                .map(|i| {
                    serde_json::from_value(serde_json::json!({
                        "id":format!("plan-{i}"), "status":"open", "detail":"Review on Monday",
                        "title":format!("Weekend opening hours at library branch {i}")
                    }))
                    .unwrap()
                })
                .collect();
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find("ToggleNotes(Personal)").expanded(), Some(false));
        let section = w.find("ToggleNotes(Topics)");
        assert_eq!(section.expanded(), Some(true));
        assert_eq!(section.label(), Some("Collapse Topics section · 4"));
        let left = section.bounds().left();
        assert_eq!(left, w.find("ToggleNotes(Personal)").bounds().left());
        assert!(w.find("FilterTopics(0)").bounds().left() >= left + px(18.));
        w.click(("topic-title", 1usize), cx);
        w.click("ToggleSubject(2)", cx);
        w.click("FilterTopics(1)", cx);
        w.render_frame(cx);
        for i in 0..4usize {
            let open = i == 0 || i == 3;
            let toggle = w.find(format!("ToggleSubject({i})"));
            let button = toggle.bounds();
            let title = w.find(("topic-title", i)).bounds();
            let card = w.find(("topic-card", i)).bounds();
            assert!(button.left() >= left + px(18.));
            let action = if open { "Collapse" } else { "Expand" };
            let label = format!("{action} topic · Weekend opening hours at library branch {i}");
            assert_eq!(toggle.label(), Some(label.as_str()));
            assert_eq!(toggle.expanded(), Some(open));
            assert_eq!(w.try_find(("topic-detail", i)).is_some(), open);
            assert_eq!(w.try_find(("topic-actions", i)).is_some(), open);
            assert!(title.size.height > px(22.) && title.bottom() <= button.bottom());
            assert!(button.top() > card.top() && button.right() <= card.right());
            if i > 0 {
                assert!(w.find(("topic-card", i - 1)).bounds().bottom() < card.top());
            }
        }
        w.click("ToggleNotes(Topics)", cx);
        w.render_frame(cx);
        assert_eq!(
            w.find("ToggleNotes(Topics)").label(),
            Some("Expand Topics section · 4")
        );
        assert!(w.try_find("FilterTopics(0)").is_none());
        assert!(w.try_find("ToggleSubject(0)").is_none());
        w.click("ToggleNotes(Topics)", cx);
        w.render_frame(cx);
        assert_eq!(w.find("ToggleSubject(2)").expanded(), Some(false));
        w.click("ToggleSubject(2)", cx);
        w.render_frame(cx);
        assert_eq!(w.find("ToggleSubject(2)").expanded(), Some(true));
        assert_eq!(w.find("ToggleSubject(1)").expanded(), Some(false));
        entity.update(cx, |v, cx| {
            for topic in &mut v.topics.topics {
                topic.status = crate::store::TopicStatus::Covered;
            }
            cx.notify();
        });
        w.render_frame(cx);
        w.click("FilterTopics(2)", cx);
        w.click("ToggleCovered(3)", cx);
        w.render_frame(cx);
        for i in 0..4usize {
            let toggle = w.find(format!("ToggleCovered({i})"));
            assert!(toggle.bounds().left() >= left + px(18.));
            let title = w.find(("topic-title", i)).bounds();
            assert_eq!(toggle.expanded(), Some(i == 3));
            assert_eq!(w.try_find(("topic-detail", i)).is_some(), i == 3);
            assert!(title.size.height > px(22.) && title.bottom() <= toggle.bounds().bottom());
        }
        w.click("ToggleCovered(1)", cx);
        w.render_frame(cx);
        assert_eq!(w.find("ToggleCovered(1)").expanded(), Some(true));
        assert_eq!(w.find("ToggleCovered(3)").expanded(), Some(false));
    });
}

#[gpui_kit::test]
fn active_topics_share_one_labeled_footer_and_stay_expanded(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    cx.simulate_window_resize(f.handle, size(px(1260.), px(1500.)));
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.sidebar = false;
            v.prefs.analysis = true;
            v.begin_session();
            v.ui.no_hints = true;
            v.click(A::ToggleNotes(super::NotesSection::Personal), w, cx);
            v.captions("[00:01] Ja · Release\n[00:02] Ada · Friday".into(), cx);
            let topics = serde_json::json!({"topics":[
                {"title":"Release","id":"a","status":"open","detail":"Confirm date",
                 "evidence":{"turn_id":1,"quote":"Release","speaker":"Ja"},
                 "related":[{"kind":"observation","turn_id":2,"text":"Proposed date","quote":"Friday"}]},
                {"title":"Budget","id":"b","status":"open","detail":"Pending cost"},
                {"title":"Planning","id":"c","status":"deferred","detail":"Next week"},
                {"title":"Review","id":"d","status":"covered","detail":"Done"}
            ]});
            v.topics = serde_json::from_value(topics).unwrap();
            cx.notify();
        });
        w.render_frame(cx);
        for n in 0..3usize {
            assert_eq!(w.find_all(("topic-detail",n)).len(),1);
            assert_eq!(w.find_all(("topic-actions",n)).len(),1);
        }
        assert_eq!(w.find("ToggleCovered(3)").expanded(),Some(false));
        assert!(w.find_all(("topic-detail",3usize)).is_empty());
        let bar=w.find(("topic-actions",0usize)).bounds();
        assert!(bar.top()>=w.find(("topic-detail",0usize)).bounds().bottom());
        for (id,label) in [
            ("Cover(0)", "Mark covered"),
            ("Later(0)", "Defer"),
            ("Bring(0)", "Get hint"),
            ("DeleteTopic(0)", "Remove topic"),
        ]{
            assert_eq!(w.find_all(id).len(),1);
            let button=w.find(id);
            assert_eq!(button.label(),Some(label));
            let bounds=button.bounds();
            assert!(
                bounds.top() >= bar.top() && bounds.bottom() <= bar.bottom()
                    && bounds.left() >= bar.left() && bounds.right() <= bar.right(),
                "{id} {bounds:?} in {bar:?}"
            );
        }
        assert!(w.find_all("topic-0/proof-1/TurnEvidence(1)").is_empty());
        assert!(w.find("TopicHistory(0)").bounds().left() >= w.find("ToggleSubject(0)").bounds().left() + px(20.));
        w.click("TopicHistory(0)",cx);
        w.render_frame(cx);
        let bar=w.find(("topic-actions",0usize)).bounds();
        for (id,label) in [
            ("topic-0/proof-1/TurnEvidence(1)","Show in transcript 00:01"),
            ("topic-0/fact-0/TurnEvidence(2)","Show in transcript 00:02"),
        ] {
            let button=w.find(id);
            assert_eq!(button.label(),Some(label));
            assert!(button.bounds().bottom()<=bar.top());
            w.click(id,cx);
            w.render_frame(cx);
        }
        w.click("Later(0)",cx);
        w.render_frame(cx);
        assert!(w.find_all("Later(0)").is_empty());
        assert_eq!(w.find("Reopen(0)").label(),Some("Reopen"));
        assert_eq!(w.find_all(("topic-detail",1usize)).len(),1);
        assert_eq!(w.find_all("ToggleCovered(3)").len(),1);
        w.click("ToggleCovered(3)",cx);
        w.render_frame(cx);
        assert_eq!(w.find("ToggleCovered(3)").expanded(),Some(true));
        assert_eq!(w.find_all(("topic-detail",3usize)).len(),1);
        assert!(w.find_all("Cover(3)").is_empty());
        assert_eq!(w.find_all("Reopen(3)").len(),1);
        entity.update(cx,|v,cx|{
            v.click(A::Reopen(3),w,cx);

        });
        w.render_frame(cx);
        assert_eq!(w.find_all(("topic-detail",3usize)).len(),1);
    });
}

#[gpui_kit::test]
fn live_speaker_is_visible_before_final_text_and_clears_on_pause(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.sidebar = false;
            v.meter =
                serde_json::json!({"voices":"ready","currentVoice":"Speaker 1 (?)","voiceCount":1});
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find("current-voice").label(), Some("Speaker 1 (?)"));
        entity.update(cx, |v, cx| {
            v.meter["currentVoice"] = serde_json::json!("Speaker 2 (?)");
            v.meter["preview"] = serde_json::json!("Speaker 2 (?) · More");
            v.captions("[00:01] Rozmówcy · A. B.".into(), cx);
            v.session.mixed_voices =
                std::rc::Rc::new([(v.turns[0].turn_id, "Speakers 1 + 2 (?)".into())].into());
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find("current-voice").label(), Some("Speaker 2 (?)"));
        assert_eq!(w.find(("draft", 0usize)).label(), Some("Speaker 2 (?)"));
        assert_eq!(
            w.find(("speaker", 0usize)).label(),
            Some("Speakers 1 + 2 (?)")
        );
        entity.update(cx, |v, cx| {
            v.paused = true;
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all("current-voice").is_empty());
    });
}

#[gpui_kit::test]
fn live_caption_height_and_stable_timers(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.sidebar = false;
            v.prefs.analysis = true;
            v.meter = serde_json::json!({"preview":"Others · Next question?","ms":45000});
            v.captions("[00:02] Ja · Test".into(), cx);
            v.prefs.automatic = false;
            v.prefs.auto_notes = false;
            v.hints = vec![sample_hint("Plan"), sample_hint("Reply")];
            v.hints[0].pinned = true;
            v.hints[1].hidden = true;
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
        assert_eq!(w.find_all("hints-timer").len(), 1);
        assert_eq!(w.find_all(("hint-pause", 0usize)).len(), 1);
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
        assert!(w.find_all("notes-timer").is_empty());
        let paused_hint = w.find("hints-timer").bounds();
        let track = w.find(("hint-track", 1usize)).bounds();
        w.hover("Pause", cx);
        w.render_frame(cx);
        assert!(w.find_all("hints-paused").is_empty());
        assert_eq!(w.find("hints-timer").bounds(), paused_hint);
        assert_eq!(w.find(("hint-track", 1usize)).bounds(), track);
        let layout = |w: &gpui_kit::Window| {
            ["hints-timer", "Hint", "live-notes-title", "hint-list"].map(|id| w.find(id).bounds())
        };
        let idle = layout(w);
        for seconds in [1, 12, 123] {
            let mode = "memory";
            entity.update(cx, |v, cx| {
                v.streams.clear();
                let mut reply = super::Reply::new(std::sync::mpsc::channel().1);
                reply.started -= std::time::Duration::from_secs(seconds);
                v.streams.insert(mode, reply);
                v.ui.work_seconds = seconds;
                cx.notify();
            });
            w.render_frame(cx);
            assert_eq!(w.find_all("analysis-spinner").len(), 1);
            assert!(w.find_all("notes-timer").is_empty());
            assert_eq!(
                w.find("hints-timer").label(),
                Some(format!("{seconds} s").as_str())
            );
            assert_eq!(layout(w), idle);
        }
        entity.update(cx, |v, cx| {
            v.streams.clear();
            v.ui.work_seconds = 0;
            v.automate(second, w, cx);
            assert_eq!(v.hints[1].remaining.as_secs(), 29);
            v.paused = true;
        });
        w.render_frame(cx);
        assert_eq!(w.find_all(("hint-pause", 1usize)).len(), 1);
    });
}
#[gpui_kit::test]
fn meeting_session_steering_is_private_replaceable_and_clearable(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.prefs.analysis = true;
            v.begin_session();
            v.click(A::Panel(Page::Ask), w, cx);
            v.set("question", "Focus on dates", w, cx);
        });
        w.render_frame(cx);
        w.click("Steer", cx);
        entity.update(cx, |v, cx| {
            assert_eq!(v.session.direction, "Focus on dates");
            assert!(v.get("question", cx).is_empty());
            assert_eq!(v.get("manual", cx), "Draft");
            assert!(v.questions.is_empty());
            assert!(v.streams.contains_key("memory"));
            v.set("question", "Look for decisions", w, cx);
        });
        w.render_frame(cx);
        w.click("Steer", cx);
        assert_eq!(entity.read(cx).session.direction, "Look for decisions");
        w.render_frame(cx);
        w.click("ClearDirection", cx);
        assert!(entity.read(cx).session.direction.is_empty());
        entity.update(cx, |v, _| {
            v.session.direction = "Old meeting".into();
            v.begin_session();
            assert!(v.session.direction.is_empty());
        });
    });
}

#[gpui_kit::test]
fn disabling_private_context_clears_the_pending_analysis(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.begin_session();
            v.prefs.use_qa = true;
            v.session.socket_account = "previous".into();
            v.session.qa_due = Some(0);
            v.click(A::Toggle(super::actions::Flag::UseQa), w, cx);
            assert!(!v.prefs.use_qa);
            assert!(v.session.qa_due.is_none());
            assert!(v.session.socket_account.is_empty());
        });
    });
}

#[gpui_kit::test]
fn topic_editor_cancels_restores_and_adds_once(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.begin_session();
            v.ui.no_hints = true;
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all("TrackNote").is_empty());
        for exit in ["CancelTopic", "x/CancelTopic", "escape"] {
            w.click("AddToggle", cx);
            for _ in 0..2 {
                w.simulate_next_frame(cx);
                w.render_frame(cx);
            }
            assert!(w.find_all("AddToggle").is_empty());
            entity.update(cx, |v, cx| v.set("topic", "Energy consumption", w, cx));
            w.render_frame(cx);
            let panel = w.find("notes-body").bounds();
            let button = w.find("CancelTopic").bounds();
            assert!(
                button.top() >= panel.top() && button.bottom() <= panel.bottom(),
                "{button:?} in {panel:?}"
            );
            if exit == "escape" {
                w.press("escape", cx)
            } else {
                w.click(exit, cx)
            }
            w.render_frame(cx);
            let v = entity.read(cx);
            assert!(!v.ui.add_topic);
            assert!(v.topics.topics.is_empty());
            assert_eq!(v.ui.topic_draft, "Energy consumption");
        }
        w.click("AddToggle", cx);
        w.render_frame(cx);
        w.press("escape", cx);
        w.render_frame(cx);
        assert_eq!(entity.read(cx).ui.topic_draft, "Energy consumption");
        w.click("RestoreTopic", cx);
        w.render_frame(cx);
        assert_eq!(entity.read(cx).get("topic", cx), "Energy consumption");
        w.press("enter", cx);
        w.render_frame(cx);
        assert_eq!(entity.read(cx).topics.topics.len(), 1);
        assert!(w.find_all("RestoreTopic").is_empty());
        entity.update(cx, |v, cx| {
            for close in [A::Cover(0), A::Later(0)] {
                v.click(close, w, cx);
                v.click(A::AddToggle, w, cx);
                v.set("topic", "Energy consumption", w, cx);
                v.click(A::Topic, w, cx);
                assert_eq!(v.topics.topics.len(), 1);
                assert!(super::conversation::open(&v.topics.topics[0]));
            }
        });
    });
}

#[gpui_kit::test]
fn summarized_issues_expand_without_opening_history(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    cx.simulate_window_resize(f.handle, size(px(1400.), px(1280.)));
    f.run(cx,|entity,w,cx|{
        entity.update(cx,|v,cx| {
            v.recording=true;v.begin_session();v.ui.no_hints=true;
            v.topics=serde_json::from_value(serde_json::json!({"topics":[{
                "title":"Editor","summary":"Two controls failed testing.","id":"editor","status":"open","related":[
                    {"turn_id":1,"kind":"issue","text":"Close failed","quote":"Close","owner":"Anna","deadline":"Friday"},
                    {"turn_id":2,"kind":"issue","text":"Save failed","quote":"Save"}
                ]
            }]})).unwrap();
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all("topic-fact-0-0").is_empty());
        assert!(w.find_all("topic-meta-0-0").is_empty());
        w.click("TopicIssues(0)",cx);
        w.render_frame(cx);
        assert_eq!(w.find_all("topic-fact-0-0").len(),1);
        assert_eq!(w.find_all("topic-fact-0-1").len(),1);
        assert_eq!(w.find_all("topic-meta-0-0").len(),1);
        assert!(entity.read(cx).session.topic_history.is_empty());
    });
}

#[gpui_kit::test]
fn topic_without_summary_keeps_observations_visible(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx,|entity,w,cx|{
        entity.update(cx,|v,cx| {
            v.recording=true;v.begin_session();v.ui.no_hints=true;
            v.topics=serde_json::from_value(serde_json::json!({"topics":[{
                "title":"Review","id":"a","status":"open","related":[
                    {"turn_id":1,"kind":"observation","text":"Started","quote":"Started"},
                    {"turn_id":2,"kind":"observation","text":"Pending review","quote":"Pending review"}
                ]
            }]})).unwrap();
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find_all("topic-fact-0-0").len(),1);
        assert_eq!(w.find_all("topic-fact-0-1").len(),1);
    });
}

#[gpui_kit::test]
fn timeline_citations_render_addressed_hint_excerpts_and_jump_to_the_source(
    cx: &mut TestAppContext,
) {
    use crate::store::TranscriptTurn;
    use serde_json::json;
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 960.);
    f.run(cx, |entity, w, cx| {
        let resolution = json!({"turn_id":7,"quote":"Ship Fridy"});
        entity.update(cx, |v, _| {
            v.recording = true;
            v.begin_session();
            v.sidebar = false;
            v.prefs.analysis = true;
            v.ui.no_hints = true;
            v.ui.no_transcript = true;
            v.topics = serde_json::from_value(json!({
                "topics":[{"title":"Release","id":"plan","status":"open"}],
                "memory":{"history":[{"id":"plan","kind":"ask","text":"When?",
                    "state":"addressed","resolution":resolution}]}
            }))
            .unwrap();
            v.session.topic_history.insert("plan".into());
        });
        let original = TranscriptTurn::new(7, "Plan: Ship Fridy after lunch.");
        let correct = |row| {
            super::conversation::corrections(&json!({"corrections":[
                {"turn_id":7,"heard":"Fridy","likely":"Friday","reason":"Spelling","confidence":0.99},
                {"turn_id":7,"heard":"Jon","likely":"John","reason":"Name","confidence":0.99}
            ]}), &[row]).pop().unwrap()
        };
        let corrected = correct(original.clone());
        let before_batch = TranscriptTurn::new(7, "Ship Fridy after lunch with Jon");
        let batch = correct(before_batch.clone());
        assert_eq!(batch.visible(), "Ship Friday after lunch with John");
        let dir = tempfile::tempdir().unwrap();
        crate::store::save_turns(dir.path(), std::slice::from_ref(&batch)).unwrap();
        let saved = crate::store::load_turns(dir.path(), batch.visible()).unwrap().pop().unwrap();
        assert_eq!(saved.memory_edits.len(), 2);
        let repeated = correct(TranscriptTurn::new(7, "Ship Friday. Ship Fridy."));
        let mut manual = batch.clone();
        manual.edit_wording("Ship Fridy with the new plan.".into());
        for (row, expected) in [
            (original.clone(), "Ship Fridy"),
            (corrected, "Ship Friday"),
            (original, "Ship Fridy"), // Undo
            (repeated, "Ship Fridy"),
            (manual, "Ship Fridy"),
            (batch, "Ship Friday"),
            (before_batch, "Ship Fridy"), // Undo the whole batch
            (saved, "Ship Friday"),
        ] {
            entity.update(cx, |v, cx| {
                v.update_captions(format!("[00:07] Ada · {}", row.visible()), vec![row], cx);
                cx.notify();
            });
            w.render_frame(cx);
            assert_eq!(w.find(("resolution-quote", 0usize)).label(), Some(expected));
            assert_eq!(
                entity.read(cx).topics.memory["history"][0]["resolution"],
                resolution
            );
        }
        let jump = "resolution-0/TurnEvidence(7)";
        assert_eq!(w.find(jump).label(), Some("Ada · 00:07"));
        assert!(w.find_all(("caption-body", 0usize)).is_empty());
        w.click(jump, cx);
        w.render_frame(cx);
        assert_eq!(w.find_all(("caption-body", 0usize)).len(), 1);
        // A manual replacement of the evidence reopens the hint as before.
        entity.update(cx, |v, cx| {
            let mut row = v.turns[0].clone();
            row.edit_wording("Ship Monday.".into());
            v.update_captions("[00:07] Ada · Ship Monday.".into(), vec![row], cx);
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all(("resolution-quote", 0usize)).is_empty());
        assert_eq!(
            entity.read(cx).topics.memory["history"][0]["state"],
            "unaddressed"
        );
    });
}

#[test]
fn timeline_citations_project_only_complete_verified_edits_from_a_batch() {
    use super::citations::Citations;
    use crate::store::{Resegmentation, TranscriptTurn};
    use serde_json::json;
    let edit = |heard, likely| json!({"turn_id":7,"heard":heard,"likely":likely,"reason":"Spelling","confidence":0.99});
    let mut row = super::conversation::corrections(
        &json!({"corrections":[edit("Jon","John"),edit("Piąt","Piątek"),edit("Łuk","Łukasz")]}),
        &[TranscriptTurn::new(7, "Łuk: Piąt with Jon")],
    )
    .pop()
    .unwrap();
    let excerpt = |row: &TranscriptTurn, quote: &str| {
        Citations::new(std::slice::from_ref(row))
            .resolution(&json!({"turn_id":7,"quote":quote}))
            .unwrap()
            .0
    };
    assert_eq!(excerpt(&row, "Piąt with Jon"), "Piątek with John");
    assert_eq!(excerpt(&row, "with Jon"), "with John");
    assert_eq!(excerpt(&row, "Piąt with Jo"), "Piąt with Jo");
    assert_eq!(excerpt(&row, "iąt with Jon"), "iąt with Jon");

    // A cut moves the corrected excerpt into the preceding caption.
    let mut rows = [TranscriptTurn::new(6, "Plan"), row.clone()];
    for (r, text) in rows.iter_mut().zip(["Plan Łukasz: Piątek", "with John"]) {
        r.resegment = Some(Resegmentation {
            group: vec![6, 7],
            text: text.into(),
        });
    }
    let evidence = json!({"turn_id":7,"quote":"Łuk: Piąt"});
    assert_eq!(
        Citations::new(&rows).resolution(&evidence),
        Some(("Łukasz: Piątek".into(), Some(0)))
    );

    // A stale edit outside the excerpt invalidates the batch.
    row.memory_edits[0].likely = "Leon".into();
    assert_eq!(excerpt(&row, "with Jon"), "with Jon");
    row.memory_edits.clear();
    assert_eq!(excerpt(&row, "with Jon"), "with Jon");
}

#[gpui_kit::test]
fn details_recording_ranges_jump_inside_a_join(cx: &mut TestAppContext) {
    use crate::store::{Resegmentation, TranscriptTurn, TurnSpan};
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 960.);
    f.run(cx, |entity, w, cx| {
        let last = TurnSpan {
            start: 20_100,
            end: 25_700,
            source: 1,
        };
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.begin_session();
            v.sidebar = false;
            v.prefs.analysis = true;
            v.ui.no_hints = true;
            let mut rows = TranscriptTurn::legacy("Plan.\nPomiar.");
            rows[0].span = Some(TurnSpan {
                start: 0,
                end: 19_900,
                source: 1,
            });
            rows[1].span = Some(last);
            for (row, text) in rows.iter_mut().zip(["Plan. Pomiar.", ""]) {
                row.resegment = Some(Resegmentation {
                    group: vec![1, 2],
                    text: text.into(),
                });
            }
            v.update_captions(
                "[00:00] Ada · Plan. Pomiar.\n[00:20] Ada · ".into(),
                rows,
                cx,
            );
            v.topics = serde_json::from_value(serde_json::json!({"topics":[{
                "title":"Plan","id":"plan","status":"open",
                "timeline":[{"turn_id":1,"quote":"Plan."},{"turn_id":1,"quote":"Pomiar."}]
            }]}))
            .unwrap();
            v.session.topic_history.insert("plan".into());
            cx.notify();
        });
        w.render_frame(cx);
        let action = format!("topic-0/proof-2/{:?}", A::TimedEvidence(1, last));
        assert_eq!(
            w.find(action.clone()).label(),
            Some("Show in transcript 00:20–00:26")
        );
        w.click(action, cx);
        w.render_frame(cx);
        assert_eq!(entity.read(cx).session.cited_span, Some((1, last)));
        assert_eq!(w.find(("caption-time", 0usize)).label(), Some("00:00"));
        assert!(w.find_all(("caption-body", 1usize)).is_empty());
        entity.update(cx, |v, cx| v.click(A::Evidence(0), w, cx));
        assert_eq!(entity.read(cx).session.cited_span, None);
    });
}

#[gpui_kit::test]
fn timeline_citations_split_one_source_and_combine_visible_history(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 960.);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.begin_session();
            v.sidebar = false;
            v.prefs.analysis = true;
            v.ui.no_hints = true;
            let mut rows = vec![
                crate::store::TranscriptTurn::new(8, "Review Friday. Ship"),
                crate::store::TranscriptTurn::new(3, "on Monday."),
            ];
            let mut lines = vec![];
            for (i, text) in ["Review Friday.", "Ship on Monday."]
                .into_iter()
                .enumerate()
            {
                rows[i].resegment = Some(crate::store::Resegmentation {
                    group: vec![8, 3],
                    text: text.into(),
                });
                lines.push(format!("[00:0{i}] Ada · {text}"));
            }
            for i in 10..60 {
                rows.push(crate::store::TranscriptTurn::new(i, "Next item"));
                lines.push(format!("[00:{i}] Ada · Next item"));
            }
            v.update_captions(lines.join("\n"), rows, cx);
            v.topics = serde_json::from_value(serde_json::json!({"topics":[{
                "title":"Release","id":"plan","status":"open",
                "related":[{"kind":"decision","turn_id":8,"text":"Ship date","quote":"Ship"}],
                "timeline":[{"turn_id":8,"quote":"Review Friday."},{"turn_id":8,"quote":"Ship"},
                            {"turn_id":3,"quote":"on Monday."}]
            }]}))
            .unwrap();
            v.click(A::Follow, w, cx);
            cx.notify();
        });
        w.render_frame(cx);
        w.click("TopicHistory(0)", cx);
        w.render_frame(cx);
        let first = "topic-0/proof-1/TurnEvidence(8)";
        let second = "topic-0/fact-0/TurnEvidence(3)";
        assert_eq!(w.find(first).label(), Some("Show in transcript 00:00"));
        assert_eq!(w.find(second).label(), Some("Show in transcript 00:01"));
        assert!(w.find(first).bounds().top() < w.find(second).bounds().top());
        assert_eq!(w.find_all(r#"TopicQuote("plan", 3)"#).len(), 1);
        w.click(r#"TopicQuote("plan", 3)"#, cx);
        w.render_frame(cx);
        assert_eq!(w.find_all("quote-0-3").len(), 1);
        assert!(w.find_all(("caption-body", 1usize)).is_empty());
        w.click(second, cx);
        for _ in 0..3 {
            w.render_frame(cx);
        }
        let panel = w.find("live-transcript").bounds();
        let row = w.find(("caption-body", 1usize)).bounds();
        assert!(row.top() >= panel.top() && row.bottom() <= panel.bottom());
    });
}

fn citation_history_sample(v: &mut Desktop, cx: &mut gpui_kit::Context<Desktop>) {
    use crate::store::{Resegmentation, TranscriptTurn};
    v.recording = true;
    v.begin_session();
    v.sidebar = false;
    v.prefs.analysis = true;
    v.ui.no_hints = true;
    let mut rows = vec![];
    let mut lines = vec![];
    for (id, before, after) in [
        (1, "Ship Fridy", "Ship Fridy after lunch"),
        (2, "after lunch", ""),
        (3, "Yes.", "Yes. Agreed."),
        (4, "Agreed. Ship", "Ship it. Agreed."),
        (5, "it. Agreed.", ""),
    ] {
        let mut row = TranscriptTurn::new(id, before);
        row.resegment = Some(Resegmentation {
            group: if id <= 2 { vec![1, 2] } else { vec![3, 4, 5] },
            text: after.into(),
        });
        if id == 1 {
            row.edit_wording("Ship Friday after lunch".into());
        }
        lines.push(format!("[00:0{id}] Ada · {}", row.visible()));
        rows.push(row);
    }
    v.update_captions(lines.join("\n"), rows, cx);
    v.topics = serde_json::from_value(serde_json::json!({"topics":[{
        "title":"Release plan","id":"plan","status":"open",
        "evidence":{"turn_id":4,"quote":"Agreed."},
        "timeline":[{"turn_id":1,"quote":"Ship Fridy"},
            {"turn_id":4,"quote":"Agreed.","revisions":["Review pending","Review complete"]}]
    }]}))
    .unwrap();
    v.session.topic_history.insert("plan".into());
    v.session.expanded_quotes.insert(("plan".into(), 1));
    cx.notify();
}

#[gpui_kit::test]
fn a_meeting_with_an_undo_journal_opens_without_it(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            use super::agent_tools::tests::{LECTURE, LEGACY_MERGE};
            let dir = v.backend.root.join(ID);
            crate::store::recover_transcript(&dir, LECTURE).unwrap();
            std::fs::write(dir.join("topics.json"), LEGACY_MERGE).unwrap();
            v.click(A::Open(ID.into()), w, cx);
        })
    });
    f.until(cx, |v| v.busy.is_none() && v.id.as_deref() == Some(ID));
    f.run(cx, |entity, _, cx| {
        let v = entity.read(cx);
        assert!(v.topic_error.is_none());
        assert_eq!(v.topics.topics[0].related.len(), 3);
        assert!(v.topics.memory["merges"].is_null());
        assert_eq!(super::merge::canonical(&v.topics, "a"), "b");
    });
}

#[gpui_kit::test]
fn superseded_reading_is_labeled_apart_after_a_caption_join(cx: &mut TestAppContext) {
    use crate::store::{Resegmentation, TranscriptTurn};
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 1080.);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.begin_session();
            v.sidebar = false;
            v.prefs.analysis = true;
            v.ui.no_hints = true;
            let mut rows = vec![
                TranscriptTurn::new(1, "No date was given."),
                TranscriptTurn::new(2, "It opened in 1921."),
                TranscriptTurn::new(3, "I read 1923."),
            ];
            for (row, text) in rows
                .iter_mut()
                .zip(["No date was given. It opened in 1921.", ""])
            {
                row.resegment = Some(Resegmentation {
                    group: vec![1, 2],
                    text: text.into(),
                });
            }
            let lines = rows
                .iter()
                .map(|r| format!("[17:2{}] Ada · {}", r.turn_id, r.visible()))
                .collect::<Vec<_>>();
            v.update_captions(lines.join("\n"), rows, cx);
            v.topics = serde_json::from_value(serde_json::json!({"topics":[{
                "title":"Opening","id":"opening","status":"open",
                "related":[
                    {"kind":"observation","entry_id":"e1","turn_id":2,"text":"Opened in 1921","quote":"1921",
                     "superseded":[{"kind":"observation","entry_id":"e1","turn_id":1,"text":"Date not given","quote":"No date"}]},
                    {"kind":"observation","entry_id":"e2","turn_id":3,"text":"Ada read 1923","quote":"1923"}],
                "timeline":[{"turn_id":1,"quote":"No date"},{"turn_id":2,"quote":"1921"},{"turn_id":3,"quote":"1923"}]
            }]}))
            .unwrap();
            v.session.topic_history.insert("opening".into());
            cx.notify();
        });
        w.render_frame(cx);
        // Without a summary the card shows each current fact once.
        assert_eq!(w.find("topic-fact-0-0").label(), Some("Opened in 1921"));
        assert_eq!(w.find("topic-fact-0-1").label(), Some("Ada read 1923"));
        assert_eq!(w.find("topic-0/current-1").label(), Some("Opened in 1921"));
        assert_eq!(
            w.find("topic-0/earlier-1-0").label(),
            Some("Earlier version · Date not given")
        );
        assert_eq!(w.find("topic-0/current-3").label(), Some("Ada read 1923"));
        assert!(w.find_all("topic-0/earlier-3-0").is_empty());
        w.click(r#"TopicQuote("opening", 1)"#, cx);
        w.render_frame(cx);
        assert_eq!(
            w.find("topic-0/earlier-1-0").label(),
            Some("Earlier version · Date not given\n“No date”")
        );
        entity.update(cx, |v, cx| {
            let summary = "Opened in 1921. Ada read 1923.";
            v.topics.topics[0]
                .fields
                .insert("summary".into(), summary.into());
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(
            w.find(("topic-summary", 0usize)).label(),
            Some("Opened in 1921. Ada read 1923.")
        );
        assert!(w.find_all("topic-fact-0-0").is_empty());
    });
}

#[gpui_kit::test]
fn timeline_citations_show_revisions_without_an_ambiguous_jump(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 1080.);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, citation_history_sample);
        w.render_frame(cx);
        assert_eq!(
            w.find("topic-0/proof-2/TurnEvidence(1)").label(),
            Some("Show in transcript 00:01")
        );
        assert_eq!(w.find_all("quote-0-1").len(), 1);
        assert_eq!(
            w.find("topic-0/revisions-0").label(),
            Some("Earlier version · Review pending\nEarlier version · Review complete")
        );
        for id in [3, 4] {
            assert!(
                w.find_all(format!(r#"TopicQuote("plan", {id})"#))
                    .is_empty()
            );
        }
    });
}

#[gpui_kit::test]
fn topic_history_discloses_one_source_and_links_a_private_draft(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    cx.simulate_window_resize(f.handle, size(px(1400.), px(1280.)));
    f.run(cx,|entity,w,cx|{
        entity.update(cx,|v,cx|{
            v.recording=true;v.begin_session();v.prefs.analysis=true;v.ui.no_hints=true;
            v.captions("[03:21] Ja · How much more?\n[03:26] Ja · From 160 to 220?".into(),cx);
            v.topics=serde_json::from_value(serde_json::json!({"memory":{"history":[{"id":"train","intent":"energy","state":"unaddressed","kind":"revisit","text":"Can we return to energy?"}]},"topics":[{
                "title":"Train","id":"train","status":"open","questions":[{"text":"Energy from 160 to 220?","intent":"energy","state":"open","sources":[{"turn_id":1,"quote":"How much more?"},{"turn_id":2,"quote":"From 160 to 220?"}]}],
                "related":[{"kind":"question","turn_id":2,"text":"Energy from 160 to 220?","quote":"160 to 220"}],
                "timeline":[{"turn_id":2,"quote":"From 160 to 220?"}]
            }]})).unwrap();
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find_all("Promote(0)").len(),1);
        entity.update(cx,|v,cx| {
            let mut other = v.topics.topics[0].questions[0].clone();
            other.intent = "another".into();
            other.text = "Who owns the test?".into();
            v.topics.topics[0].questions.push(other);
            v.topics.topics[0].questions[0].state=crate::store::AnswerState::Answered;
            assert_eq!(super::opportunities::pending(&v.topics).count(),0);
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all("Promote(0)").is_empty());
        w.click("TopicHistory(0)",cx);
        w.render_frame(cx);
        assert!(w.find_all("Promote(0)").is_empty());
        entity.update(cx,|v,cx| {
            v.topics.topics[0].questions[0].state=crate::store::AnswerState::Open;
            v.topics.topics[0].questions.pop();
            cx.notify();
        });
        w.click("TopicHistory(0)",cx);
        w.render_frame(cx);
        w.click("TopicHistory(0)",cx);
        w.render_frame(cx);
        assert!(w.find_all("quote-0-2").is_empty());
        let target=r#"TopicQuote("train", 2)"#;
        assert_eq!(w.find_all(target).len(),1);
        assert_eq!(w.find("TopicHistory(0)").expanded(),Some(true));
        assert_eq!(w.find(target).expanded(),Some(false));
        w.click(target,cx);
        w.render_frame(cx);
        assert_eq!(w.find(target).expanded(),Some(true));
        assert_eq!(w.find_all("quote-0-2").len(),1);
        w.click("ToggleSubject(0)",cx);
        w.click("FilterTopics(4)",cx);
        w.render_frame(cx);
        assert!(w.try_find("ToggleSubject(0)").is_none());
        assert!(w.try_find("AskPrivately(0, 0)").is_some());
        w.click("FilterTopics(0)",cx);
        w.render_frame(cx);
        assert_eq!(w.find("ToggleSubject(0)").expanded(),Some(false));
        w.click("ToggleSubject(0)",cx);
        w.render_frame(cx);
        assert_eq!(w.find(target).expanded(),Some(true));
        w.click("AskPrivately(0, 0)",cx);
        let v=entity.read(cx);
        assert_eq!(v.get("question",cx),"Energy from 160 to 220?");
        assert_eq!(v.question_state(cx).topic_id.as_deref(),Some("train"));
        assert!(v.topics.topics[0].questions[0].pending());
    });
}

#[gpui_kit::test]
fn goal_proposal_is_editable_before_acceptance(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.begin_session();
            v.topics.memory =
                serde_json::json!({"suggested_goal":"Compare costs","purpose":"Background audio"});
            v.click(A::SuggestGoal, w, cx);
            assert_eq!(v.get("goal_suggestion", cx), "Compare costs");
            assert!(v.get("goal", cx).is_empty());
            v.click(A::DismissGoal, w, cx);
            assert!(v.goal_suggestion().is_none());
            v.topics.memory["suggested_goal"] = serde_json::json!("Check prices");
            v.click(A::SuggestGoal, w, cx);
            v.click(A::DismissGoal, w, cx);
            v.topics.memory["suggested_goal"] = serde_json::json!("Compare costs");
            assert!(v.goal_suggestion().is_none());
            v.topics.memory["suggested_goal"] = serde_json::json!("Compare trains");
            v.click(A::SuggestGoal, w, cx);
            v.set("goal_suggestion", "Compare energy costs", w, cx);
            v.save_topics(cx).unwrap();
            assert!(v.topics.goal.is_empty());
            v.click(A::UseGoal, w, cx);
            assert_eq!(v.topics.goal, "Compare energy costs");
        });
    });
}

#[gpui_kit::test]
fn private_reply_detaches_without_losing_text(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            cost_review(v, w, cx);
            v.questions[0].question = "g \n".into();
            v.click(A::FollowUp(0), w, cx);
            v.set("question", "Keep this", w, cx);
        });
        w.render_frame(cx);
        assert_eq!(w.find_all("Reply(None)").len(), 1);
        w.press("escape", cx);
        assert_eq!(entity.read(cx).reply, None);
        assert!(entity.read(cx).ui.visible(Page::Ask));
        entity.update(cx, |v, cx| v.click(A::FollowUp(0), w, cx));
        w.render_frame(cx);
        w.click("Reply(None)", cx);
        assert_eq!(entity.read(cx).reply, None);
        assert_eq!(entity.read(cx).get("question", cx), "Keep this");
    });
}

#[gpui_kit::test]
fn goal_focus_reference_folder_and_shared_progress(cx: &mut TestAppContext) {
    use gpui_kit::Focusable;
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.prefs.analysis = true;
            v.begin_session();
            v.click(A::ToggleNotes(super::NotesSection::Goal), w, cx);
            v.click(A::Goal, w, cx);
            v.click(A::ToggleNotes(super::NotesSection::References), w, cx);
            let dir = tempfile::tempdir().unwrap();
            for name in ["B.MD", "a.txt", "numbers.csv", "audio.flac"] {
                std::fs::write(dir.path().join(name), "test").unwrap();
            }
            std::fs::create_dir(dir.path().join("child")).unwrap();
            for _ in 0..2 {
                v.attach_references(
                    super::documents::read_references(vec![dir.path().to_owned()], true).unwrap(),
                );
            }
            assert_eq!(
                v.session
                    .files
                    .iter()
                    .map(|(name, _)| name.as_str())
                    .collect::<Vec<_>>(),
                ["a.txt", "B.MD", "numbers.csv"]
            );
            v.streams
                .insert("memory", super::Reply::new(std::sync::mpsc::channel().1));
            cx.notify();
        });
        w.render_frame(cx);
        assert!(
            entity.read(cx).areas["goal"]
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        );
        assert_eq!(w.find_all("analysis-spinner").len(), 1);
        assert_eq!(w.find_all("FolderRef").len(), 1);
        entity.update(cx, |v, cx| v.click(A::HideHints, w, cx));
        w.render_frame(cx);
        assert_eq!(w.find_all("analysis-spinner").len(), 1);
        assert_eq!(w.find_all("hints-timer").len(), 1);
    });
}
#[gpui_kit::test]
fn broken_voice_history_preserves_original_and_still_delivers_note(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            let path = v.backend.root.join(ID).join("voice-input.json");
            std::fs::write(&path, "[").unwrap();
            v.recording = true;
            v.dispatch_voice(
                42,
                super::talk::Destination::Note,
                "Keep me".into(),
                v.fresh_voice_question(cx),
                w,
                cx,
            )
            .unwrap();
            assert!(v.get("manual", cx).ends_with("Keep me"));
            assert!(!v.message.is_empty());
            assert_eq!(std::fs::read_to_string(path).unwrap(), "[");
        })
    });
}

#[gpui_kit::test]
fn private_voice_and_notifications_keep_controls_in_place(cx: &mut TestAppContext) {
    use super::talk::{Destination, read};
    let f = Fixture::new(cx, true);
    cx.simulate_window_resize(f.handle, size(px(1400.), px(1080.)));
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.prefs.analysis = true;
            v.begin_session();
            v.ui.no_notes = false;
            v.sidebar = false;
            v.captions("[00:00] Ja · Public".into(), cx);
            v.remember_voice(
                1200,
                Destination::Question,
                "Private",
                &v.fresh_voice_question(cx),
            )
            .unwrap();
            let saved = read(&v.backend.root.join(ID)).unwrap();
            assert_eq!(saved[0].text, "Private");
            assert_eq!(saved[0].ms, 1200);
            assert!(!v.transcript.contains("Private"));
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find_all(("private-voice", 0usize)).len(), 1);
        let bounds = |w: &gpui_kit::Window| {
            ["hold-talk", "hold-note", "manual-editor"].map(|id| w.find(id).bounds())
        };
        let initial = bounds(w);
        let now = std::time::Instant::now();
        entity.update(cx, |v, cx| {
            v.devices.active[0] = Some("Mic".into());
            v.meter = serde_json::json!({"mic_signal":false});
            v.execute_voice(
                Intent {
                    action: VoiceAction::Note,
                    topic_ids: vec![],
                    text: "Memo".into(),
                },
                w,
                cx,
            )
            .unwrap();
            v.expire_notice(now, cx);
        });
        w.render_frame(cx);
        assert_eq!(w.find_all("meeting-notice").len(), 1);
        assert_eq!(initial, bounds(w));
        entity.update(cx, |v, cx| {
            v.ui.confirm(v.ui.notice.unwrap());
            v.expire_notice(now + std::time::Duration::from_secs(4), cx);
            v.expire_notice(now + std::time::Duration::from_secs(6), cx);
            assert!(v.ui.notice.is_some());
            v.expire_notice(now + std::time::Duration::from_secs(18), cx);
            assert!(v.ui.notice.is_some());
            v.expire_notice(now + std::time::Duration::from_secs(19), cx)
        });
        w.render_frame(cx);
        assert!(w.find_all("meeting-notice").is_empty());
        assert_eq!(initial, bounds(w));
        entity.update(cx, |v, cx| {
            v.set("question", "Draft", w, cx);
            v.click(A::EditVoice(0), w, cx);
            assert_eq!(v.get("question", cx), "Draft");
            v.set("question", "", w, cx);
            v.click(A::EditVoice(0), w, cx);
            assert_eq!(v.get("question", cx), "Private");
        });
    });
}
#[gpui_kit::test]
fn mic_warning_clears_on_first_signal(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.devices.active[0] = Some("Mic".into());
            v.meter = serde_json::json!({"mic_signal":false});
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find_all("waiting-for-mic").len(), 1);
        entity.update(cx, |v, cx| {
            v.meter["mic_signal"] = true.into();
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all("waiting-for-mic").is_empty());
    });
}

#[gpui_kit::test]
fn live_panels_and_finishing_after_failed_hints(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.sidebar = false;
            v.prefs.analysis = true;
            v.meter = serde_json::json!({"preview":"Others · Next question?","ms":45000});
            v.captions("[00:02] Ja · Test".into(), cx);
            v.prefs.automatic = false;
            v.prefs.auto_notes = false;
            v.hints = vec![sample_hint("Plan"), sample_hint("Reply")];
            v.hints[0].pinned = true;
            v.hints[1].hidden = true;
            v.hints[1].remaining = std::time::Duration::from_secs(30);
        });
        entity.update(cx, |v, _| {
            v.paused = false;
            v.prefs.metrics = false;
        });
        w.render_frame(cx);
        w.click("rail/HideHints", cx);
        assert!(entity.read(cx).ui.no_hints);
        w.click("rail/HideHints", cx);
        w.click("rail/HideNotes", cx);
        assert!(entity.read(cx).ui.no_notes);
        assert!(w.find_all("rail/Panel(Notes)").is_empty());
        assert!(w.find_all("rail/Panel(Topics)").is_empty());
        w.click("rail/HideNotes", cx);
        w.render_frame(cx);
        w.within("rail").click("rail/Panel(Ask)", cx);
        assert!(entity.read(cx).ui.visible(Page::Ask));
        assert_eq!(w.find_all("notes-body").len(), 1);
        w.render_frame(cx);
        entity.update(cx, |v, cx| {
            assert!(!v.can_close(cx));
            v.recording = false;
            v.prefs.automatic = true;
            v.session.finishing = true;
            v.session.failed = vec!["hint"];
            v.last_analysis = v.transcript.clone();
            v.topics.memory["reviews"] = serde_json::json!([{"id":"pending"}]);
            v.automate(std::time::Duration::ZERO, w, cx);
            assert!(v.streams.is_empty() && !v.session.finishing);

            // A late caption still requires memory even after hints have failed.
            // Inspect dispatch before the single-threaded runtime polls the request.
            v.session.finishing = true;
            v.captions(format!("{}\n[00:45] Ada · Last word", v.transcript), cx);
            v.automate(std::time::Duration::ZERO, w, cx);
            assert!(v.streams.contains_key("memory"));
        });
    });
}
fn cost_review(v: &mut Desktop, w: &mut gpui_kit::Window, cx: &mut gpui_kit::Context<Desktop>) {
    use serde_json::json;
    v.recording = true;
    v.sidebar = false;
    v.prefs.analysis = true;
    v.prefs.automatic = false;
    v.prefs.auto_notes = false;
    v.begin_session();
    v.set("title", "Cloud review", w, cx);
    v.captions("[10:04] Ja · Let's review the cloud bill before we sign off on the rollout.\n[10:19] Ada · Last month was $10,000. This month we’re at $13,000.\n[10:32] Ja · Did traffic change much?\n[10:41] Ada · No, request volume stayed about the same.\n[11:08] Sam · We migrated the API to Kubernetes three weeks ago.\n[11:25] Ada · We also increased storage retention from 30 to 90 days.\n[11:48] Sam · The next rollout is scheduled for Friday.\n[12:03] Ja · Who’s covering the release?\n[12:14] Sam · I’ll be on call. We still need a rollback threshold.\n[12:24] Ada · The budget review is on Monday. We should bring a breakdown.\n[12:36] Ja · Let’s go back to that 30% increase.\n[12:46] Ada · I have the itemized bill open now.".into(),cx);
    v.topics=serde_json::from_value(json!({"topics":[
        {"id":"cost","title":"Cloud costs","status":"open","progress":"partial","summary":"Cloud spending rose 30%, from $10,000 to $13,000. The cause is still open.","evidence":{"turn_id":2,"quote":"This month we’re at $13,000."},"timeline":[{"turn_id":5,"quote":"We migrated the API to Kubernetes three weeks ago."},{"turn_id":6,"quote":"We also increased storage retention from 30 to 90 days."}]},
        {"id":"roll","title":"Friday rollout","status":"open","summary":"Sam is on call for Friday. The rollback threshold is undecided."},
        {"id":"budget","title":"Budget review","status":"open","summary":"Monday’s review needs a cost breakdown."}]})).unwrap();
    let mut run = super::hints::HintRun::default();
    run.publish(r#"{"kind":"ask","text":"What drove the 30% increase in our cloud bill?","topic":"cost","intent":"drivers"}"#,&mut v.topics,&mut v.hints,766000);
    let mut answer="Possibly. Extra worker nodes can raise compute costs even with flat traffic. Longer storage retention could also contribute.\n<!--minuta-topic:cost-->".to_owned();
    let topic = crate::notes::take_topic(&mut answer, &v.topics.topics, &mut None);
    assert_eq!(topic.as_deref(), Some("cost"));
    v.questions=serde_json::from_value(json!([{"at":"2026-12-20T12:50:00Z","model":"test","question":"Could the Kubernetes migration explain the 30% increase?","answer":answer,"topic_id":topic,"image":false,"after":false}])).unwrap();
    run.prior = vec![(v.hints[0].hint_id, v.hints[0].clone())];
    run.qa = Some((0, "cost".into()));
    run.publish(r#"{"kind":"ask","text":"How much of the increase came from extra worker nodes after the migration?","topic":"cost","update":0,"qa":0,"ttl_s":60}
{"kind":"clarify","text":"What error rate should trigger a rollback on Friday?","topic":"roll","ttl_s":60}
{"kind":"revisit","text":"Who will bring the cost breakdown to Monday’s review?","topic":"budget","ttl_s":90}"#,&mut v.topics,&mut v.hints,770000);
    for (h, remaining) in v.hints.iter_mut().filter(|h| !h.hidden).zip([47, 27, 56]) {
        h.remaining = std::time::Duration::from_secs(remaining);
    }
    cx.notify();
}

#[gpui_kit::test]
fn private_question_refines_one_live_opportunity(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| cost_review(v, w, cx));
        w.render_frame(cx);
        assert_eq!(w.find_all(("topic-question", 0usize)).len(), 1);
        assert_eq!(w.find_all("TraceQa(0)").len(), 1);
        let v = entity.read(cx);
        assert_eq!(v.hints.iter().filter(|h| !h.hidden).count(), 3);
        assert!(!v.transcript.contains("Could the Kubernetes"));
        assert!(v.hints[0].text.contains("worker nodes"));
        assert_eq!(v.topics.memory["history"][1]["previous"], 0);
        assert_eq!(v.topics.memory["history"][0]["state"], "revised");
        assert!(super::conversation::open(&v.topics.topics[0]));
        entity.update(cx, |v, cx| {
            v.hover = false;
            v.click(A::Pin(0), w, cx);
            v.automate(std::time::Duration::from_secs(30), w, cx);
            assert!(!v.hints[0].hidden && v.hints[2].hidden);
            assert_eq!(v.hints[0].remaining.as_secs(), 47);
            v.click(A::Pin(0), w, cx);
            assert_eq!(v.hints[0].remaining.as_secs(), 47);
            v.hover = false;
            v.automate(std::time::Duration::from_secs(48), w, cx);
            assert_eq!(v.topics.memory["history"][1]["state"], "unaddressed");
            v.click(A::Promote(1), w, cx);
            assert!(!v.hints[0].hidden);
            v.click(A::Address(0), w, cx);
            assert_eq!(v.topics.memory["history"][1]["state"], "addressed");
            v.click(A::FollowUp(0), w, cx);
            assert_eq!(v.reply, Some(0));
            assert!(v.ui.visible(Page::Ask));
        });
    });
}

#[gpui_kit::test]
fn covered_subject_links_to_the_answer_without_promoting_old_hints(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            cost_review(v, w, cx);
            let mut board = v.topics.clone();
            board.topics[0].status = crate::store::TopicStatus::Covered;
            v.commit_topics(board, cx).unwrap();
            v.reveal_topic(0, w);
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find_all("outcome-0/TurnEvidence(2)").len(), 1);
        assert!(w.find_all("Promote(1)").is_empty());
        assert!(entity.read(cx).hints[0].hidden);
        assert_eq!(w.find_all("TopicHistory(0)").len(), 1);
        entity.update(cx, |v, cx| v.click(A::TopicHistory(0), w, cx));
        w.render_frame(cx);
        assert!(w.find_all("Promote(1)").is_empty());
        assert_eq!(w.find_all("topic-0/proof-1/TurnEvidence(2)").len(), 1);
    });
}

fn sample_hint(text: &str) -> super::Hint {
    super::assistant::hint_from(&serde_json::json!({"kind":"ask","text":text,"why":"Because"}))
        .unwrap()
}

#[gpui_kit::test]
fn language_theme_and_editor_hotkeys(cx: &mut TestAppContext) {
    use gpui_kit::component::ActiveTheme;
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            assert!(v.prefs.light.is_none());
            v.set("goal", "Preserve", w, cx);
            v.set("topic", "Unsent", w, cx);
            v.session.files.push(("agenda".into(), "Example".into()));
            v.click(A::New, w, cx);
            assert_eq!(v.get("goal", cx), "Preserve");
            assert_eq!(v.get("topic", cx), "Unsent");
            assert_eq!(v.session.files.len(), 1);
            for light in [true, false] {
                v.click(A::Theme(light), w, cx);
                assert_ne!(cx.theme().is_dark(), light);
                assert_eq!(
                    Preferences::load(&v.backend.root).unwrap().light,
                    Some(light)
                );
            }
            v.set("ask_prompt", "custom", w, cx);
            for pl in [true, false] {
                v.click(A::Toggle(super::Flag::Ui), w, cx);
                assert_eq!(v.prefs.polish, pl);
                assert_eq!(v.get("ask_prompt", cx), "custom");
                assert_eq!(v.get("hint_prompt", cx), super::prompt("hint_prompt"));
                assert_ne!(
                    super::placeholder("context") == "Topic, projects, names…",
                    pl
                );
            }
            v.select_panel(Page::Language, w, cx);
            v.set("term_filter", "abc", w, cx);
        });
        w.render_frame(cx);
        w.press("escape", cx);
        assert!(entity.read(cx).ui.visible(Page::Language));
        assert!(entity.read(cx).get("term_filter", cx).is_empty());
        w.press("escape", cx);
        assert!(!entity.read(cx).ui.docked());
    });
}
#[gpui_kit::test]
fn microphone_menu_separates_labels_from_actions(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.begin_session();
            v.list.set_follow_mode(super::FollowMode::Tail);
            v.captions(
                "[00:01] Ada · Hello\n[00:02] Ja · Check delivery".into(),
                cx,
            );
        });
        w.render_frame(cx);
        w.click(("speaker", 1usize), cx);
        w.render_frame(cx);
        assert!(entity.read(cx).ui.modal.is_none());
        assert_eq!(w.find("MicLabel(\"Ja\")").checked(), Some(true));
        assert!(w.find_all("UseTurn(Command)").is_empty());
        w.click("TurnActions(true)", cx);
        w.render_frame(cx);
        assert_eq!(w.find_all("UseTurn(Note)").len(), 1);
        assert!(w.find_all("MicLabel(\"Ja\")").is_empty());
        entity.update(cx, |v, cx| {
            assert!(!v.list.is_following_tail());
            let mut text = v.transcript.clone();
            for second in 4..55 {
                text.push_str(&format!("\n[00:{second:02}] Ada · Another turn"));
            }
            v.captions(text, cx);
            assert!(v.session.turn_menu.is_some());
        });
        w.render_frame(cx);
        assert_eq!(w.find_all("UseTurn(Note)").len(), 1);
        let before = w.find(("speaker", 0usize)).bounds();
        w.click(("speaker", 0usize), cx);
        w.render_frame(cx);
        assert_eq!(entity.read(cx).editing, Some(0));
        assert_eq!(w.find(("speaker", 0usize)).bounds(), before);
        assert!(!entity.read(cx).list.is_following_tail());
        entity.update(cx, |v, cx| {
            v.captions("[00:02] Ja · Corrected\n[00:04] Ada · Later".into(), cx);
            assert!(v.session.turn_menu.is_none());
            assert!(v.list.is_following_tail());
            assert!(v.speaker_target.is_none());
        });
    });
}

#[gpui_kit::test]
fn partial_nemotron_is_only_available_to_cohere(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.ui.show(Page::Models);
            v.accounts = serde_json::json!({"nemotron_timed":true,"nemotron":false,"voices":false});
            v.prefs.voices = true;
            v.prefs.audio[1].enabled = true;
            v.set("speech", crate::cohere::ID, w, cx);
            assert!(v.config(cx).voices);
            cx.notify();
        });
        w.render_frame(cx);
        let checkbox = w.find("Toggle(Voices)");
        let label = checkbox.label().unwrap();
        assert!(label.contains("Nemotron 3") && !label.contains("WhisperX"));
        entity.update(cx, |v, cx| {
            v.set("speech", "gpt-live-transcribe", w, cx);
            assert!(!v.config(cx).voices);
            // A separate pyannote installation still works for cloud captions.
            v.accounts["voices"] = serde_json::json!(true);
            assert!(v.config(cx).voices);
            assert!(!v.cohere_speakers(cx));
            v.preload_speakers(cx);
            assert!(v.backend.preload.lock().unwrap().is_none());
            cx.notify();
        });
        w.render_frame(cx);
        assert!(
            w.find("Toggle(Voices)")
                .label()
                .unwrap()
                .contains("pyannote")
        );
    });
}

#[gpui_kit::test]
fn preload_only_for_timed_computer_speech(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.accounts = serde_json::json!({"nemotron":true,"voices":true});
            v.prefs.voices = true;
            v.prefs.audio[1].enabled = true;
            v.set("speech", "gemini-transcribe-live-1", w, cx);
            v.set("languages", "pl, en", w, cx);
            v.preload_speakers(cx);
            assert!(v.backend.preload.lock().unwrap().is_none());
            v.set("speech", crate::cohere::ID, w, cx);
            v.preload_speakers(cx);
            assert!(v.backend.preload.lock().unwrap().is_none());
            v.set("speech", "whisper", w, cx);
            v.prefs.audio[1].enabled = false;
            v.preload_speakers(cx);
            assert!(v.backend.preload.lock().unwrap().is_none());
            v.prefs.audio[1].enabled = true;
            v.prefs.voices = false;
            v.preload_speakers(cx);
            assert!(v.backend.preload.lock().unwrap().is_none());
            v.prefs.voices = true;
            let start = std::time::Instant::now();
            v.preload_speakers(cx);
            println!("UI scheduled worker in {:?}", start.elapsed());
            assert!(v.backend.preload.lock().unwrap().take().is_some());
        });
    });
}

#[gpui_kit::test]
fn live_voice_menu_separates_voice_assignment_from_whole_turn(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.sidebar = false;
            v.begin_session();
            v.list.set_follow_mode(super::FollowMode::Tail);
            v.meter = serde_json::json!({"voiceChoices":[[1,"Ada"],[2,null]],"ms":8000});
            v.captions("[00:02] Speaker 2 (?) · Hello".into(), cx);
        });
        w.render_frame(cx);
        w.click(("speaker", 0usize), cx);
        w.render_frame(cx);
        assert_eq!(w.find("NameVoice(1)").label(), Some("Name Speaker 1 · Ada"));
        assert_eq!(w.find("NameVoice(2)").label(), Some("Name Speaker 2"));
        assert_eq!(w.find("Speaker").label(), Some("Save whole turn"));
        assert!(entity.read(cx).get("speaker", cx).is_empty());
        for language in ["en", "pl"] {
            entity.update(cx, |v, cx| {
                crate::i18n::set_ui_language(language);
                v.click(A::Unknown, w, cx);
                assert_eq!(v.speaker_name(cx), "Rozmówcy");
            });
        }
        crate::i18n::set_ui_language("en");
    });
}

#[gpui_kit::test]
fn speaker_menu_and_update_guard(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.captions("[00:02] Ada (?) · Hello".into(), cx);
            v.saved_transcript();
            v.click(A::Tab(super::Tab::Full), w, cx);
            v.busy = Some("Loading");
            v.click(A::Edit(0), w, cx);
            assert!(v.ui.modal.is_none());
            v.busy = None;
            v.streams
                .insert("memory", super::Reply::new(std::sync::mpsc::channel().1));
            v.click(A::Edit(0), w, cx);
            assert!(v.ui.modal.is_none());
            assert!(v.session.turn_menu.is_some());
            v.streams.clear();
            assert_eq!(v.get("speaker", cx), "Ada");
        });
        w.render_frame(cx);
        w.click("Unknown", cx);
        assert_eq!(entity.read(cx).get("speaker", cx), "Others");
        assert!(entity.read(cx).session.turn_menu.is_some());
        entity.update(cx, |v, cx| {
            v.click(A::Channel, w, cx);
            assert!(v.session.turn_menu.is_none());
        });
    });
    f.settle(cx);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.click(A::Modal(Page::Update), w, cx);
            v.busy = Some("Updating");
        });
        w.render_frame(cx);
        w.press("escape", cx);
        assert_eq!(entity.read(cx).ui.modal, Some(Page::Update));
        entity.update(cx, |v, cx| {
            v.click(A::Close, w, cx);
            assert_eq!(v.ui.modal, Some(Page::Update));
        });
    });
}
#[gpui_kit::test]
fn resume_and_parallel_requests(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.begin_session();
            v.meter["ms"] = serde_json::json!(400000);
            v.automate(std::time::Duration::ZERO, w, cx);
            assert!(v.streams.is_empty());
            v.captions(format!("{}\n[00:20] Ada · A new point", v.transcript), cx);
            v.prefs.account = "personal".into();
            v.set("ask_model", "model", w, cx);
            v.set("question", "First", w, cx);
            v.session.image = Some(vec![5, 7]);
            v.meter["ms"] = serde_json::json!(400901);
            v.automate(std::time::Duration::ZERO, w, cx);
            v.click(A::Ask, w, cx);
            assert_eq!(
                v.streams.keys().copied().collect::<Vec<_>>(),
                ["ask", "memory"]
            );
            assert!(v.get("question", cx).is_empty() && v.session.image.is_none());
            let sent = v.session.active_question.clone().unwrap();
            assert!(sent.request_id.is_some());
            v.session.failed_questions.push(sent.clone());
            v.set("question", "Next draft", w, cx);
            v.session.image = Some(vec![3]);
            assert_eq!(
                v.take_question(ID, Some(sent.clone()), w, cx).unwrap(),
                sent
            );
            assert_eq!(v.get("question", cx), "Next draft");
            assert_eq!(v.session.image.take(), Some(vec![3]));
        })
    });
}
#[test]
fn chunk_progress_replaces_and_tokens_append() {
    for mode in ["final", "ask"] {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut reply = super::Reply::new(rx);
        for s in ["a", "b"] {
            tx.send(s.to_string()).unwrap();
        }
        reply.drain(mode);
        assert_eq!(reply.output, if mode == "final" { "b" } else { "ab" });
    }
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
            private_meeting: false,
            model: "whisper".into(),
            account: "personal".into(),
            languages: vec!["pl".into()],
            delay: "medium".into(),
            keywords: vec![],
            context: String::new(),
            polish_context: false,
            adaptive: true,
            mic_boost: false,
            noise_reduction: Default::default(),
            voices: false,
        };
        let list = crate::audio::devices();
        let output = list.defaults[1].clone().unwrap();
        let ids = [vec![], vec!["disconnected".into(), output.clone()]];
        let recording = crate::Recording {
            title: "Loopback".into(),
            settings: cfg,
            ids: ids.clone(),
            teams: Default::default(),
            pair: None,
            resume: resume.clone(),
            clicked: std::time::Instant::now(),
            prepared: std::time::Instant::now(),
        };
        let id = crate::start(&app, recording).unwrap();
        tokio::time::sleep(Duration::from_millis(360)).await;
        crate::pause(&app, true);
        let at = crate::meter(&app, 0, 0).unwrap().status["ms"]
            .as_u64()
            .unwrap();
        assert!(at > previous);
        tokio::time::sleep(Duration::from_millis(180)).await;
        assert_eq!(crate::meter(&app, 0, 0).unwrap().status["ms"], at);
        crate::pause(&app, false);
        let off = crate::switch_audio(&app, id.clone(), Default::default()).unwrap();
        assert_eq!(off, [None, None]);
        let active = crate::switch_audio(&app, id.clone(), ids).unwrap();
        assert_eq!(active, [None, Some(output)]);
        tokio::time::sleep(Duration::from_millis(320)).await;
        let result = crate::stop(&app, "Draft".into()).await.unwrap();
        assert!(result["error"].is_null(), "{result}");
        let stem = if resume.is_some() {
            "audio-0002"
        } else {
            "audio"
        };
        let segment = app.root.join(&id).join(stem);
        assert!(segment.with_extension("flac").is_file());
        assert!(!segment.with_extension("wav").exists());
        let m = crate::store::read(&app.root.join(&id)).unwrap();
        assert!(m.duration > at);
        assert_eq!(m.manual, "Draft");
        previous = m.duration;
        resume = Some(id);
    }
    let dir = app.root.join(resume.unwrap());
    assert!(dir.join("Minuta.md").is_file());
}

#[gpui_kit::test]
fn growing_turns_keep_hints_and_close_flushes_goals(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.captions("[00:02] Rozmówcy · Hello.".into(), cx);
            v.hints.push(sample_hint("Next"));
            v.captions("[00:02] Ada · Hello there.".into(), cx);
            assert!(!v.hints[0].hidden);
            v.click(A::Pin(0), w, cx);
            v.click(A::Cover(0), w, cx);
            v.click(A::Pin(0), w, cx);
            assert!(v.hints[0].hidden);
            v.click(A::UndoHint, w, cx);
            assert!(v.hints[0].pinned && !v.hints[0].hidden);
            v.set("goal", "Before close", w, cx);
            assert!(v.can_close(cx));
            assert_eq!(
                crate::store::topics(&v.backend.root.join(ID)).unwrap().goal,
                "Before close"
            );
        });
    });
}
#[gpui_kit::test]
fn splitter_keyboard_adjustment(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.select_panel(Page::Topics, w, cx);
            v.select_panel(Page::Prompts, w, cx);
        });
        w.render_frame(cx);
        w.render_frame(cx);
        assert!(w.find("divider-Tools").bounds().size.height >= px(3.));
        assert!(w.find("divider-Width").bounds().size.width >= px(3.));
        w.click("divider-Tools", cx);
        w.press("down", cx);
        assert!(entity.read(cx).ui.tool_share > 0.5);
        w.click("divider-Width", cx);
        w.press("left", cx);
        let width = entity.read(cx).prefs.panel_width;
        assert!(width > 0.);
        let root = &entity.read(cx).backend.root.clone();
        assert_eq!(Preferences::load(root).unwrap().panel_width, 0.);
        entity.update(cx, |v, cx| assert!(v.can_close(cx)));
        assert_eq!(Preferences::load(root).unwrap().panel_width, width);
    });
}

#[gpui_kit::test]
fn live_interleaved_turns(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.sidebar = false;
            v.meter = serde_json::json!({"preview":"Ja · One more thing\nAda · Go ahead"});
            let text = concat!(
                "[00:02] Ada · What about Friday?\n",
                "[00:03] Ja · Yes.\n",
                "[00:05] Ja · After lunch.\n",
                "[00:08] Ada · Great."
            );
            let mut rows = crate::store::TranscriptTurn::legacy(text);
            let spans = [
                (2000, 6000, 1),
                (3100, 3800, 0),
                (5000, 8000, 0),
                (8000, 9000, 1),
            ];
            for (row, (start, end, source)) in rows.iter_mut().zip(spans) {
                row.span = Some(crate::store::TurnSpan { start, end, source });
            }
            assert_eq!(
                super::meeting::overlaps(&rows),
                vec![
                    Some((2000, 8000)),
                    Some((2000, 8000)),
                    Some((2000, 8000)),
                    None
                ]
            );
            v.update_captions(text.into(), rows, cx);
            cx.notify();
        });
        w.render_frame(cx);
        assert!(
            w.find(("overlap", 2usize))
                .label()
                .unwrap()
                .contains("00:03.100")
        );
        assert!(w.find_all(("overlap", 4usize)).is_empty());
        assert_ne!(
            w.find(("draft", 0usize)).label(),
            w.find(("draft", 1usize)).label()
        );
        let colors = [
            super::meeting::voice_color(true, cx),
            super::meeting::voice_color(false, cx),
        ];
        let scale = w.scale_factor();
        for (i, expected) in colors.into_iter().enumerate() {
            let bounds = w.find(("draft", i)).bounds();
            assert!(
                w.painted_quads().iter().any(|q| {
                    let b = q.bounds.map(|v| px(f64::from(v) as f32 / scale));
                    (b.origin.x - bounds.origin.x).abs() <= px(1.)
                        && (b.origin.y - bounds.origin.y).abs() <= px(1.)
                        && q.border_color == expected
                }),
                "draft {i} should match channel color"
            );
        }
    });
}

fn start_live_note(v: &mut Desktop, w: &mut gpui_kit::Window, cx: &mut gpui_kit::Context<Desktop>) {
    v.prefs.account = "personal".into();
    v.prefs.analysis = true;
    v.prefs.final_notes = true;
    v.session.mode = Some(super::Mode::Device);
    v.set("final_model", "gpt-6.3-astra", w, cx);
    v.accounts = serde_json::json!({"chatgpt":{"personal":{"plan":true}}});
    v.click(A::AstraNotes("live".into()), w, cx);
    v.recording = true;
    v.sidebar = false;
    v.begin_session();
    v.click(A::ToggleNotes(super::NotesSection::Personal), w, cx);
    v.captions("[00:05] Ada · I ordered the rice.".into(), cx);
    v.session.drafts.ready = Some(crate::notes::Draft {
        speech: String::new(),
        text: format!(
            "## TL;DR\n\nAda brings rice.\n\n{}\n\n### Food\n\nRice is ordered.\n\n{}\n\n### Order\n\n- [00:05] Ada orders rice.",
            crate::store::NOTE_MARKER,
            crate::store::DETAIL_MARKER
        ),
    });
    cx.notify();
}

#[gpui_kit::test]
fn live_note_scrollbar_can_be_dragged_from_midway_to_the_end(cx: &mut TestAppContext) {
    use gpui_kit::{ScrollDelta, point};
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 900.);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            start_live_note(v, w, cx);
            v.session.drafts.ready.as_mut().unwrap().text = format!(
                "## TL;DR\n\nLibrary plans.\n\n{}",
                "### Workshop\n\nBring paper and thread for the bookbinding class.\n\n".repeat(40)
            );
            v.click(A::ToggleNotes(super::NotesSection::Working), w, cx);
        });
        w.render_frame(cx);
    });
    cx.run_until_parked();
    f.run(cx, |_, w, cx| {
        let body = w.find("notes-body").bounds();
        let note = w.find("working-note").bounds();
        let overflow = note.bottom() - body.bottom();
        assert!(overflow > body.size.height, "{note:?} in {body:?}");
        w.scroll(
            "notes-body",
            ScrollDelta::Pixels(point(px(0.), -overflow / 2.)),
            cx,
        );
        let middle = w.find("working-note").bounds();
        assert!(
            (middle.bottom() - body.bottom() - overflow / 2.).abs() <= px(1.),
            "{middle:?}"
        );
        let x = body.right() - px(6.);
        w.drag(point(x, body.center().y), point(x, body.bottom()), cx);
        w.render_frame(cx);
        let end = w.find("working-note").bounds();
        assert!(
            (end.bottom() - body.bottom()).abs() <= px(1.),
            "{end:?} in {body:?}"
        );
        assert!(end.right() <= body.right() - gpui_kit::component::scroll::Scrollbar::width());
    });
}

#[gpui_kit::test]
fn live_note_layers_start_collapsed_and_open_separately(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    cx.simulate_window_resize(f.handle, size(px(1400.), px(1280.)));
    let (note, details) = ("ToggleNotes(Working)", "ToggleNotes(Details)");
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            start_live_note(v, w, cx);
            // Leave room for both layers in the panel.
            v.click(A::ToggleNotes(super::NotesSection::Topics), w, cx);
        });
        let shown = |w: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
            w.render_frame(cx);
            assert_eq!(w.find_all(note).len(), 1);
            assert_eq!(w.find_all(details).len(), 1);
            [
                w.find_all("working-note").len(),
                w.find_all("working-details").len(),
            ]
        };
        assert_eq!(shown(w, cx), [0, 0]);
        assert_eq!(w.find(note).label(), Some("Working note"));
        assert_eq!(w.find(details).label(), Some("Details"));
        for (bar, expected) in [
            (details, [0, 1]),
            (note, [1, 1]),
            (details, [1, 0]),
            (note, [0, 0]),
        ] {
            w.click(bar, cx);
            assert_eq!(shown(w, cx), expected, "{bar}");
        }
        // A note without evidence has no Details bar.
        entity.update(cx, |v, cx| {
            v.session.drafts.ready.as_mut().unwrap().text = "## TL;DR\n\nAda brings rice.".into();
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find_all(note).len(), 1);
        assert!(w.find_all(details).is_empty());
        // Evidence alone shows no empty note bar, even during an update.
        entity.update(cx, |v, cx| {
            v.session.drafts.ready.as_mut().unwrap().text = format!(
                "{}\n\n{}\n\n### Order\n\n- [00:05] Ada orders rice.",
                crate::store::NOTE_MARKER,
                crate::store::DETAIL_MARKER
            );
            cx.notify();
        });
        for writing in [false, true] {
            entity.update(cx, |v, cx| {
                v.session.drafts.writing = writing;
                cx.notify();
            });
            w.render_frame(cx);
            assert!(w.find_all(note).is_empty());
            assert_eq!(w.find_all(details).len(), 1);
        }
        w.click(details, cx);
        w.render_frame(cx);
        assert_eq!(w.find_all("working-details").len(), 1);
    });
}

#[gpui_kit::test]
fn live_notes_stay_readable_while_stop_saves(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 1280.);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            start_live_note(v, w, cx);
            v.click(A::ToggleNotes(super::NotesSection::Personal), w, cx);
            v.set("manual", "Call Ada", w, cx);
            v.topics = serde_json::from_value(serde_json::json!({
                "goal":"Plan lunch",
                "topics":[{"title":"Food","id":"food","status":"open","manual":true}]
            }))
            .unwrap();
            v.click(A::ToggleNotes(super::NotesSection::Working), w, cx);
            v.click(A::ToggleNotes(super::NotesSection::Details), w, cx);
        });
        w.render_frame(cx);
        assert_eq!(w.find_all("AddToggle").len(), 1);
        entity.update(cx, |v, cx| {
            v.session.stopping = true;
            v.busy = Some("Saving…");
            cx.notify();
        });
        w.render_frame(cx);
        for id in [
            "notes-body",
            "manual-editor",
            "working-note",
            "working-details",
        ] {
            assert_eq!(w.find_all(id).len(), 1, "{id}");
        }
        assert_eq!(w.find_all(("topic-title", 0usize)).len(), 1);
        for id in ["AddToggle", "Summary"] {
            assert!(w.find_all(id).is_empty(), "{id}");
        }
        // Nothing on the panel changes what Stop is saving.
        w.click("DeleteTopic(0)", cx);
        entity.update(cx, |v, cx| {
            v.click(A::Cover(0), w, cx);
            assert_eq!(v.topics.topics.len(), 1);
            let status = &v.topics.topics[0].status;
            assert!(matches!(status, crate::store::TopicStatus::Open));
            assert_eq!(v.get("manual", cx), "Call Ada");
        });
        // Folding a section is still possible.
        w.click("ToggleNotes(Working)", cx);
        w.render_frame(cx);
        assert!(w.find_all("working-note").is_empty());
    });
}

#[gpui_kit::test]
fn live_note_uses_discussion_history_as_evidence_arrives(cx: &mut TestAppContext) {
    use serde_json::json;
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 1080.);
    let (note, details) = ("ToggleNotes(Working)", "ToggleNotes(Details)");
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            start_live_note(v, w, cx);
            v.ui.no_hints = true;
            v.topics = serde_json::from_value(json!({
                "goal":"Plan lunch",
                "topics":[{"title":"Food","id":"food","status":"open","manual":true}],
                "memory":{"history":[{"id":"food","state":"dismissed","kind":"revisit",
                    "text":"Who is ordering lunch?"}]}
            }))
            .unwrap();
        });
        w.render_frame(cx);
        // A dismissed hint can create a history button without any speech.
        assert_eq!(w.find_all("TopicHistory(0)").len(), 1);
        w.click(details, cx);
        w.render_frame(cx);
        assert_eq!(w.find_all("working-details").len(), 1);
        entity.update(cx, |v, cx| {
            v.session.drafts.writing = true;
            v.topics.topics[0].related.push(serde_json::from_value(json!({
                "kind":"decision","text":"Rice is ordered.","turn_id":1,"quote":"ordered the rice"
            })).unwrap());
            cx.notify();
        });
        w.render_frame(cx);
        for action in [
            note,
            "TopicHistory(0)",
            "ToggleSubject(0)",
            "ToggleNotes(Topics)",
        ] {
            assert_eq!(w.find_all(note).len(), 1);
            assert!(w.find_all(details).is_empty());
            assert!(w.find_all("working-details").is_empty());
            w.click(action, cx);
            w.render_frame(cx);
            assert_eq!(w.find_all("working-note").len(), 1);
            if action == "TopicHistory(0)" {
                assert_eq!(
                    w.find("topic-0/fact-0/TurnEvidence(1)").label(),
                    Some("Show in transcript 00:05")
                );
            }
        }
        assert!(w.find_all(details).is_empty());
        // Keep the user's open state when the only evidence disappears.
        entity.update(cx, |v, cx| {
            v.session.drafts.writing = false;
            v.topics.topics[0].related.clear();
            v.topics.topics[0].fields.insert(
                "timeline".into(),
                json!([{"turn_id":1}, {"turn_id":999,"quote":" "}]),
            );
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find_all("working-details").len(), 1);
        // A linked source can show the original turn. An unlinked legacy
        // source needs its own text.
        for source in [
            json!({"turn_id":1,"quote":""}),
            json!({"text":"Rice ordered."}),
        ] {
            entity.update(cx, |v, cx| {
                v.topics.topics[0]
                    .fields
                    .insert("timeline".into(), json!([source]));
                cx.notify();
            });
            w.render_frame(cx);
            assert!(w.find_all(details).is_empty());
        }
        entity.update(cx, |v, cx| {
            v.session.drafts.ready.as_mut().unwrap().text = format!(
                "### Food\n\n{}\n\n- [00:05] Ada orders rice.",
                crate::store::DETAIL_MARKER
            );
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all(note).is_empty());
        assert_eq!(w.find_all(details).len(), 1);
        assert_eq!(w.find_all("working-details").len(), 1);
    });
}

#[gpui_kit::test]
fn split_turn_menu_sits_below_the_dialogue(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.sidebar = false;
            v.begin_session();
            let mut rows = crate::store::TranscriptTurn::legacy("Who pays? We do.\nAgreed");
            rows[0].dialogue = [(0, "Others", "Who pays? "), (2000, "Ada", "We do.")]
                .map(|(start, speaker, text)| crate::store::SpeakerPart {
                    start,
                    speaker: speaker.into(),
                    text: text.into(),
                })
                .into();
            v.update_captions(
                "[00:00] Rozmówcy · Who pays? We do.\n[00:04] Ada · Agreed".into(),
                rows,
                cx,
            );
            cx.notify();
        });
        w.render_frame(cx);
        let split = w.find(("speaker", 0usize));
        assert_eq!(split.label(), Some("Edit whole turn"));
        let (menu, plain) = (split.bounds(), w.find(("speaker", 1usize)).bounds());
        let row = entity.read(cx).list.bounds_for_item(0).unwrap();
        assert!(w.find_all(("original", 1usize)).is_empty());
        let first = w.find(("part-body", 0usize)).bounds();
        let last = w.find(("caption-body", 1usize)).bounds();
        assert_eq!(first.left(), last.left());
        assert_eq!(menu.left(), last.left());
        w.drag(
            gpui_kit::point(first.left() + px(1.), first.center().y),
            gpui_kit::point(last.right() - px(2.), last.center().y),
            cx,
        );
        assert_eq!(
            gpui_kit::base::TextSelection::selected_text(w, cx),
            "Who pays?\nWe do.\nAgreed"
        );
        assert!(menu.top() >= row.top() + px(44.), "{menu:?} in {row:?}");
        assert!(menu.bottom() <= row.bottom() && plain.top() >= row.bottom());
        w.click(("speaker", 0usize), cx);
        w.render_frame(cx);
        assert_eq!(entity.read(cx).editing, Some(0));
        assert!(entity.read(cx).session.turn_menu.is_some());
        assert_eq!(w.find("Speaker").label(), Some("Save whole turn"));
        assert_eq!(w.find(("speaker", 0usize)).bounds(), menu);
    });
}

#[gpui_kit::test]
fn joined_caption_renders_once_live_and_saved(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.sidebar = false;
            let mut rows = crate::store::TranscriptTurn::legacy("A\nB");
            for (row, text) in rows.iter_mut().zip(["", "A B"]) {
                row.resegment = Some(crate::store::Resegmentation {
                    group: vec![1, 2],
                    text: text.into(),
                });
            }
            v.update_captions("[00:00] Ada · \n[00:02] Ada · A B".into(), rows, cx);
            cx.notify();
        });
        for saved in [false, true] {
            if saved {
                entity.update(cx, |v, cx| {
                    v.recording = false;
                    v.saved_transcript();
                    v.click(A::Tab(super::Tab::Full), w, cx);
                });
            }
            w.render_frame(cx);
            assert!(w.find_all(("original", 1usize)).is_empty());
            assert!(w.find_all(("speaker", 0usize)).is_empty());
            assert_eq!(w.find_all(("original", 2usize)).len(), 1);
            assert!(
                w.find(("original", 2usize))
                    .label()
                    .unwrap()
                    .contains("A B")
            );
            assert_eq!(w.find_all(("speaker", 1usize)).len(), 1);
        }
    });
}

#[gpui_kit::test]
fn speaker_and_caption_columns_stay_aligned_across_corrections(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    for width in [760., 1250.] {
        f.resize(cx, width, 850.);
        for live in [true, false] {
            f.run(cx, |entity, w, cx| {
                let text = concat!(
                    "[00:01] Ja · One\n",
                    "[00:02] Ada · Two\n",
                    "[00:03] Speaker 2 (?) · Three\n",
                    "[00:04] A very long speaker name for truncation · Four\n",
                    "[00:05] Rozmówcy · Five Two Seven"
                );
                entity.update(cx, |v, cx| {
                    v.sidebar = false;
                    v.recording = live;
                    let mut turns = crate::store::TranscriptTurn::legacy(text);
                    turns[4].dialogue = [
                        (5000, "Ada", "Five "),
                        (6000, "Bo", "Two "),
                        (7000, "Ada", "Seven"),
                    ]
                    .map(|(start, speaker, text)| crate::store::SpeakerPart {
                        start,
                        speaker: speaker.into(),
                        text: text.into(),
                    })
                    .into();
                    v.update_captions(text.into(), turns, cx);
                    if live {
                        v.meter["preview"] = serde_json::json!("Ja · Draft");
                        v.click(A::Follow, w, cx);
                    } else {
                        v.saved_transcript();
                        v.click(A::Tab(super::Tab::Full), w, cx);
                    }
                });
                w.render_frame(cx);
                let name = w.find(("speaker-label", 0usize)).bounds().left();
                let words = w.find(("caption-body", 0usize)).bounds().left();
                assert!(w.find_all(("original", 5usize)).is_empty());
                assert_eq!(w.find(("part-body", 0usize)).bounds().left(), words);
                entity.update(cx, |v, cx| {
                    let mut turns = (*v.turns).clone();
                    turns[1].correction = Some(crate::store::Correction {
                        vocabulary: false,
                        heard: "Too".into(),
                        likely: "Two".into(),
                        reason: "Number".into(),
                        confidence: 0.99,
                        source: "memory".into(),
                    });
                    turns[4].correction = turns[1].correction.clone();
                    v.update_captions(text.into(), turns, cx);
                    cx.notify();
                });
                w.render_frame(cx);
                for i in 0usize..4 {
                    assert_eq!(w.find(("speaker-label", i)).bounds().left(), name);
                    assert_eq!(w.find(("caption-body", i)).bounds().left(), words);
                }
                let badge = w.find(("original", 2usize)).bounds();
                assert!(badge.left() >= w.find(("speaker", 1usize)).bounds().right());
                assert!(badge.right() <= words);
                let time = w.find(("caption-time", 0usize)).bounds().left();
                assert!(w.find_all(("caption-time", 4usize)).is_empty());
                for (j, (stamp, label)) in [("00:05", "Ada"), ("00:06", "Bo"), ("00:07", "Ada")]
                    .into_iter()
                    .enumerate()
                {
                    let part_time = w.find(("part-time", j));
                    assert_eq!(part_time.label(), Some(stamp));
                    assert_eq!(part_time.bounds().left(), time);
                    let speaker = w.find(("part-speaker", j));
                    assert_eq!(speaker.label(), Some(label));
                    assert_eq!(speaker.bounds().left(), name);
                    assert_eq!(w.find(("part-body", j)).bounds().left(), words);
                }
                assert_eq!(w.find_all(("original", 5usize)).len(), 1);
                let mixed = w.find(("original", 5usize)).bounds();
                let edit = w.find(("speaker", 4usize)).bounds();
                assert_eq!(mixed.left(), badge.left());
                assert_eq!(mixed.top(), edit.top());
                assert_eq!(edit.left(), words);
                if live {
                    assert_eq!(w.find(("draft-text", 0usize)).bounds().left(), words);
                }
            });
        }
    }
}

#[gpui_kit::test]
fn correction_icon_explains_the_edit_on_hover_and_click(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.sidebar = false;
            let mut turn = crate::store::TranscriptTurn::new(47, "Meet at Harbor Hall.");
            turn.display_text = "Meet at Harbour Hall.".into();
            turn.correction = Some(crate::store::Correction {
                vocabulary: false,
                heard: "Harbor".into(),
                likely: "Harbour".into(),
                reason: "Matches the venue name.".into(),
                confidence: 0.99,
                source: "memory".into(),
            });
            v.update_captions("[00:02] Ada · Meet at Harbour Hall.".into(), vec![turn], cx);
            cx.notify();
        });
        w.render_frame(cx);
        let id = ("original", 47usize);
        let label = w.find(id).label().unwrap().to_owned();
        assert!(label.contains("Harbor → Harbour") && label.contains("Meet at Harbor Hall."));
        let before = w.find(id).bounds();
        w.click(id, cx);
        w.render_frame(cx);
        assert_eq!(entity.read(cx).session.correction, Some(47));
        assert_eq!(w.find_all(("correction-details", 47usize)).len(), 1);
        assert_eq!(w.find(id).bounds(), before);
        w.press("escape", cx);
        w.render_frame(cx);
        assert!(w.find_all(("correction-details", 47usize)).is_empty());
        assert_eq!(entity.read(cx).turns[0].visible(), "Meet at Harbour Hall.");
    });
}

#[gpui_kit::test]
fn language_popover_selects_without_moving_the_form(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| v.select_panel(Page::Language, w, cx));
        w.render_frame(cx);
        let other = "choose-TermMode(\"\")";
        let before = w.find(other).bounds();
        w.click("choose-LangMode(\"\")", cx);
        w.render_frame(cx);
        assert_eq!(w.find(other).bounds(), before);
        assert_eq!(w.find("LangMode(\"auto\")").checked(), Some(true));
        w.click("LangMode(\"suggest\")", cx);
        assert_eq!(entity.read(cx).prefs.lang_mode, "suggest");
        assert!(entity.read(cx).ui.menu.is_empty());
    });
}
#[gpui_kit::test]
fn quality_uses_edited_teams_text(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.session.tab = super::Tab::Quality;
            v.session
                .comparison
                .gaps
                .push((4000, "Ada".into(), "Original".into()));
            v.click(A::EditGap(0), w, cx);
            assert_eq!(v.get("edit", cx), "Original");
            v.set("edit", "Corrected", w, cx);
            v.click(A::Gap(0), w, cx);
            v.click(A::Tab(super::Tab::Brief), w, cx);
            assert!(v.session.tab == super::Tab::Quality);
        })
    });
    f.settle(cx);
    f.run(cx, |entity, _, cx| {
        let v = entity.read(cx);
        assert!(v.transcript.contains("Ada · Corrected"), "{}", v.message);
    });
}

#[gpui_kit::test]
fn relabel_is_free_but_growth_schedules_analysis_and_notes(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.captions("[00:02] Rozmówcy · We can ship.".into(), cx);
            v.recording = true;
            v.begin_session();
            v.meter["ms"] = serde_json::json!(400000);
            v.captions("[00:02] Ada · We can ship.".into(), cx);
            v.automate(std::time::Duration::ZERO, w, cx);
            assert!(v.streams.is_empty());
            assert_eq!(v.session.initial_text, v.transcript);
            v.hints.push(sample_hint("Confirm the date"));
            v.session.addressed = super::assistant::addressed_hints(
                &serde_json::json!({"addressed":[{"resolution":"answered","reason":"Direct answer","intent":"approver","index":0,"turn_id":1,"quote":"ship"}]}),
                &[(0, "Can we ship?".into(), String::new())],
                &v.turns,
                0..1,
            );
            v.captions(
                "[00:02] Ada · We CAN, ship. Actually, should we wait?".into(),
                cx,
            );
            assert!(v.session.urgent && !v.hints[0].hidden);
            assert_eq!(v.session.addressed.len(), 1);
            assert_ne!(v.last_analysis, v.transcript);
            assert_ne!(v.session.hinted, v.transcript);
            v.automate(std::time::Duration::ZERO, w, cx);
            assert!(v.streams.contains_key("memory") && !v.streams.contains_key("summary"));
        })
    });
}

#[gpui_kit::test]
fn finishing_revisits_the_last_extended_turn(cx: &mut TestAppContext) {
    let stopped = Fixture::new(cx, true);
    stopped.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.begin_session();
            v.session.finishing = true;
            v.session.pending_repair = true;
            v.captions("[00:02] Ja · Test the changes".into(), cx);
            v.automate(std::time::Duration::ZERO, w, cx);
            assert!(v.streams.contains_key("memory"));
            assert!(v.session.pending_repair);
        })
    });
}

#[gpui_kit::test]
fn astra_refreshes_only_cited_changed_words(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx,|entity,_,cx|{
        entity.update(cx,|v,cx|{
            let text="[00:01] Ada · First\n[00:02] Ada · Two\n[00:03] Ada · Third";
            let mut rows=crate::store::TranscriptTurn::legacy(text);
            v.update_captions(text.into(),rows.clone(),cx);
            v.topics.memory=serde_json::json!({"spoken_notes":[{"turn_id":rows[0].turn_id},{"turn_id":rows[1].turn_id}]});
            for (r,new) in rows.iter_mut().zip(["FIRST!","Three","Last"]){
                r.display_text=new.into();
                r.correction=Some(crate::store::Correction{heard:r.raw_text.clone(),likely:new.into(),source:"repair".into(),reason:"astra".into(),confidence:1.,vocabulary:false});
            }
            v.queue_repairs(&rows);
            assert_eq!(v.session.repair_rechecks,[rows[1].turn_id]);
            v.topics.memory=serde_json::json!({"task_results":{"task":{"outcome":{"turn_id":rows[2].turn_id}}}});
            v.queue_repairs(&rows);
            assert_eq!(v.session.repair_rechecks,[rows[2].turn_id]);
            v.topics.memory=serde_json::json!({"history":[{"sources":[{"turn_id":rows[1].turn_id}],"resolution":{"turn_id":rows[2].turn_id}}]});
            v.queue_repairs(&rows);
            assert_eq!(v.session.repair_rechecks,[rows[1].turn_id,rows[2].turn_id]);
        })
    });
}

#[gpui_kit::test]
fn repaired_turns_share_a_request_before_the_final_note(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.begin_session();
            let text = "[00:01] Ada · One\n[00:02] Ada · Two\n[00:03] Ada · Three";
            let mut rows = crate::store::TranscriptTurn::legacy(text);
            v.update_captions(text.into(), rows.clone(), cx);
            let mut ids = Vec::new();
            for (i, new, source) in [(0, "Won", "repair"), (2, "Tree", "proofread")] {
                let r = &mut rows[i];
                ids.push(r.turn_id);
                r.display_text = new.into();
                r.correction = Some(crate::store::Correction {
                    heard: r.raw_text.clone(),
                    likely: new.into(),
                    source: source.into(),
                    reason: source.into(),
                    confidence: 1.,
                    vocabulary: false,
                });
            }
            v.queue_repairs(&rows);
            v.update_captions(
                text.replace("One", "Won").replace("Three", "Tree"),
                rows,
                cx,
            );
            v.session.finishing = true;
            v.last_analysis = v.transcript.clone();
            v.end_after = true;
            v.automate(std::time::Duration::ZERO, w, cx);
            assert_eq!(v.session.recheck_batch, ids);
            assert!(v.session.repair_rechecks.is_empty());
            assert!(v.streams.contains_key("memory") && !v.streams.contains_key("final"));
            assert!(v.end_after);
        })
    });
}

#[gpui_kit::test]
fn repaired_measurements_are_checked_before_final_notes(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.begin_session();
            let mut row = crate::store::TranscriptTurn::new(47, "volts");
            row.display_text = "Three volts".into();
            row.correction = Some(crate::store::Correction {
                vocabulary: false,
                heard: "volts".into(),
                likely: "Three volts".into(),
                reason: "repair".into(),
                confidence: 1.,
                source: "repair".into(),
            });
            assert_eq!(row.evidence_text(), "Three volts");
            let mut old = row.clone();
            old.turn_id = 48;
            v.update_captions(
                "[00:02] Ja · volts\n[00:04] Ada · Three volts".into(),
                vec![crate::store::TranscriptTurn::new(47, "volts"), old.clone()],
                cx,
            );
            assert!(v.session.audio_checks.is_empty());
            v.topics.memory["spoken_notes"] = serde_json::json!([{"turn_id":47,"quote":"volts","text":"volts"}]);
            v.last_analysis = v.transcript.clone();
            let rows = vec![row, old];
            v.queue_repairs(&rows);
            let pending = v.topics.memory["spoken_notes"].clone();
            assert_eq!(pending[0]["text"], "volts");
            assert_eq!(pending[0]["needs_review"], true);
            assert_eq!(
                v.session
                    .repair_rechecks
                    .iter()
                    .copied()
                    .collect::<Vec<_>>(),
                [47]
            );
            v.update_captions("[00:02] Ja · Three volts\n[00:04] Ada · Three volts".into(), rows, cx);
            assert_eq!(v.last_analysis, v.transcript);
            let evidence = serde_json::json!({"turn_id":47,"speaker":"Ja","text":"Three volts"});
            for reply in [serde_json::json!({}),serde_json::json!({"spoken_notes":false}),
                serde_json::json!({"spoken_notes":[{"turn_id":47,"quote":"Five volts","text":"Five volts","replaces_quote":"volts"}]})] {
                super::conversation::merge(&mut v.topics,&[],std::slice::from_ref(&evidence),0..1,&reply,Some(""));
                assert_eq!(v.topics.memory["spoken_notes"], pending);
                assert_eq!(super::conversation::verified_notes(&v.topics.memory),serde_json::json!([]));
            }
            let corrected = serde_json::json!({"spoken_notes":[{"turn_id":47,"quote":"Three volts","text":"Three volts","replaces_quote":"volts"}]});
            super::conversation::merge(&mut v.topics, &[], &[evidence], 0..1, &corrected, Some("")).unwrap();
            assert_eq!(super::conversation::verified_notes(&v.topics.memory),serde_json::json!([{"turn_id":47,"quote":"Three volts","text":"Three volts"}]));
            assert_eq!(v.topics.memory["spoken_notes"].as_array().unwrap().len(),1);
            v.session.finishing = true;
            v.end_after = true;
            v.automate(std::time::Duration::ZERO, w, cx);
            assert_eq!(v.session.recheck, Some(47));
            assert!(v.streams.contains_key("memory"));
            assert!(v.end_after);
        })
    });
}

#[gpui_kit::test]
fn stop_reload_rechecks_answers_written_during_the_read(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx,|entity,w,cx|entity.update(cx,|v,cx|{
        v.reload(w,cx);
        // Complete the disk read but hold the GPUI callback until the answer arrives.
        f.rt.block_on(tokio::task::yield_now());
        let answer=serde_json::from_value(serde_json::json!({
            "at":"2026-01-02","model":"test","question":"When?","answer":"Friday","image":false,"after":false
        })).unwrap();
        crate::store::save_questions(&v.backend.root.join(ID),&[answer]).unwrap();
        v.session.document_revision+=1;
    }));
    f.settle(cx);
    f.run(cx, |entity, _, cx| {
        let v = entity.read(cx);
        assert_eq!(v.questions[0].answer.as_deref(), Some("Friday"));
        assert!(v.busy.is_none());
    });
}

#[gpui_kit::test]
fn docked_bill_falls_back_to_global_spending(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.ui.show(Page::Costs);
            v.ui.bill = true;
            v.meter["costs"] = serde_json::json!({"audio_usd":0.0});
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all("Prices").is_empty());
        assert_eq!(w.find_all("transcription-charge").len(),1);
        assert!(w.find_all("repair-charge").is_empty());
        entity.update(cx,|v,cx|{
            v.meter["costs"]=serde_json::json!({"speech":"gpt-live-transcribe","audio_usd":0.024,"repair_ms":3500,"repair_usd":0.00026});
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find("repair-charge").bounds().top()>w.find("transcription-charge").bounds().bottom());
        entity.update(cx, |v, cx| {
            v.meter["costs"] = serde_json::Value::Null;
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find_all("Prices").len(), 1);
        w.click("rail/Panel(Costs)", cx);
        assert!(!entity.read(cx).ui.visible(Page::Costs));
        entity.update(cx, |v, cx| {
            v.meter["costs"] = serde_json::json!({"audio_usd":0.0});
            v.click(A::Bill, w, cx);
            assert!(v.ui.bill);
            v.click(A::New, w, cx);
        });
        w.render_frame(cx);
        assert_eq!(w.find_all("Prices").len(), 1);
        assert!(!entity.read(cx).ui.bill);
        w.click("rail/Panel(Costs)", cx);
        assert!(!entity.read(cx).ui.visible(Page::Costs));
    });
}

#[gpui_kit::test]
fn selection_and_idle_guards_match_their_actions(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.ui.show(Page::Models);
            v.busy = Some("Loading");
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find("rail/Panel(Models)").checked(), Some(true));
        assert_eq!(w.find("home/Panel(Models)").checked(), Some(true));
        assert_eq!(w.find("choose-Profile(\"\")").disabled(), Some(true));
        assert_eq!(w.find("Analysis").disabled(), Some(true));
        entity.update(cx, |v, cx| {
            v.busy = None;
            cx.notify();
        });
        w.render_frame(cx);
        assert_ne!(w.find("choose-Profile(\"\")").disabled(), Some(true));
        assert_ne!(w.find("Analysis").disabled(), Some(true));
    });
}

#[gpui_kit::test]
fn on_device_audio_rechecks_a_corrected_measurement(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, _, cx| {
        entity.update(cx, |v, cx| {
            v.session.mode = Some(super::Mode::Device);
            v.prefs.analysis = true;
            v.prefs.auto_notes = true;
            v.begin_session();
            v.recording = true;
            v.session.rolling_audio = true;
            let text = "[00:01] Ada · Five volts";
            let mut rows = crate::store::TranscriptTurn::legacy(text);
            v.update_captions(text.into(), rows.clone(), cx);
            let id = rows[0].turn_id;
            v.topics.memory = serde_json::json!({"spoken_notes":[{"turn_id":id}]});
            rows[0].display_text = "Nine volts".into();
            rows[0].correction = Some(crate::store::Correction {
                heard: "Five volts".into(),
                likely: "Nine volts".into(),
                source: "repair".into(),
                reason: "astra".into(),
                confidence: 1.,
                vocabulary: false,
            });
            v.update_captions("[00:01] Ada · Nine volts".into(), rows, cx);
            assert_eq!(v.session.repair_rechecks, [id]);
        })
    });
}

#[gpui_kit::test]
fn rolling_astra_schedules_cited_repairs_without_paid_verification(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx,|entity,w,cx|{
        entity.update(cx,|v,cx|{
            v.prefs.account="personal".into();
            v.prefs.auto_repair=true;
            v.set("speech","gpt-live-transcribe",w,cx);
            v.set("memory_model","gpt-6.1-terra",w,cx);
            v.click(A::AstraAfterStop("rolling".into()),w,cx);
            assert_eq!(v.astra_backend(),Some(crate::quality::AstraBackend::Rolling));
            assert!(!v.auto_audio_repair());
            assert_eq!(v.config(cx).model,"gpt-live-transcribe");
            assert_eq!(v.get("memory_model",cx),"gpt-6.1-terra");
            v.prefs.account="work".into();
            assert!(v.auto_audio_repair());
            assert_eq!(v.astra_backend(),None);
            v.prefs.account="personal".into();
            v.begin_session();
            v.recording=true;
            v.prefs.analysis=true;
            v.prefs.auto_notes=true;
            let text="[00:01] Ada · One\n[00:02] Ada · Two\n[00:03] Ada · Three";
            let mut rows=crate::store::TranscriptTurn::legacy(text);
            v.update_captions(text.into(),rows.clone(),cx);
            v.session.hint_due=None;
            v.last_analysis=v.transcript.clone();
            v.topics.memory=serde_json::json!({"spoken_notes":[{"turn_id":rows[0].turn_id},{"turn_id":rows[2].turn_id}]});
            let mut edited=text.to_owned();
            for (i,new) in [(0,"Won"),(1,"Too"),(2,"Tree")] {
                let r=&mut rows[i];
                edited=edited.replace(&r.raw_text,new);
                r.display_text=new.into();
                r.correction=Some(crate::store::Correction{heard:r.raw_text.clone(),likely:new.into(),source:"repair".into(),reason:"astra".into(),confidence:1.,vocabulary:false});
                v.update_captions(edited.clone(),rows.clone(),cx);
            }
            let ids=[rows[0].turn_id,rows[2].turn_id];
            assert_eq!(v.session.repair_rechecks,ids);
            assert!(v.session.hint_due.is_none());
            v.automate(std::time::Duration::ZERO,w,cx);
            assert!(v.session.recheck_batch.is_empty());
            assert!(!v.streams.contains_key("memory"));
            // This fixture resumes a saved meeting, so measure silence from
            // the caption update, not from the start of the first segment.
            let last = v.session.latest_change_ms;
            v.meter=serde_json::json!({"ms":last+9_999,"preview":""});
            v.automate(std::time::Duration::ZERO,w,cx);
            assert!(v.session.recheck_batch.is_empty());
            v.meter=serde_json::json!({"ms":last+11_000,"preview":"new speech"});
            v.automate(std::time::Duration::ZERO,w,cx);
            assert!(v.session.recheck_batch.is_empty());
            v.meter["preview"]=serde_json::json!("");
            v.session.next_live_recheck_ms=last+12_000;
            v.automate(std::time::Duration::ZERO,w,cx);
            assert!(v.session.recheck_batch.is_empty());
            v.meter["ms"]=serde_json::json!(last+12_000);
            v.automate(std::time::Duration::ZERO,w,cx);
            assert_eq!(v.session.next_live_recheck_ms,last+102_000);
            assert_eq!(v.session.recheck_batch,ids);
            assert!(v.streams.contains_key("memory"));
            assert!(!v.session.pending_repair);
        });
    });
}

#[gpui_kit::test]
fn astra_after_stop_is_profile_specific_and_preserves_live_settings(cx: &mut TestAppContext) {
    use crate::quality::AstraBackend;
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.ui.show(Page::Models);
            v.prefs.account = "personal".into();
            v.accounts["personal"] = serde_json::json!(["Windows", "", ""]);
            v.prefs.analysis = false;
            assert_eq!(v.astra_backend(), None);
            let before = v.config(cx);
            v.click(A::AstraAfterStop("api".into()), w, cx);
            assert_eq!(v.astra_backend(), Some(AstraBackend::Api));
            v.click(A::AstraAfterStop("off".into()), w, cx);
            v.accounts["personal"] = serde_json::json!(["", "", ""]);
            v.click(A::AstraAfterStop("codex".into()), w, cx);
            assert_eq!(v.astra_backend(), Some(AstraBackend::Codex));
            assert!(!v.prefs.astra_after_stop["personal"]);
            assert_eq!(v.config(cx).model, before.model);
            v.prefs.account = "work".into();
            assert_eq!(v.astra_backend(), None);
            v.prefs.account = "personal".into();
            v.recording = true;
            v.begin_session();
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find("choose-AstraAfterStop(\"\")").disabled(), Some(true));
        entity.update(cx, |v, cx| {
            v.click(A::AstraAfterStop("off".into()), w, cx);
            assert_eq!(v.astra_backend(), Some(AstraBackend::Codex));
            assert!(v.session.pending_astra.is_none());
            v.recording = false;
            v.session.pending_astra = v.astra_backend();
            v.session.finishing = true;
            v.automate(std::time::Duration::ZERO, w, cx);
            assert!(v.session.pending_astra.is_none());
            assert_eq!(
                v.busy,
                Some(super::tr(
                    "Transcribing with Astra…",
                    "Transkrypcja z Astrą…"
                ))
            );
        });
    });
}

#[gpui_kit::test]
fn speaker_settings_explain_the_recording_lock(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        for (recording, paused) in [(true, false), (true, true), (false, false)] {
            entity.update(cx, |v, cx| {
                v.ui.show(Page::Models);
                v.accounts["voices"] = serde_json::json!(true);
                v.recording = recording;
                v.paused = paused;
                cx.notify();
            });
            w.render_frame(cx);
            assert_eq!(
                w.find_all("speaker-settings-locked").len(),
                usize::from(recording)
            );
            for id in ["Teams", "Toggle(Voices)", "Pair"] {
                assert_eq!(w.find(id).disabled() == Some(true), recording);
            }
        }
    });
}

#[gpui_kit::test]
fn short_time_followup_survives_asr_punctuation(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, _, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.begin_session();
            for phrase in [
                "O szesnastej?",
                "O, szesnastej.",
                "At 16:00.",
                "At 4 PM tomorrow.",
                "Dzięki.",
                "Danke.",
                "Děkuji.",
            ] {
                v.captions("[00:02] Ja · Tak,".into(), cx);
                assert!(!v.session.urgent);
                v.captions(format!("[00:02] Ja · Tak,\n[00:04] Ada · {phrase}"), cx);
                assert_eq!(v.session.urgent, phrase.ends_with('?'), "{phrase}");
                assert_eq!(v.session.hint_due, Some(v.ms() + v.prefs.turn_delay()));
                v.captions(
                    format!("[00:02] Ja · Tak,\n[00:04] Ada · {phrase}\n[00:06] Ja · {phrase}"),
                    cx,
                );
                assert!(!v.session.urgent);
            }
        })
    });
}

// Opt-in real-time replay using the same two recognition lanes and GPUI
// publication path as recording. The input folder contains synthetic WAVs.
#[gpui_kit::test]
#[ignore = "uses the personal OpenAI profile and synthetic Polish audio"]
fn polish_hint_replay(cx: &mut TestAppContext) {
    use crate::live;
    use serde_json::json;
    use std::time::{Duration, Instant};
    let folder = std::path::PathBuf::from(std::env::var_os("MINUTA_SYNTHETIC_DIR").unwrap());
    let hint_model =
        std::env::var("MINUTA_REPLAY_HINT_MODEL").unwrap_or_else(|_| "gpt-6.1-terra".into());
    let mut latencies = vec![];
    let mut missing = vec![];
    for name in ["scenario_normal", "scenario_swapped"] {
        let f = Fixture::new(cx, true);
        let mut packets = crate::audio::replay_packets(&folder.join(format!("{name}.wav")))
            .into_iter()
            .peekable();
        let feed = live::Feed::default();
        let dir = cx.update(|cx| f.entity.read(cx).backend.root.join(ID));
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.captions(String::new(), cx);
                v.meter = json!({"ms":0});
                v.recording = true;
                v.prefs.account = "personal".into();
                v.prefs.automatic = true;
                v.prefs.auto_notes = true;
                v.set("memory_model", &hint_model, w, cx);
                v.begin_session();
                v.sampling = true;
            })
        });
        let settings:live::Settings=serde_json::from_value(json!({"account":"personal","model":"gpt-live-transcribe","languages":["pl","en"],"delay":"minimal","keywords":[],"context":"","adaptive":true})).unwrap();
        let lanes = live::open(&settings, true, true, Instant::now()).unwrap();
        let (additions, receiver) = tokio::sync::mpsc::unbounded_channel();
        additions.send(lanes).unwrap();
        let (_settings, updates) = tokio::sync::watch::channel(settings);
        let (tx, rx) = std::sync::mpsc::sync_channel(100);
        let worker = f.rt.spawn(live::run(
            receiver,
            rx.into(),
            feed.clone(),
            dir,
            updates,
            Default::default(),
            None,
        ));
        let start = Instant::now();
        let mut revision = 0;
        let mut seen = std::collections::HashSet::new();
        let mut next = 0;
        let mut displayed = Vec::new();
        let mut last = 0;
        loop {
            let ms = start.elapsed().as_millis() as u64;
            while packets.peek().is_some_and(|p| p.ms + 50 <= ms) {
                let packet = packets.next().unwrap();
                last = packet.ms;
                tx.send(packet).unwrap();
            }
            f.rt.block_on(async {
                tokio::time::sleep(Duration::from_millis(12)).await;
            });
            cx.run_until_parked();
            if ms < next {
                continue;
            }
            next = ms + 125;
            f.run(cx, |entity, w, cx| {
                entity.update(cx, |v, cx| {
                    let c = feed.lock().unwrap();
                    assert!(c.warning().is_none(), "{:?}", c.warning());
                    v.meter = json!({"ms":ms,"preview":c.preview(),"interrupted":c.interrupted()});
                    if c.revision != revision {
                        revision = c.revision;
                        v.update_captions(c.transcript(), c.turns(), cx);
                        println!(
                            "{name} {ms} ASR {:?}",
                            v.lines.iter().rev().take(2).collect::<Vec<_>>()
                        );
                    }
                    drop(c);
                    v.tick(w, cx);
                    assert!(
                        v.session.failed.is_empty(),
                        "{:?} {}",
                        v.session.failed,
                        v.message
                    );
                });
                w.render_frame(cx);
                for h in entity.read(cx).hints.iter().filter(|h| !h.hidden) {
                    if seen.insert(h.hint_id) {
                        let at = start.elapsed().as_millis() as u64;
                        displayed.push(at);
                        println!("{name} {at} VISIBLE {}", h.text);
                    }
                }
            });
            if packets.peek().is_none()
                && (ms > last + 10000 || cx.update(|cx| f.entity.read(cx).streams.is_empty()))
            {
                break;
            }
        }
        drop(tx);
        f.rt.block_on(worker).unwrap();
        let dir = cx.update(|cx| f.entity.read(cx).backend.root.join(ID));
        println!(
            "{name} LIVE {}",
            serde_json::to_string(&crate::costs::Report::load(&dir)).unwrap()
        );
        crate::diagnostics::flush();
        for row in std::fs::read_to_string(dir.join("app.log"))
            .unwrap()
            .lines()
        {
            if row.contains("responses_ws") || row.contains("hint_lifecycle") {
                println!("{row}");
            }
        }
        let truth: serde_json::Value =
            serde_json::from_slice(&std::fs::read(folder.join("ground_truth.json")).unwrap())
                .unwrap();
        let events = truth[name]["events"].as_array().unwrap();
        for (i, event) in events
            .iter()
            .enumerate()
            .filter(|(_, e)| e["expect_hint"] == true)
        {
            let end = event["end_ms"].as_u64().unwrap();
            let next = events
                .get(i + 1)
                .and_then(|e| e["start_ms"].as_u64())
                .unwrap_or(u64::MAX);
            let delay = displayed
                .iter()
                .find(|&&ms| ms >= end && ms < next)
                .map(|ms| ms - end);
            println!("{name} {} latency_ms={delay:?}", event["id"]);
            if let Some(ms) = delay {
                latencies.push(ms);
            } else {
                missing.push(format!("{name} {}", event["id"]));
            }
        }
        for e in events
            .iter()
            .filter(|e| e["overlap"] == true || e["kind"] == "kamil_self_question")
        {
            let start = e["start_ms"].as_u64().unwrap();
            let end = e["end_ms"].as_u64().unwrap() + 4000;
            assert!(
                !displayed.iter().any(|&at| (start..end).contains(&at)),
                "unexpected hint during {}",
                e["id"]
            );
        }
        let c = feed.lock().unwrap();
        assert!(
            !c.lines
                .iter()
                .any(|(&(_, source), s)| source == 0 && s.contains("dostępu"))
        );
        assert!(!seen.is_empty());
    }
    assert!(missing.is_empty(), "missing expected hints: {missing:?}");
    latencies.sort_unstable();
    println!(
        "{} expected hints, median {} ms",
        latencies.len(),
        latencies[latencies.len() / 2]
    );
    assert!(latencies[latencies.len() / 2] < 2000);
}

#[test]
#[ignore = "checks runtimes beside a portable build using MINUTA_TEST_HOME"]
fn portable_speech_runtimes() {
    crate::whisper::check().unwrap();
    if std::env::var_os("MINUTA_EXPECT_COHERE").is_some() {
        crate::cohere::check().unwrap();
    }
    assert!(crate::voices::installed());
    if std::env::var_os("MINUTA_EXPECT_NEMOTRON").is_some() {
        assert!(crate::voices::enhanced());
    }
}

#[tokio::test]
#[ignore = "Local Nemotron and WhisperX replay on disposable copies of MINUTA_SPEAKER_MEETINGS"]
async fn nemotron_meetings() {
    use crate::{ReplyStream, quality::Action, store};
    use std::{fs, time::Instant};
    assert!(crate::voices::enhanced());
    let paths = std::env::var_os("MINUTA_SPEAKER_MEETINGS").unwrap();
    let mut count = 0;
    for src in std::env::split_paths(&paths) {
        let tmp = tempfile::tempdir().unwrap();
        let app = backend(tmp.path().to_owned()).unwrap();
        let meeting = store::read(&src).unwrap();
        let dir = store::folder(tmp.path(), &meeting.id).unwrap();
        fs::create_dir(&dir).unwrap();
        for entry in fs::read_dir(&src).unwrap() {
            let item = entry.unwrap();
            if item.file_type().unwrap().is_file() {
                fs::copy(item.path(), dir.join(item.file_name())).unwrap();
            }
        }
        let doc = store::document(&dir).unwrap();
        let start = Instant::now();
        let stream = || ReplyStream::new(std::sync::mpsc::channel().0);
        let info = crate::quality_check(
            &app,
            meeting.id.clone(),
            doc.transcript.clone(),
            Action::FinishSpeakers,
            None,
            true,
            stream(),
        )
        .await
        .unwrap();
        assert!(info["warning"].is_null(), "{:?}", info["warning"]);
        let saved = store::document(&dir).unwrap();
        assert_eq!(doc.turns.len(), saved.turns.len());
        let mut splits = 0;
        for (old, new) in doc.turns.iter().zip(&saved.turns) {
            let mut plain = new.clone();
            plain.dialogue = old.dialogue.clone();
            assert_eq!(old, &plain);
            if !new.dialogue.is_empty() {
                splits += 1;
                assert_eq!(
                    new.dialogue
                        .iter()
                        .map(|p| p.text.as_str())
                        .collect::<String>(),
                    old.visible()
                );
            }
        }
        let expanded = store::dialogue(&saved.transcript, &saved.turns);
        let labels = expanded
            .lines()
            .map(|l| split_line(l).1)
            .filter(|s| s.ends_with(" (?)"))
            .collect::<std::collections::BTreeSet<_>>();
        let material = store::final_material(&dir, &saved, &[]).unwrap();
        assert!(material.contains(crate::live::meeting_speech(&expanded).as_ref()));
        println!(
            "{} {:.2}s {} turns -> {} lines, {} split, {} voices",
            meeting.id,
            start.elapsed().as_secs_f64(),
            saved.turns.len(),
            expanded.lines().count(),
            splits,
            labels.len()
        );
        if meeting.id == "20261228195809649" {
            assert_eq!(labels.len(), 3);
            let parts = &saved.turns[16].dialogue;
            let speaker = |word: &str| {
                parts
                    .iter()
                    .find(|p| p.text.contains(word))
                    .unwrap()
                    .speaker
                    .clone()
            };
            let x = speaker("Should I");
            let y = speaker("Yes,");
            let z = speaker("gonna do it too");
            assert!(x != y && y != z && x != z);
            assert_eq!(speaker("Okay,"), x);
            assert_eq!(speaker("skim thing"), y);
            assert_eq!(speaker("But then"), x);
            let md = fs::read_to_string(dir.join("Minuta.md")).unwrap();
            assert!(md.contains(&format!("{y} · Yes,")));
            assert!(md.contains(&format!("{z} · I'm gonna do it too.")));
        }
        if meeting.id == "20261221013522000" {
            let parts = saved
                .turns
                .iter()
                .map(|r| &r.dialogue)
                .find(|parts| parts.iter().any(|p| p.text.contains("tysięcy lat temu")))
                .unwrap();
            let in_part = |quote: &str| {
                parts
                    .iter()
                    .find(|p| p.text.contains(quote))
                    .unwrap()
                    .speaker
                    .clone()
            };
            assert_ne!(in_part("tysięcy lat temu"), in_part("Można powiedzieć"));
            assert_eq!(in_part("tysięcy lat temu"), in_part("Czy"));
        }
        if meeting.id == "20261221155436219" {
            assert_eq!(labels.len(), 2);
            assert!(splits > 0);
            assert!(saved.turns.iter().any(|r| {
                r.dialogue
                    .iter()
                    .any(|p| p.text.trim().starts_with("Dokładnie"))
            }));
        }
        if matches!(
            meeting.id.as_str(),
            "20261228175158615" | "20261227174614532"
        ) {
            assert_eq!(labels.len(), 1);
            assert_eq!(splits, 0);
        }
        if saved.turns != doc.turns || saved.transcript != doc.transcript {
            crate::quality_check(
                &app,
                meeting.id.clone(),
                saved.transcript,
                Action::Undo,
                None,
                false,
                stream(),
            )
            .await
            .unwrap();
            let undo = store::document(&dir).unwrap();
            assert_eq!(undo.transcript, doc.transcript);
            assert_eq!(undo.turns, doc.turns);
        }
        count += 1;
    }
    assert!(count > 0);
}

fn device_list(mics: &[&str], outputs: &[&str]) -> crate::audio::Inventory {
    crate::audio::Inventory {
        channels: [mics, outputs].map(|group| {
            group
                .iter()
                .map(|name| crate::audio::Device {
                    id: (*name).into(),
                    name: (*name).into(),
                })
                .collect()
        }),
        defaults: [mics, outputs].map(|group| group.first().map(|v| (*v).to_owned())),
    }
}

#[test]
fn legacy_device_selection_falls_back_and_remembers_offline_ranks() {
    use super::devices::choices;
    let mut prefs:Preferences=serde_json::from_value(serde_json::json!({"ids":["default-mic","default-output","desk","wasapi:{0.0.0.00000000}.{missing}","desk"]})).unwrap();
    let mut list = device_list(&["desk", "webcam"], &["speakers", "monitor"]);
    prefs.sync_audio(&list);
    assert_eq!(choices(&prefs.audio, &list)[0], ["desk", "webcam"]);
    assert_eq!(choices(&prefs.audio, &list)[1], ["speakers", "monitor"]);
    list.defaults[1] = Some("monitor".into());
    assert_eq!(choices(&prefs.audio, &list)[1], ["monitor", "speakers"]);
    let mut one: Preferences =
        serde_json::from_value(serde_json::json!({"ids":["wasapi:{0.0.0.00000000}.{missing}"]}))
            .unwrap();
    one.sync_audio(&list);
    assert!(!one.audio[0].enabled);
    assert!(choices(&one.audio, &list)[0].is_empty());
    assert_eq!(choices(&one.audio, &list)[1], ["speakers", "monitor"]);
    let back = device_list(
        &["desk"],
        &["speakers", "wasapi:{0.0.0.00000000}.{missing}"],
    );
    assert_eq!(
        choices(&one.audio, &back)[1][0],
        "wasapi:{0.0.0.00000000}.{missing}"
    );
    assert!(
        choices(&one.audio, &Default::default())
            .iter()
            .all(Vec::is_empty)
    );
}

#[gpui_kit::test]
fn audio_drag_rank_fallback_reconnect_and_reset(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        let list = device_list(&["desk", "usb"], &["speakers"]);
        entity.update(cx, |v, cx| {
            v.prefs.audio = Default::default();
            v.inventory(list.clone());
            v.ui.show(Page::Audio);
            cx.notify();
        });
        w.render_frame(cx);
        w.drag_to(("drag-mic", 1usize), ("drag-mic", 0usize), cx);
        w.render_frame(cx);
        assert_eq!(
            entity.read(cx).audio_routes(),
            [Some("usb".into()), Some("speakers".into())]
        );
        let saved = Preferences::load(&entity.read(cx).backend.root).unwrap();
        assert_eq!(saved.audio[0].order[0].id, "usb");
        assert!(!saved.audio[0].windows_first);
        entity.update(cx, |v, cx| {
            v.inventory(device_list(&["desk"], &["headset", "speakers"]));
            cx.notify();
        });
        w.render_frame(cx);
        assert!(
            w.find(("input-priority", 0usize))
                .label()
                .unwrap()
                .contains("Offline")
        );
        assert_eq!(
            entity.read(cx).audio_routes(),
            [Some("desk".into()), Some("headset".into())]
        );
        entity.update(cx, |v, cx| {
            v.inventory(list);
            cx.notify();
        });
        assert_eq!(entity.read(cx).audio_routes()[0].as_deref(), Some("usb"));
        w.render_frame(cx);
        w.click("WindowsAudio(0)", cx);
        assert_eq!(entity.read(cx).audio_routes()[0].as_deref(), Some("desk"));
        w.render_frame(cx);
        w.click(r#"MoveDevice(0, "usb", "desk")"#, cx);
        assert_eq!(entity.read(cx).audio_routes()[0].as_deref(), Some("usb"));
        w.render_frame(cx);
        w.click(("channel", 0usize), cx);
        assert_eq!(
            entity.read(cx).audio_routes(),
            [None, Some("speakers".into())]
        );
    });
}

#[test]
#[ignore = "reads an archived mixed meeting via MINUTA_COMMENTARY_DIR"]
fn commentary_recording_replay() {
    let path = std::path::PathBuf::from(std::env::var_os("MINUTA_COMMENTARY_DIR").unwrap());
    let text = std::fs::read_to_string(path.join("transcript.txt")).unwrap();
    let rows = crate::store::load_turns(&path, &text).unwrap();
    let mut state = crate::store::MeetingTopics::default();
    let mut highlights = vec![];
    for source in 0..2 {
        let r = rows
            .iter()
            .find(|r| {
                r.span
                    .is_some_and(|s| s.source == source && s.start >= 475000)
                    && r.visible().split_whitespace().count() > 10
            })
            .unwrap();
        highlights.push(serde_json::json!({"title":format!("Subject {source}"),"kind":"observation","turn_id":r.turn_id,"text":r.visible(),"quote":r.raw_text.split_whitespace().next().unwrap()}));
    }
    let data = serde_json::json!({"phase":"discussion","changes":highlights});
    super::assistant::merge_memory(
        &mut state,
        &text,
        &rows,
        &data.to_string(),
        0..rows.len(),
        super::assistant::MemoryContext {
            live: None,
            before: &[],
            active: &[],
            notes: Some(""),
        },
    )
    .unwrap();
    assert_eq!(state.topics.len(), 2);
    let mut live = vec![];
    for i in 0..2 {
        let raw = serde_json::json!({"kind":"ask","topic":state.topics[i].fields["id"],"text":format!("What is the next step for subject {i}?")});
        super::hints::HintRun::default().publish(&raw.to_string(), &mut state, &mut live, 100);
    }
    assert_eq!(live.len(), 2);
}

#[gpui_kit::test]
fn chatgpt_plan_covers_analysis_but_never_audio(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.prefs.account = "personal".into();
            v.prefs.analysis = true;
            v.accounts = serde_json::json!({
                "personal":["","",""],"whisper":true,
                "chatgpt":{"personal":{"allowed":true,"plan":true}}
            });
            v.set("speech", "whisper", w, cx);
            for field in super::settings::MODELS.into_iter().skip(1) {
                v.set(field, "gpt-6.1-sol", w, cx)
            }
            assert_eq!(v.configured_services().collect::<Vec<_>>(), ["openai"]);
            assert_eq!(v.needs(cx), None);
            v.set("speech", "gpt-transcribe", w, cx);
            assert!(v.needs(cx).unwrap().contains("OpenAI"));
            v.set("speech", "whisper", w, cx);
            v.accounts["chatgpt"]["personal"]["allowed"] = false.into();
            assert!(v.needs(cx).is_some());
            v.accounts["personal"][0] = "Windows".into();
            assert!(v.needs(cx).is_some());
            v.accounts["chatgpt"]["personal"]["plan"] = false.into();
            assert_eq!(v.needs(cx), None);
            v.click(A::Panel(Page::Keys), w, cx);
        });
        w.render_frame(cx);
        w.click("ChatLogin(false)", cx);
        assert!(entity.read(cx).ui.login_cancel.is_some());
        w.render_frame(cx);
        w.click("CancelLogin", cx);
    });
    f.settle(cx);
    assert!(cx.update(|cx| f.entity.read(cx).idle()));
}

#[gpui_kit::test]
fn audio_processing_controls_persist_and_switch_live(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.prefs.audio = Default::default();
            v.inventory(device_list(&["desk"], &["speakers"]));
            v.set("speech", "gpt-live-transcribe", w, cx);
            v.ui.show(Page::Audio);
            cx.notify();
        });
        w.render_frame(cx);
        // Defaults: echo suppression on, detect quiet speech on, mic boost off, noise reduction off.
        assert!(entity.read(cx).prefs.echo_suppression);
        assert!(entity.read(cx).prefs.adaptive);
        assert!(!entity.read(cx).prefs.mic_boost);
        assert_eq!(
            entity.read(cx).prefs.noise_reduction,
            crate::live::NoiseReduction::Off
        );
        assert!(
            entity
                .read(cx)
                .backend
                .echo
                .load(std::sync::atomic::Ordering::Relaxed)
        );
        // Toggle controls before recording and verify persistence.
        w.click("EchoSuppression", cx);
        w.click("NoiseReduction(NearField)", cx);
        w.click("MicBoost", cx);
        w.click("Adaptive", cx);
        w.render_frame(cx);
        let saved = Preferences::load(&entity.read(cx).backend.root).unwrap();
        assert!(!saved.echo_suppression);
        assert_eq!(
            saved.noise_reduction,
            crate::live::NoiseReduction::NearField
        );
        assert!(saved.mic_boost);
        assert!(!saved.adaptive);
        assert!(
            !entity
                .read(cx)
                .backend
                .echo
                .load(std::sync::atomic::Ordering::Relaxed)
        );
        // While recording: echo suppression stays live and shows the missing-channel hint
        // when only one channel is active, while Detect quiet speech stays locked.
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.devices.active = [Some("desk".into()), None];
            cx.notify();
        });
        w.render_frame(cx);
        w.click("EchoSuppression", cx);
        w.click("Adaptive", cx);
        w.render_frame(cx);
        assert!(entity.read(cx).prefs.echo_suppression);
        assert!(
            entity
                .read(cx)
                .backend
                .echo
                .load(std::sync::atomic::Ordering::Relaxed)
        );
        assert!(!entity.read(cx).prefs.adaptive);
        assert_eq!(
            w.find("echo-status").label(),
            Some("Needs both microphone and computer audio.")
        );
        entity.update(cx, |v, cx| {
            v.recording = false;
            cx.notify();
        });
        // Check model-specific visibility: Whisper hides OpenAI-only noise reduction and mic boost.
        entity.update(cx, |v, cx| {
            v.set("speech", "whisper", w, cx);
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all("EchoSuppression").len() == 1);
        assert!(w.find_all("Adaptive").len() == 1);
        assert!(w.find_all("MicBoost").is_empty());
        assert!(w.find_all("NoiseReduction(NearField)").is_empty());
        // Gemini hides Detect quiet speech, MicBoost, and NoiseReduction but keeps EchoSuppression.
        entity.update(cx, |v, cx| {
            v.set("speech", "gemini-transcribe-live-1", w, cx);
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all("EchoSuppression").len() == 1);
        assert!(w.find_all("Adaptive").is_empty());
        assert!(w.find_all("MicBoost").is_empty());
        assert!(w.find_all("NoiseReduction(NearField)").is_empty());
        // Legacy preferences JSON without new fields loads with safe defaults.
        let legacy: Preferences = serde_json::from_str(r#"{"adaptive":true}"#).unwrap();
        assert!(legacy.echo_suppression);
        assert!(!legacy.mic_boost);
        assert_eq!(legacy.noise_reduction, crate::live::NoiseReduction::Off);
        assert!(legacy.adaptive);
    });
}

#[test]
fn dbfs_speech_meter() {
    assert_eq!(super::meeting::meter_width(0., 0.), 0.);
    assert!((super::meeting::meter_width(0.08, 0.) - 0.634).abs() < 0.002);
    assert_eq!(super::meeting::meter_width(1., 0.), 1.);
    assert_eq!(super::meeting::meter_width(2., 0.), 1.);
    assert_eq!(super::meeting::meter_width(0., 1.), 0.9);
}

#[gpui_kit::test]
fn latency_menu_matches_live_and_finishing_states(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.set("speech", "gpt-live-transcribe", w, cx);
            assert!(v.delay_enabled(cx));
            v.recording = true;
            assert!(v.delay_enabled(cx));
            v.set("speech", "gemini-transcribe-live-1", w, cx);
            assert!(!v.delay_enabled(cx));
            v.recording = false;
            v.set("speech", "gpt-live-transcribe", w, cx);
            v.session.finishing = true;
            assert!(!v.delay_enabled(cx));
        })
    });
}

#[gpui_kit::test]
fn live_cadence_and_model_switch(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.prefs.account = "personal".into();
            v.recording = true;
            v.begin_session();
            assert_eq!(Preferences::default().cadence, "fast");
            assert_eq!(v.prefs.compact_at, 272_000);
            v.click(A::CompactAt("64000".into()), w, cx);
            assert_eq!(
                Preferences::load(&v.backend.root).unwrap().compact_at,
                64_000
            );
            assert_eq!(v.get("delay", cx), "minimal");
            v.prefs.cadence = "balanced".into();
            v.session.hint_due = Some(v.ms() + 900);
            v.click(A::Cadence("fast".into()), w, cx);
            assert_eq!(v.session.hint_due, Some(v.ms()));
            assert_eq!(v.prefs.pace(5000), 2500);
            assert_eq!(Preferences::load(&v.backend.root).unwrap().cadence, "fast");
            v.click(A::Cadence("economy".into()), w, cx);
            assert_eq!(v.session.hint_due, Some(v.ms() + 1800));
            assert_eq!(v.prefs.pace(900), 1800);
            {
                let field = "memory_model";
                v.ui.picker = field.into();
                v.ui.filter = "analysis".into();
                v.set(field, "gpt-6.1-terra", w, cx);
                v.models.insert("gemini-4-helium".into(), "analysis");
                v.accounts["personal"] = serde_json::json!(["key", "key", ""]);
                v.session.failed.push(field.trim_end_matches("_model"));
                v.click(A::Choose("gemini-4-helium".into()), w, cx);
                assert_eq!(v.get(field, cx), "gemini-4-helium");
                assert!(!v.session.failed.contains(&field.trim_end_matches("_model")));
            }
        })
    });
}

#[gpui_kit::test]
fn dated_speech_models_are_grouped(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, _, cx| {
        entity.update(cx, |v, cx| {
            v.prefs.account = "personal".into();
            v.accounts = serde_json::json!({"personal":["ok","ok",""]});
            v.ui.picker = "browse".into();
            v.ui.filter = "speech".into();
            for id in [
                "gpt-4o-mini-transcribe",
                "gpt-4o-mini-transcribe-2025-03-20",
                "gemini-transcribe-live-1",
                "gemini-3.5-transcribe-live",
            ] {
                v.models.insert(id.into(), "speech");
            }
            let rows = v.model_choices(cx);
            assert_eq!(rows.last().unwrap().2, 100);
            assert_eq!(rows.iter().filter(|v| v.2 == 100).count(), 1);
            for id in ["gemini-transcribe-live-1", "gemini-3.5-transcribe-live"] {
                assert!(crate::catalog::audio_rate(id).is_some());
            }
        })
    });
}

#[test]
fn conversation_content_is_model_classified() {
    // Parse Rust tokens so comments, formatting and raw strings cannot hide a
    // constructor. These are protocol values and UI field names, never speech.
    use proc_macro2::{Delimiter, TokenStream, TokenTree};
    #[rustfmt::skip]
    const FIELDS:&[&str]=&["question","asked","evidence","known","progress","gaps","kind","focus","role",
        "openai","claude","gemini","openai_key","gemini_key","claude_key","purpose","memory_model","hint_model","memory","hint","title","goal","goal_suggestion","context","pair","manual",
        "topic","speaker","edit","hint_filter","turn_id","text","correct","resegment","attribute","note","suggested_goal",
        "requested","priority","voice_request","interim","direct","commentary","while_listening","local_speaking",
        "reword","dismissed","corrected_turn","corrected_text","original_asr","repairs","affected_entries",
        "board_ops","hint_ops"];
    #[rustfmt::skip]
    const TAGS:&[&str]=&["memory","ask","hint","reply","clarify","challenge","revisit","suggest","remind",
        "waiting","listening","tangent","discussion","return","open","partial","answered","negative","deferred","tentative","unknown",
        "left","up","right","down","md","txt","csv","br","cr","Ja","Rozmówcy","ru","uk","be","sr","bg","mk","kk","mn","ky","tg","reinterpret","repair","proofread",
        "turn/start","turn/started","item/started","item/completed","commandExecution","fileChange","mcpToolCall",
        "webSearch","collabAgentToolCall","imageGeneration"];
    fn string(token: &TokenTree) -> Option<String> {
        let TokenTree::Literal(l) = token else {
            return None;
        };
        let raw = l.to_string();
        raw.get(raw.find('"')? + 1..raw.rfind('"')?)
            .map(str::to_owned)
    }
    fn inspect(stream: TokenStream) -> Result<(), String> {
        let tokens: Vec<_> = stream.into_iter().collect();
        for (i, t) in tokens.iter().enumerate() {
            let prev = |n| {
                i.checked_sub(n)
                    .map(|p| tokens[p].to_string())
                    .unwrap_or_default()
            };
            if let TokenTree::Ident(name) = t
                && matches!(
                    name.to_string().as_str(),
                    "Regex" | "RegexSet" | "RegexBuilder" | "regex" | "fancy_regex"
                )
            {
                return Err(name.to_string());
            }
            if let Some(lit) = string(t) {
                let alternative = (prev(1) == "|" && i >= 2 && string(&tokens[i - 2]).is_some())
                    || (tokens.get(i + 1).is_some_and(|p| p.to_string() == "|")
                        && tokens.get(i + 2).and_then(string).is_some());
                if lit.contains('|') || (alternative && !TAGS.contains(&lit.as_str())) {
                    return Err(lit);
                }
            }
            if let TokenTree::Group(g) = t {
                if prev(2) == "mod" && prev(1) == "tests" {
                    continue;
                }
                let inside = g.stream();
                let fields: Vec<_> = inside
                    .clone()
                    .into_iter()
                    .filter_map(|t| string(&t))
                    .collect();
                if g.delimiter() == Delimiter::Bracket
                    && fields.len() > 1
                    && !fields.iter().all(|k| FIELDS.contains(&k.as_str()))
                {
                    return Err(format!("{fields:?}"));
                }
                if matches!(
                    prev(1).as_str(),
                    "starts_with"
                        | "ends_with"
                        | "contains"
                        | "strip_prefix"
                        | "strip_suffix"
                        | "eq_ignore_ascii_case"
                        | "split"
                ) {
                    for s in fields {
                        if s.chars().any(char::is_alphabetic)
                            && !matches!(
                                s.as_str(),
                                "Ja · "
                                    | "gemini-"
                                    | "gpt-"
                                    | "_prompt"
                                    | "am"
                                    | "pm"
                                    | "_model"
                                    | "_id"
                                    | "_ids"
                                    | "\\r\\n"
                                    | "memory"
                                    | "hint"
                            )
                        {
                            return Err(format!("{}({s})", prev(1)));
                        }
                    }
                }
                inspect(inside)?;
            }
        }
        Ok(())
    }
    fn region<'a>(source: &'a str, start: &str, end: &str) -> &'a str {
        let start = source.find(start).unwrap();
        source[start..].split_once(end).unwrap().0
    }
    let live = include_str!("../live.rs");
    let quality = include_str!("../quality.rs");
    let store = include_str!("../store.rs");
    for (file, source) in [
        ("live metrics", include_str!("metrics.rs")),
        (
            "lag labels",
            region(
                include_str!("resources.rs"),
                "pub(super) fn lag_label(",
                "pub(super) fn t(",
            ),
        ),
        ("draft coverage", include_str!("drafts.rs")),
        (
            "writer check",
            region(
                include_str!("../main.rs"),
                "fn correct_words(",
                "fn rename_meeting(",
            ),
        ),
        (
            "live speaker assignments",
            include_str!("../live/attribution.rs"),
        ),
        (
            "voice alignment jobs",
            region(
                include_str!("../voices/turns.rs"),
                "fn next_job(",
                "fn compare_turns(",
            ),
        ),
        (
            "voice rescore",
            region(
                include_str!("../voices.rs"),
                "fn revise(",
                "fn apply_update(",
            ),
        ),
        (
            "live speaker rows",
            region(live, "pub fn turns(&self)", "fn observe_mute("),
        ),
        (
            "live caption write",
            region(live, "pub fn correct_words(", "#[cfg(test)]"),
        ),
        (
            "live speaker lock",
            region(live, "pub fn correct(", "pub(crate) fn checkpoint("),
        ),
        (
            "live speaker patch",
            region(live, "fn amend(", "impl Captions {"),
        ),
        (
            "live speaker labels",
            region(live, "pub(crate) fn remote_name(", "fn mixed_turn("),
        ),
        (
            "saved speaker edits",
            region(store, "pub fn correct_saved(", "fn manual_section("),
        ),
        (
            "original transcript",
            region(store, "pub fn physical_text", "pub fn keep_original("),
        ),
        (
            "recovered edits",
            region(quality, "fn before_presentation(", "fn render("),
        ),
        (
            "archive edits",
            region(quality, "fn before_live_corrections(", "fn save("),
        ),
        (
            "recording capture",
            region(
                quality,
                "archive.undo = archive.before_live_corrections(",
                "archive.save(dir)",
            ),
        ),
        ("board", include_str!("board.rs")),
        ("hints", include_str!("hints.rs")),
        ("assistant", include_str!("assistant.rs")),
        ("conversation", include_str!("conversation.rs")),
        ("actions", include_str!("actions.rs")),
        ("workspace", include_str!("workspace.rs")),
        ("delta", include_str!("delta.rs")),
        ("agent mode", include_str!("agent.rs")),
        ("agent thread", include_str!("../quality/astra_agent.rs")),
        ("agent questions", include_str!("questions.rs")),
        (
            "agent clips and listener",
            include_str!("../quality/listener.rs")
                .split_once("fn candidates")
                .unwrap()
                .1,
        ),
        ("agent delta", include_str!("../quality/astra_delta.rs")),
        ("agent tools", include_str!("agent_tools.rs")),
        (
            "transcript schema",
            include_str!("agent_tools/spec.rs")
                .split_once("fn transcript()")
                .unwrap()
                .1
                .split_once("fn hint()")
                .unwrap()
                .0,
        ),
        (
            "transcript storage",
            include_str!("../store.rs")
                .split_once("pub struct Attribution")
                .unwrap()
                .1
                .split_once("pub struct Document")
                .unwrap()
                .0,
        ),
        ("agent board", include_str!("agent_tools/board.rs")),
        ("agent hints", include_str!("agent_tools/cues.rs")),
        ("agent note", include_str!("agent_tools/note.rs")),
        (
            "agent transcript",
            include_str!("agent_tools/transcript.rs"),
        ),
        (
            "teams headers",
            include_str!("../teams.rs")
                .split_once("fn clock_suffix")
                .unwrap()
                .1,
        ),
        (
            "reference ranking",
            include_str!("documents.rs")
                .split_once("type Words")
                .unwrap()
                .1
                .split_once("fn jpeg")
                .unwrap()
                .0,
        ),
        ("discovery", include_str!("../discovery.rs")),
    ] {
        if let Err(e) = inspect(source.parse().unwrap()) {
            panic!("{file}: {e} — classify conversation content in the model schema");
        }
    }
    // The remaining production patterns parse file layouts, model IDs or
    // Unicode script families. A new source file must not bypass the guard.
    let mut pending = vec![std::path::PathBuf::from("src")];
    while let Some(dir) = pending.pop() {
        for file in std::fs::read_dir(dir).unwrap() {
            let file = file.unwrap();
            let path = file.path();
            if file.file_type().unwrap().is_dir() {
                pending.push(path);
                continue;
            }
            if path.extension().is_none_or(|s| s != "rs") || path.ends_with("desktop/tests.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path)
                .unwrap()
                .parse::<TokenStream>()
                .unwrap()
                .to_string();
            let allowed = if path.ends_with("desktop/documents.rs")
                || path.ends_with("desktop/settings.rs")
            {
                3
            } else if path.ends_with("src/live.rs") {
                2
            } else {
                0
            };
            assert!(
                source.matches("Regex :: new").count() <= allowed,
                "unexpected regex in {}",
                path.display()
            );
        }
    }
    for bad in [
        r#"Regex :: new("pattern")"#,
        r#"matches!(word,"alpha" | "beta")"#,
        r#"let names=["alpha","beta"];"#,
        r#"text.contains("alpha")"#,
        r#""alpha|beta".split('|')"#,
    ] {
        assert!(inspect(bad.parse().unwrap()).is_err(), "{bad}");
    }
}

#[gpui_kit::test]
fn live_goal_respects_dismissal_and_manual_text(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.recording = true;
            v.begin_session();
            v.topics.memory = serde_json::json!({"suggested_goal":"Choose a train"});
            v.adopt_goal(w, cx).unwrap();
            assert_eq!(v.get("goal", cx), "Choose a train");
            assert_eq!(
                crate::store::topics(&v.backend.root.join(ID)).unwrap().goal,
                "Choose a train"
            );
            v.click(A::DismissGoal, w, cx);
            assert!(v.get("goal", cx).is_empty());
            v.topics.memory["suggested_goal"] = serde_json::json!("Compare fares");
            v.adopt_goal(w, cx).unwrap();
            assert!(v.get("goal", cx).is_empty());
            v.click(A::EditGoal, w, cx);
            v.set("goal_suggestion", "Compare sleeper fares", w, cx);
            v.click(A::UseGoal, w, cx);
            assert_eq!(v.topics.goal, "Compare sleeper fares");
            v.topics.memory["suggested_goal"] = serde_json::json!("Compare prices");
            v.adopt_goal(w, cx).unwrap();
            assert_eq!(v.get("goal", cx), "Compare sleeper fares");
        })
    });
}

#[test]
fn local_profiles_only_reuse_ready_speakers() {
    use super::Mode;
    let ready = serde_json::json!({"live_track":true});
    assert!(Mode::Device.reuse_live_track(&ready) && Mode::Private.reuse_live_track(&ready));
    assert!(!Mode::Custom.reuse_live_track(&ready));
    assert!(!Mode::Device.reuse_live_track(&serde_json::Value::Null));
}

#[tokio::test]
#[ignore = "Synthetic Polish voice command with the personal ChatGPT plan"]
async fn explicit_topic_route_replay() {
    let root = std::path::PathBuf::from(std::env::var_os("MINUTA_PROFILE_ROOT").unwrap());
    assert_eq!(crate::chatgpt::status(&root, "personal")["plan"], true);
    let account = crate::notes::Account {
        root: &root,
        profile: "personal",
    };
    let extra = crate::notes::Extra {
        context: serde_json::json!({"topics":[{"id":"a","title":"Audio cost","status":"open"},{"id":"b","title":"Thinking cost","status":"open"},{"id":"c","title":"Koszt","status":"open"}]}),
        ..Default::default()
    };
    for (route, existing) in [("explicit", true), ("explicit", false), ("", false)] {
        let mut extra = crate::notes::Extra {
            context: extra.context.clone(),
            ..Default::default()
        };
        if !existing {
            extra.context["topics"].as_array_mut().unwrap().pop();
        }
        let result = crate::notes::ask(
            &account,
            "gpt-6.1-terra",
            "voice",
            route,
            "",
            "Minuta, połącz tematy audio cost i thinking cost w jeden temat Koszt.",
            "",
            &extra,
            |_| {},
        )
        .await
        .map_err(crate::notes::Failure::message)
        .unwrap();
        assert!(result.plan);
        let reply = result.text.unwrap();
        println!("Routed synthetic merge: {reply}");
        let intent = Intent::parse(&reply).unwrap();
        assert_eq!(intent.action, VoiceAction::MergeTopics);
        if existing {
            assert_eq!(intent.topic_ids[0], "c");
            assert_eq!(intent.topic_ids.len(), 3);
        } else {
            assert_eq!(intent.topic_ids.len(), 2);
            assert_eq!(intent.text, "Koszt");
        }
    }
}

#[gpui_kit::test]
fn voice_merge_names_both_subjects_and_resolves_only_matching_hints(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx,|entity,w,cx|entity.update(cx,|v,cx|{
        cost_review(v,w,cx);
        let mut h=super::assistant::hint_from(&serde_json::json!({"kind":"suggest","topic":"cost","text":"Combine costs and budget","intent":"combine","operation":"merge_topics","targets":["cost","budget"]})).unwrap();
        super::opportunities::record(&mut v.topics,&mut h,770000,None,super::Stage::Live);
        let i=h.record.unwrap();
        h.pinned=true;
        v.hints.push(h);
        v.persist_pins(cx).unwrap();
        let intent=Intent::parse(r#"{"action":"merge_topics","topic_ids":["budget","cost"],"text":""}"#).unwrap();
        v.execute_voice(intent,w,cx).unwrap();
        assert!(v.topics.topics.iter().any(|t|t.title=="Budget review + Cloud costs"));
        assert_eq!(v.topics.memory["history"][i]["state"],"addressed");
        assert!(v.hints.last().unwrap().hidden);
        assert!(v.topics.memory["pins"].as_array().unwrap().iter().all(|p|p["intent"]!="combine"));
        assert_ne!(v.topics.memory["history"][0]["state"],"addressed");
    }));
}

#[gpui_kit::test]
fn explicit_topic_commands_commit_atomically(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            cost_review(v, w, cx);
            let topics = v.command_topics();
            let merge = || {
                Intent::parse(
                    r#"{"action":"merge_topics","topic_ids":["budget","cost","roll"],"text":"Koszt"}"#,
                )
                .unwrap()
            };
            assert!(v.targets_current(&merge(), &topics));
            let bad = Intent::parse(
                r#"{"action":"merge_topics","topic_ids":["budget","cost","gone"],"text":""}"#,
            )
            .unwrap();
            assert!(!v.targets_current(&bad, &topics));
            assert!(v.execute_voice(bad, w, cx).is_err());
            assert_eq!(v.command_topics(), topics);
            assert_eq!(v.hints[0].topic, "cost");
            v.execute_voice(merge(), w, cx).unwrap();
            assert_eq!(v.hints[0].topic, "budget");
            assert_eq!(v.topics.topics.len(), 1);
            assert!(!v.targets_current(&merge(), &topics));
            assert_eq!(v.topics.topics[0].title, "Koszt");
            let before=v.topics.topics.clone();
            let turns=[serde_json::json!({"index":0,"turn_id":77,"text":"Add storage","speaker":"Ada","time":"00:12"})];
            let update=serde_json::json!({"changes":[{"title":"Budget review","turn_id":77,"quote":"Add storage","text":"Include storage","kind":"observation"}]});
            super::conversation::merge(&mut v.topics,&before,&turns,0..1,&update,Some("")).unwrap();
            assert_eq!(v.topics.topics.len(),1);
            assert!(v.topics.topics[0].related.iter().any(|h|h.text=="Include storage"));
            assert_eq!(
                crate::store::topics(&v.backend.root.join(ID))
                    .unwrap()
                    .topics
                    .len(),
                1
            );
            // Earlier builds accepted this command.
            assert!(
                Intent::parse(r#"{"action":"undo_merge","topic_ids":[],"text":""}"#).is_err()
            );
            for (command, state) in [
                ("cover_topic", "covered"),
                ("defer_topic", "deferred"),
                ("reopen_topic", "open"),
            ] {
                let intent = Intent::parse(
                    &serde_json::json!({"action":command,"topic_ids":["budget"],"text":""})
                        .to_string(),
                )
                .unwrap();
                v.execute_voice(intent, w, cx).unwrap();
                assert!(
                    v.command_topics()
                        .iter()
                        .any(|t| t["id"] == "budget" && t["status"] == state)
                );
            }
        })
    });
}

#[gpui_kit::test]
fn a_split_never_takes_the_id_of_a_removed_topic(cx: &mut TestAppContext) {
    use serde_json::json;
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            let mut live = super::agent_tools::tests::Live::new("[00:01] Ada · Rice and fish");
            let fact = |id: &str, text: &str, quote: &str| json!({"kind":"observation",
                "entry_id":id,"text":text,"turn_id":1,"quote":quote});
            v.topics = serde_json::from_value(json!({"topics":[
                {"id":"item-1","title":"Food","status":"open","automatic_title":true,
                    "related":[fact("e1-0", "Rice", "Rice"), fact("e1-1", "Fish", "fish")]},
                {"id":"item-2","title":"Venue","status":"open"}]}))
            .unwrap();
            v.click(A::DeleteTopic(1), w, cx);
            live.topics = v.topics.clone();
            let base = live.header()["board_rev"].clone();
            let reply = live.call("board_apply", json!({"base_rev":base,"ops":[
                {"op":"split_topic","source_topic_id":"item-1","topics":[
                    {"title":"Rice","entry_ids":["e1-0"]},{"title":"Fish","entry_ids":["e1-1"]}]}]}));
            assert_eq!(reply["status"], "ok", "{reply}");
            v.topics = live.topics;
            v.click(A::UndoTopic, w, cx);
            let ids = v.topics.topics.iter().map(super::board::topic_key);
            let ids = ids.collect::<std::collections::BTreeSet<_>>();
            assert_eq!(v.topics.topics.len(), 3);
            assert_eq!(ids.len(), 3, "{ids:?}");
            assert!(ids.contains("item-2"));
        })
    });
}

#[gpui_kit::test]
fn review_merge_preserves_links_through_save(cx: &mut TestAppContext) {
    use serde_json::json;
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            cost_review(v, w, cx);
            let mut answer = "I can group them.\n<!--minuta-topic:cost|budget-->".to_owned();
            let mut pair = None;
            assert_eq!(
                crate::notes::take_topic(&mut answer, &v.topics.topics, &mut pair).as_deref(),
                Some("budget")
            );
            assert_eq!(answer, "I can group them.");
            let [from, to] = pair.unwrap();
            v.click(A::Merge(from.clone(), to.clone()), w, cx);
            assert_eq!(v.ui.modal, Some(Page::Merge));
            v.click(A::Close, w, cx);
            assert_eq!(v.topics.topics.len(), 3);
            v.click(A::Merge(from, to), w, cx);
        });
        w.render_frame(cx);
        w.click("ApplyMerge", cx);
        entity.update(cx, |v, _| {
            assert_eq!(v.topics.topics.len(), 2, "{}", v.message);
            assert_eq!(v.hints[0].topic, "budget");
            let saved = crate::store::topics(&v.backend.root.join(ID)).unwrap();
            assert_eq!(super::merge::canonical(&saved, "cost"), "budget");
            assert_eq!(
                super::merge::alias(&saved.memory, "cloud costs").as_deref(),
                Some("budget")
            );
            assert_eq!(
                saved.topics[1].fields["timeline"].as_array().unwrap().len(),
                3
            );
            assert!(!json!(saved).to_string().contains("\"merges\""));
            // A private thread keeps its original ID and follows the topic.
            assert_eq!(v.questions[0].topic_id.as_deref(), Some("cost"));
            assert_eq!(super::merge::successor(&v.topics, "cost"), "budget");
        })
    });
}

#[test]
fn experiment_needs_new_evidence_after_reading_time() {
    use serde_json::json;
    let mut state = crate::store::MeetingTopics::default();
    let mut live = vec![];
    let mut run = super::hints::HintRun::default();
    let mut cue = json!({"kind":"suggest","experiment":"reload","intent":"reload","text":"Check after reload"});
    assert_eq!(
        run.publish_items(&[cue.clone()], &mut state, &mut live, 2),
        "shown"
    );
    cue["text"] = json!("Try a reload");
    cue["update"] = json!(0);
    for expected in ["reading", "same_experiment", "update"] {
        let mut run = super::hints::HintRun {
            prior: vec![(live[0].hint_id, live[0].clone())],
            ..Default::default()
        };
        run.publish_items(&[cue.clone()], &mut state, &mut live, 14_000);
        assert_eq!(run.timing.decisions[0].reason, expected);
        live[0].remaining = std::time::Duration::from_secs(2);
        if expected == "same_experiment" {
            cue["development"] = json!("The fix is deployed");
        }
    }
    assert_eq!(live[0].text, "Try a reload");
}
