use super::*;
use crate::desktop::tests::{Fixture, ID};
use gpui_kit::{TestAppContext, test::TestWindowExt};
use std::prelude::v1::test;

const THREAD: &str = "01a2c84f-7d10-7c52-9a41-5be0c1d2e3f4";
const TITLE: &str = "Quarterly database migration and release planning review";

fn at(w: &Window, id: &'static str) -> Bounds<Pixels> {
    // The note repeats the folder action below the header.
    w.find_all(id).first().expect(id).bounds()
}

fn inside(inner: &Bounds<Pixels>, outer: &Bounds<Pixels>) -> bool {
    inner.left() >= outer.left()
        && inner.top() >= outer.top()
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom()
}

fn meeting(v: &mut Desktop, w: &mut Window, cx: &mut Context<Desktop>) {
    v.sidebar = false;
    v.set("title", TITLE, w, cx);
    v.session.tab = Tab::Brief;
    v.summary = "## TL;DR\n\nThe migration moves to Friday.".into();
    v.session.codex_thread = Some(CodexThread {
        id: THREAD.into(),
        cwd: v.backend.root.clone(),
        title: "Minuta".into(),
    });
    v.meter = json!({"ms":419_000,"costs":{"audio_usd":0.5,"llm_usd":1.78,
        "tasks":[{"mode":"memory","input":1000,"cached":965}]}});
    cx.notify();
}

/// Everything in both rows is visible, in order and apart.
fn check_rows(w: &Window, ids: &[&'static str], case: &str) {
    let header = at(w, "saved-header");
    let tabs = at(w, "saved-tab-row");
    assert!(header.size.height <= px(44.), "{case} {header:?}");
    assert!(tabs.size.height <= px(36.), "{case} {tabs:?}");
    assert!(tabs.top() >= header.bottom(), "{case}");
    assert!(tabs.bottom() - header.top() <= px(84.), "{case}");
    let bounds = ids.iter().map(|id| at(w, id)).collect::<Vec<_>>();
    for (id, item) in ids.iter().zip(&bounds) {
        assert!(item.size.width > px(0.), "{case} {id}");
        assert!(inside(item, &header), "{case} {id} {item:?} {header:?}");
    }
    for (pair, names) in bounds.windows(2).zip(ids.windows(2)) {
        assert!(pair[0].right() <= pair[1].left(), "{case} {names:?}");
    }
}

#[test]
fn a_length_never_looks_like_a_time_of_day() {
    for (language, ms, text) in [
        ("en", 0, "0s"),
        ("en", 45_999, "45s"),
        ("en", 60_000, "1m 0s"),
        ("en", 419_000, "6m 59s"),
        ("en", 3_599_000, "59m 59s"),
        ("en", 3_600_000, "1h 0m"),
        ("en", 4_320_000, "1h 12m"),
        ("pl", 45_000, "45 s"),
        ("pl", 419_000, "6m 59s"),
        ("pl", 4_320_000, "1h 12m"),
    ] {
        crate::i18n::set_ui_language(language);
        assert_eq!(resources::duration(ms), text, "{language} {ms}");
    }
    assert_eq!(
        started("20261230195600000", 419_000),
        "30.12.2026 19:56 · 6m 59s"
    );
    crate::i18n::set_ui_language("en");
    assert_eq!(
        started("20261230195600000", 419_000),
        "2026-12-30 19:56 · 6m 59s"
    );
    assert_eq!(started("imported", 45_000), "45s");
}

#[gpui_kit::test]
fn saved_meetings_have_two_rows_at_every_width(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    for (width, height, sidebar, dock) in [
        (1400., 900., false, false),
        (1400., 900., true, true),
        (900., 900., false, false),
        (900., 900., true, false),
        (760., 600., false, true),
        (680., 700., false, false),
        (680., 700., true, false),
        // Headers of 480 px and 400 px, on both sides of each step.
        (560., 700., false, false),
        (559., 700., false, false),
        (480., 700., false, false),
        (479., 700., false, false),
    ] {
        f.resize(cx, width, height);
        f.run(cx, |entity, w, cx| {
            for polish in [false, true] {
                let case = format!("{width} {sidebar} {dock} {polish}");
                entity.update(cx, |v, cx| {
                    crate::i18n::set_ui_language(if polish { "pl" } else { "en" });
                    meeting(v, w, cx);
                    v.sidebar = sidebar;
                    v.ui.remove(Page::Costs);
                    if dock {
                        v.ui.show(Page::Costs);
                    }
                });
                // The dock divider settles on the second frame.
                w.render_frame(cx);
                w.render_frame(cx);
                let both = w.find_all("Theme(true)").len() + w.find_all("Theme(false)").len();
                let theme = if both == 2 || !w.find_all("Theme(true)").is_empty() {
                    "Theme(true)"
                } else {
                    "Theme(false)"
                };
                check_rows(
                    w,
                    &[
                        "Sidebar",
                        "EditTitle",
                        "Folder",
                        "CopyMeetingPath",
                        "OpenThread",
                        "CopyThread",
                        "Start",
                        theme,
                    ],
                    &case,
                );
                let last = if both == 2 { "Theme(false)" } else { theme };
                assert!(inside(&at(w, last), &at(w, "saved-header")), "{case}");
                assert_eq!(at(w, last).right(), at(w, "saved-header").right(), "{case}");
                let header = at(w, "saved-header").size.width;
                if (480. ..=560.).contains(&width) {
                    assert_eq!(header, px(width - 80.), "{case}");
                }
                if !dock {
                    assert_eq!(both, if header >= px(400.) { 2 } else { 1 }, "{case}");
                    let resume = at(w, "Start").size.width;
                    assert_eq!(resume > px(40.), header >= px(480.), "{case} {resume:?}");
                }
                let title = at(w, "toolbar-title");
                assert!(title.size.width >= px(75.), "{case} {title:?}");
                assert_eq!(w.find("toolbar-title").label(), Some(TITLE));
                let files = at(w, "meeting-files");
                for (id, label) in [
                    ("Folder", "Meeting files"),
                    ("CopyMeetingPath", "Copy meeting path"),
                ] {
                    let button = w.within("meeting-files").find(id);
                    assert!(inside(&button.bounds(), &files), "{case} {id}");
                    assert_eq!(button.label(), Some(t(label)));
                }
                let heights =
                    ["meeting-files", "codex-thread", "Start"].map(|id| at(w, id).size.height);
                assert!(heights.iter().all(|h| *h == heights[0]), "{case}");
                // The cost stays pinned to the right edge of the tabs.
                let (row, pill) = (at(w, "saved-tab-row"), at(w, "Bill"));
                assert!(inside(&pill, &row), "{case} {pill:?} {row:?}");
                assert!(row.right() - pill.right() <= px(8.), "{case}");
                assert!(at(w, "Tab(Brief)").right() <= pill.left(), "{case}");
                assert!(at(w, "Tab(Brief)").left() >= row.left(), "{case}");
                // Without a message the note follows the tabs directly.
                assert!(w.find_all("meeting-notice").is_empty());
                assert!(at(w, "brief").top() - row.bottom() <= px(1.), "{case}");
            }
            crate::i18n::set_ui_language("en");
        });
    }
}

#[gpui_kit::test]
fn compact_header_offers_only_the_other_theme(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 479., 700.);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            meeting(v, w, cx);
            v.click(A::Theme(false), w, cx);
        });
        w.render_frame(cx);
        let start = at(w, "Theme(true)");
        for (next, current) in [
            ("Theme(true)", "Theme(false)"),
            ("Theme(false)", "Theme(true)"),
        ] {
            assert!(w.find_all(current).is_empty());
            assert_eq!(at(w, next), start);
            assert_eq!(w.find(next).checked(), Some(false));
            w.click(next, cx);
            w.render_frame(cx);
            assert_eq!(at(w, current), start);
        }
    });
}

#[gpui_kit::test]
fn the_header_names_the_start_and_length(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 900.);
    f.run(cx, |entity, w, cx| {
        for (language, text) in [
            ("en", "2025-01-02 03:04 · 6m 59s"),
            ("pl", "02.01.2025 03:04 · 6m 59s"),
        ] {
            entity.update(cx, |v, cx| {
                crate::i18n::set_ui_language(language);
                meeting(v, w, cx);
            });
            w.render_frame(cx);
            assert_eq!(w.find("meeting-meta").label(), Some(text));
            assert!(at(w, "meeting-meta").left() >= at(w, "EditTitle").right());
            assert!(at(w, "meeting-meta").right() <= at(w, "Folder").left());
        }
        crate::i18n::set_ui_language("en");
    });
    // A tight header gives the space to the title and keeps the rest on hover.
    f.resize(cx, 680., 700.);
    f.run(cx, |_, w, _| {
        assert!(w.find_all("meeting-meta").is_empty());
        let help = w.find("EditTitle").description().unwrap().to_owned();
        assert!(help.contains(TITLE) && help.contains("6m 59s"), "{help}");
    });
}

#[gpui_kit::test]
fn a_title_is_renamed_inside_the_header(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    for (width, height) in [(1400., 900.), (900., 900.), (680., 700.)] {
        f.resize(cx, width, height);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                meeting(v, w, cx);
                v.session.suggested = "Move the migration".into();
            });
            w.render_frame(cx);
            assert!(!entity.read(cx).session.rename);
            assert!(w.find_all("title-editor").is_empty());
            let rows = [at(w, "saved-header"), at(w, "saved-tab-row")];

            w.click("EditTitle", cx);
            w.render_frame(cx);
            check_rows(
                w,
                &["SuggestTitle", "Rename", "CancelTitle", "CopyMeetingPath"],
                &format!("{width}"),
            );
            assert_eq!(rows, [at(w, "saved-header"), at(w, "saved-tab-row")]);
            assert!(at(w, "title_edit").size.width >= px(150.), "{width}");
            assert_eq!(entity.read(cx).get("title_edit", cx), TITLE);
            let field = entity.read(cx).fields["title_edit"].clone();
            assert!(field.read(cx).focus_handle(cx).is_focused(w));

            w.click("SuggestTitle", cx);
            assert_eq!(entity.read(cx).get("title_edit", cx), "Move the migration");
            w.press("escape", cx);
            w.render_frame(cx);
            assert!(w.find_all("title-editor").is_empty());
            assert_eq!(w.find("toolbar-title").label(), Some(TITLE));

            w.click("EditTitle", cx);
            w.render_frame(cx);
            w.click("CancelTitle", cx);
            w.render_frame(cx);
            assert_eq!(w.find("toolbar-title").label(), Some(TITLE));

            // Enter and Save both store the new name.
            for (name, enter) in [("First name", true), ("Second name", false)] {
                w.click("EditTitle", cx);
                entity.update(cx, |v, cx| v.set("title_edit", name, w, cx));
                w.render_frame(cx);
                if enter {
                    w.press("enter", cx);
                } else {
                    w.click("Rename", cx);
                }
                w.render_frame(cx);
                assert!(!entity.read(cx).session.rename);
                assert_eq!(w.find("toolbar-title").label(), Some(name));
                let dir = entity.read(cx).backend.root.join(ID);
                assert_eq!(store::read(&dir).unwrap().title, name);
            }
        });
    }
}

#[gpui_kit::test]
fn the_codex_control_keeps_the_id_in_its_tooltip(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 900.);
    f.run(cx, |entity, w, cx| {
        for (language, open) in [("en", "Open in Codex"), ("pl", "Otwórz w Codex")] {
            entity.update(cx, |v, cx| {
                crate::i18n::set_ui_language(language);
                meeting(v, w, cx);
            });
            w.render_frame(cx);
            let group = at(w, "codex-thread");
            assert!(group.size.width < px(200.), "{group:?}");
            assert_eq!(w.find("OpenThread").label(), Some(open));
            for id in ["OpenThread", "CopyThread"] {
                assert!(inside(&at(w, id), &group));
                let help = w.find(id).description().unwrap().to_owned();
                assert!(help.contains(THREAD), "{help}");
            }
        }
        crate::i18n::set_ui_language("en");
        w.click("CopyThread", cx);
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some(THREAD)
        );
        entity.update(cx, |v, cx| {
            v.session.handing_off = true;
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find("OpenThread").disabled(), Some(true));
        assert_eq!(w.find("Start").disabled(), Some(true));
        assert_ne!(w.find("CopyThread").disabled(), Some(true));
        for private in [true, false] {
            entity.update(cx, |v, cx| {
                v.session.handing_off = false;
                v.session.private_meeting = private;
                if !private {
                    v.session.codex_thread = None;
                }
                cx.notify();
            });
            w.render_frame(cx);
            for id in ["codex-thread", "OpenThread", "CopyThread"] {
                assert!(w.find_all(id).is_empty(), "{id}");
            }
        }
    });
}

#[gpui_kit::test]
fn the_cost_pill_toggles_the_full_costs(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 900.);
    f.run(cx, |entity, w, cx| {
        for (language, names) in [
            ("en", ["Audio", "Thinking", "Cache hit", "Cumulative rate"]),
            (
                "pl",
                [
                    "Dźwięk",
                    "Myślenie",
                    "Trafienia w cache",
                    "Łącznie na godzinę",
                ],
            ),
        ] {
            entity.update(cx, |v, cx| {
                crate::i18n::set_ui_language(language);
                meeting(v, w, cx);
            });
            w.render_frame(cx);
            let help = w.find("Bill").description().unwrap().to_owned();
            for text in names
                .into_iter()
                .chain(["0.5000 USD", "1.7800 USD", "96.5%"])
            {
                assert!(help.contains(text), "{help}");
            }
        }
        crate::i18n::set_ui_language("en");
        assert_eq!(w.find("bill-total").label(), Some("$2.28"));
        assert_eq!(w.find("bill-cache").label(), Some("96.5%"));
        for shown in [true, false] {
            w.click("Bill", cx);
            w.render_frame(cx);
            w.render_frame(cx);
            assert_eq!(entity.read(cx).ui.visible(Page::Costs), shown);
            assert_eq!(w.find("Bill").checked(), Some(shown));
        }
        for (costs, total) in [
            (json!({"audio_usd":1.5,"partial_audio":true}), "≥ $1.50"),
            (json!({}), "—"),
        ] {
            entity.update(cx, |v, cx| {
                v.meter["costs"] = costs;
                cx.notify();
            });
            w.render_frame(cx);
            assert_eq!(w.find("bill-total").label(), Some(total));
            assert!(w.find_all("bill-cache").is_empty());
        }
        entity.update(cx, |v, cx| {
            v.meter["costs"] = Value::Null;
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.find_all("Bill").is_empty());
    });
    // Beside the tabs of a narrow window only the total remains.
    f.resize(cx, 680., 700.);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            meeting(v, w, cx);
            v.sidebar = true;
        });
        w.render_frame(cx);
        assert_eq!(w.find("bill-total").label(), Some("$2.28"));
        assert!(w.find_all("bill-cache").is_empty());
    });
}

#[gpui_kit::test]
fn a_docked_title_editor_stays_in_its_row(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    for width in [760., 900., 1400.] {
        f.resize(cx, width, 700.);
        f.run(cx, |entity, w, cx| {
            for language in ["en", "pl"] {
                entity.update(cx, |v, cx| {
                    crate::i18n::set_ui_language(language);
                    meeting(v, w, cx);
                    v.ui.show(Page::Costs);
                    v.click(A::EditTitle, w, cx);
                });
                w.render_frame(cx);
                w.render_frame(cx);
                let case = format!("{width} {language}");
                check_rows(
                    w,
                    &[
                        "Sidebar",
                        "title_edit",
                        "SuggestTitle",
                        "Rename",
                        "CancelTitle",
                        "CopyMeetingPath",
                    ],
                    &case,
                );
                let field = at(w, "title_edit");
                assert!(field.size.width >= px(110.), "{case} {field:?}");
                let cancel = at(w, "CancelTitle");
                if at(w, "saved-header").size.width < px(480.) {
                    assert!(cancel.size.width <= px(34.), "{case} {cancel:?}");
                } else {
                    assert!(cancel.size.width > px(40.), "{case} {cancel:?}");
                }
                w.press("escape", cx);
                w.render_frame(cx);
                // Esc closes the editor before the dock.
                assert!(!entity.read(cx).session.rename);
                assert!(entity.read(cx).ui.visible(Page::Costs));
            }
            crate::i18n::set_ui_language("en");
        });
    }
}

#[gpui_kit::test]
fn overflow_tabs_open_beside_a_large_partial_cost(cx: &mut TestAppContext) {
    /// The tab, the overflow button and the cost sit side by side.
    fn check(w: &Window, tab: &'static str, width: f32) -> Bounds<Pixels> {
        let row = at(w, "saved-tab-row");
        let [tab, menu, pill] = [tab, "more", "Bill"].map(|id| at(w, id));
        for item in [&tab, &menu, &pill] {
            assert!(inside(item, &row), "{width} {item:?} {row:?}");
        }
        assert!(tab.right() <= menu.left(), "{width} {tab:?} {menu:?}");
        assert!(menu.right() <= pill.left(), "{width} {menu:?} {pill:?}");
        pill
    }
    let f = Fixture::new(cx, true);
    // The strip scrolls to the chosen tab at once.
    cx.update(|cx| cx.set_reduce_motion(true));
    for width in [900., 680., 480.] {
        f.resize(cx, width, 700.);
        let mut pill = Bounds::default();
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                crate::i18n::set_ui_language("pl");
                meeting(v, w, cx);
                v.meter["costs"] = json!({"audio_usd":1234.56,"partial_audio":true,
                    "tasks":[{"mode":"memory","input":1000,"cached":1000}]});
            });
            w.render_frame(cx);
            assert_eq!(w.find("bill-total").label(), Some("≥ $1234.56"));
            pill = check(w, "Tab(Brief)", width);
        });
        // To the hint history, six tabs away, and back to the note.
        for (key, tab, id) in [
            ("down", Tab::History, "Tab(History)"),
            ("up", Tab::Brief, "Tab(Brief)"),
        ] {
            f.run(cx, |_, w, cx| w.click("more", cx));
            // The menu takes the focus between events and starts on the open tab.
            for key in [key; 6].into_iter().chain(["enter"]) {
                f.run(cx, |_, w, cx| w.press(key, cx));
            }
            f.run(cx, |entity, w, cx| {
                w.render_frame(cx);
                assert_eq!(entity.read(cx).session.tab, tab, "{width}");
                assert_eq!(check(w, id, width), pill, "{width}");
            });
        }
    }
    crate::i18n::set_ui_language("en");
}

#[gpui_kit::test]
fn a_rename_waits_for_the_inspection(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 900.);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            meeting(v, w, cx);
            v.click(A::EditTitle, w, cx);
            v.set("title_edit", "Draft name", w, cx);
            // Opening Quality starts reading the transcript.
            v.click(A::Tab(Tab::Quality), w, cx);
            assert!(v.busy.is_some() && v.progress.is_some());
            v.message = "Unrelated error".into();
        });
        w.render_frame(cx);
        assert_eq!(w.find("Rename").disabled(), Some(true));
        w.click("Rename", cx);
        let field = entity.read(cx).fields["title_edit"].clone();
        field.update(cx, |field, cx| field.focus(w, cx));
        w.render_frame(cx);
        w.press("enter", cx);
        let v = entity.read(cx);
        assert!(v.session.rename);
        assert_eq!(v.get("title_edit", cx), "Draft name");
        assert_eq!(v.message, "Unrelated error");

        // Esc works with and without focus in the field and keeps the error.
        for focused in [true, false] {
            entity.update(cx, |v, cx| {
                v.session.rename = true;
                if focused {
                    v.fields["title_edit"].update(cx, |field, cx| field.focus(w, cx));
                } else {
                    w.focus(&v.focus, cx);
                }
                cx.notify();
            });
            w.render_frame(cx);
            w.press("escape", cx);
            w.render_frame(cx);
            let v = entity.read(cx);
            assert!(!v.session.rename && v.busy.is_some(), "{focused}");
            assert!(v.focus.is_focused(w), "{focused}");
            assert_eq!(v.message, "Unrelated error");
            assert_eq!(w.find("toolbar-title").label(), Some(TITLE));
            assert_eq!(w.find_all("meeting-notice").len(), 1);
        }
    });
    // Afterwards the title can be saved again.
    f.until(cx, |v| v.idle());
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| v.click(A::EditTitle, w, cx));
        w.render_frame(cx);
        assert_ne!(w.find("Rename").disabled(), Some(true));
    });
}

#[gpui_kit::test]
fn stop_confirms_only_a_clean_save(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    for (language, error, notice) in [
        ("en", "", Some("Meeting saved")),
        ("pl", "", Some("Spotkanie zapisane")),
        ("en", "Transcript repair failed", None),
    ] {
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                crate::i18n::set_ui_language(language);
                v.prefs.analysis = false;
                v.ui.notice = None;
                v.message = error.into();
                v.session.finishing = true;
                v.automate(Duration::ZERO, w, cx);
                assert!(!v.session.finishing);
                assert_eq!(v.ui.notice, notice);
                assert_eq!(v.message, error);
                crate::i18n::set_ui_language("en");
            });
        });
    }
    // Nothing is being recorded, so Stop itself fails here.
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            v.message.clear();
            v.recording = true;
            v.click(A::Stop, w, cx);
        })
    });
    f.until(cx, |v| !v.recording);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            assert!(!v.message.is_empty());
            v.click(A::Dismiss, w, cx);
        })
    });
    f.finish(cx);
    f.run(cx, |entity, _, cx| {
        assert_eq!(entity.read(cx).ui.notice, None);
    });
}

#[test]
fn title_ideas_skip_the_layer_markers() {
    let own_lines = format!(
        "## TL;DR\n\nThe migration moves to Friday.\n\n{}\n\n### Release\n\n- **Schema ships first**\n\n{}\n\n### Logs\n- Ada checks the logs",
        store::NOTE_MARKER,
        store::DETAIL_MARKER
    );
    assert_eq!(
        title_ideas(&own_lines),
        [
            "The migration moves to Friday",
            "Schema ships first",
            "Ada checks the logs"
        ]
    );
    let inline = format!("Release plan {} Schema first", store::NOTE_MARKER);
    assert_eq!(title_ideas(&inline), ["Release plan", "Schema first"]);
    assert!(title_ideas(store::DETAIL_MARKER).is_empty());
    assert_eq!(
        strip_note_markers(&format!(
            "Release {} {}",
            store::NOTE_MARKER,
            store::DETAIL_MARKER
        )),
        "Release"
    );
    assert!(strip_note_markers(store::NOTE_MARKER).is_empty());
}

#[gpui_kit::test]
fn suggest_title_strips_markers_from_model_suggestions(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            meeting(v, w, cx);
            v.session.suggested = format!("Release {}", store::NOTE_MARKER);
            v.summary = store::DETAIL_MARKER.into();
            v.click(A::EditTitle, w, cx);
            v.click(A::SuggestTitle, w, cx);
            assert_eq!(v.get("title_edit", cx), "Release");
        });
    });
}
