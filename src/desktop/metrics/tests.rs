use super::*;
use crate::desktop::tests::Fixture;
use gpui_kit::{TestAppContext, test::TestWindowExt};
use std::prelude::v1::test;

fn at(w: &gpui_kit::Window, id: &'static str) -> Bounds<Pixels> {
    w.find(id).bounds()
}

fn inside(inner: &Bounds<Pixels>, outer: &Bounds<Pixels>) -> bool {
    inner.left() >= outer.left()
        && inner.top() >= outer.top()
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom()
}

fn meeting(v: &mut Desktop, cx: &mut Context<Desktop>) {
    crate::i18n::set_ui_language("en");
    v.recording = true;
    v.paused = false;
    v.sidebar = false;
    v.captions(String::new(), cx);
    v.begin_session();
    v.prefs.analysis = true;
    v.prefs.automatic = true;
    v.prefs.auto_notes = true;
    v.prefs.metrics = true;
    v.devices.active = [Some("Mic".into()), Some("Speakers".into())];
    v.meter = json!({"ms":60_000,"mic_signal":true,"levels":[0.25,0.04],"costs":{
        "audio_usd":0.05,"llm_usd":0.5454,"tasks":[{"mode":"memory","input":1000,"cached":879}]}});
    v.last_signal = [60_000; 2];
    cx.notify();
}

#[test]
fn a_tight_graph_keeps_the_newest_levels() {
    let mut peaks = [0.; SAMPLES];
    peaks[SAMPLES - 1] = 1.;
    for (width, count) in [(460., SAMPLES), (60., 20)] {
        let area = Bounds::new(point(px(3.), px(7.)), size(px(width), px(20.)));
        for up in [false, true] {
            let points = wave_points(&peaks, area, up);
            assert_eq!(points.len(), count);
            let (axis, edge) = if up {
                (area.bottom(), area.top())
            } else {
                (area.top(), area.bottom())
            };
            assert_eq!(points[0], point(area.left(), axis));
            assert_eq!(points[count - 1], point(area.right(), edge));
            assert!(
                points
                    .iter()
                    .all(|p| p.y >= area.top() && p.y <= area.bottom())
            );
            assert!(wave_points(&[0.004; SAMPLES], area, up).is_empty());
        }
    }
    assert!(wave_points(&peaks, Bounds::default(), true).is_empty());
}

#[gpui_kit::test]
fn each_channel_keeps_its_own_peaks(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            meeting(v, cx);
            v.reset_levels();
            v.last_signal = [0; 2];
            v.sample_levels();
            let [mic, remote] = v.meter_width;
            assert_eq!([v.peaks[0][91], v.peaks[1][91]], [mic, remote]);
            assert!((remote - 0.534).abs() < 0.001);
            assert_eq!(v.last_signal, [60_000; 2]);
            v.meter["ms"] = json!(61_000);
            v.meter["levels"] = json!([0.001, 0.81]);
            v.sample_levels();
            assert_eq!(v.peaks[0][90..], [mic, 0.]);
            assert_eq!(v.peaks[1][90..], [remote, v.meter_width[1]]);
            assert_eq!(v.last_signal, [60_000, 61_000]);
            assert!(v.meter_width.iter().all(|w| *w > 0.));
            v.recording = false;
            v.click(A::New, w, cx);
            assert_eq!(v.peaks, [[0.; SAMPLES]; 2]);
            assert_eq!(v.meter_width, [0.; 2]);
        });
    });
}

/// The next sample of a recording, with whatever the window showed before.
fn sample(v: &Desktop, ms: u64, levels: [f32; 2]) -> crate::Sample {
    let mut status = v.meter.clone();
    status["ms"] = json!(ms);
    status["levels"] = json!(levels);
    status["costs"]["audio_usd"] = json!(ms as f64 / 1e6);
    crate::Sample {
        status,
        transcript: None,
    }
}

#[gpui_kit::test]
fn levels_and_the_clock_refresh_without_drawing_the_window(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 900.);
    let drawn = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let v = f.entity().read(cx);
            (v.drawn, v.gauges.read(cx).drawn)
        })
    };
    let show = |cx: &mut TestAppContext, ms, change: &dyn Fn(&mut crate::Sample)| {
        // Unlike f.run, this draws only what was notified.
        let window = f.window();
        let shown = cx.update_window(window, |_, w, cx| {
            f.entity().update(cx, |v, cx| {
                let mut next = sample(v, ms, [0.25, 0.04]);
                change(&mut next);
                v.show_sample(next, v.session.pause_revision, w, cx);
            });
        });
        shown.unwrap();
    };
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            meeting(v, cx);
            v.reset_levels();
        });
        w.render_frame(cx);
    });
    show(cx, 60_010, &|_| {});
    let (window, gauges) = drawn(cx);
    for n in 1..8 {
        show(cx, 60_010 + n * 125, &|_| {});
    }
    assert_eq!(drawn(cx), (window, gauges + 7));
    let reused = cx.update_window(f.window(), |_, w, cx| {
        let v = f.entity().read(cx);
        // The last frame reused the window and still placed the graph in it.
        let graph = at(w, "energy-graph");
        assert_eq!(v.slots.0.get().graph, Some(graph));
        assert!(v.peaks[0][SAMPLES - 8..].iter().all(|p| *p > 0.));
        assert!(graph.right() <= at(w, "Pause").left());
    });
    reused.unwrap();
    // Costs and waiting times move once a second, words at once.
    show(cx, 61_000, &|_| {});
    assert_eq!(drawn(cx).0, window + 1);
    show(cx, 61_125, &|s| s.status["preview"] = json!("Ada · And"));
    assert_eq!(drawn(cx).0, window + 2);
    show(cx, 61_250, &|s| {
        s.transcript = Some(crate::Transcript {
            text: "[00:58] Ada · And the van?".into(),
            turns: vec![store::TranscriptTurn::new(1, "And the van?")].into(),
            mixed_voices: Default::default(),
        });
    });
    assert_eq!(drawn(cx).0, window + 3);
    // A screen reader needs the whole tree in every frame.
    let mut before = None;
    f.run(cx, |_, w, cx| {
        w.render_frame(cx);
        before = Some((at(w, "energy-graph"), at(w, "Pause")));
    });
    let mut visual = gpui_kit::VisualTestContext::from_window(f.window(), cx);
    visual.simulate_accessibility_activation();
    let (window, _) = drawn(cx);
    show(cx, 61_375, &|_| {});
    assert!(drawn(cx).0 > window);
    f.run(cx, |_, w, _| {
        let tree = w.debug_a11y_tree_json().unwrap();
        assert!(tree.contains("Pause"), "{tree}");
        assert_eq!(before, Some((at(w, "energy-graph"), at(w, "Pause"))));
        assert_eq!(w.find_all("energy-graph").len(), 1);
    });
}

/// Dictated words have their own feed. They must not wait for the next second.
#[gpui_kit::test]
fn dictated_words_appear_with_the_next_sample(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let feed = crate::live::Feed::default();
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            meeting(v, cx);
            v.session.talk = Some(super::super::talk::Talk::holding(feed.clone()));
        });
        w.render_frame(cx);
    });
    let mut show = |ms| {
        cx.update_window(f.window(), |_, w, cx| {
            f.entity().update(cx, |v, cx| {
                let next = sample(v, ms, [0.25, 0.04]);
                v.show_sample(next, v.session.pause_revision, w, cx);
            });
        })
        .unwrap();
        cx.update(|cx| f.entity().read(cx).drawn)
    };
    let drawn = show(60_010);
    assert_eq!(show(60_135), drawn);
    let word = |n, text: &str| {
        let mut feed = feed.lock().unwrap();
        feed.lines.insert((n, 0), text.into());
    };
    word(1, "Cover");
    assert_eq!(show(60_260), drawn + 1);
    assert_eq!(show(60_385), drawn + 1);
    word(2, "delivery");
    assert_eq!(show(60_510), drawn + 2);
}

#[gpui_kit::test]
fn the_clock_stays_in_the_recording_bar(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    for width in [1400., 960., 600.] {
        f.resize(cx, width, 900.);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, meeting);
            w.render_frame(cx);
            let room = entity.read(cx).slots.0.get();
            let (clock, graph) = (room.clock.unwrap(), room.graph.unwrap());
            let pause = at(w, "Pause");
            for other in [graph, pause] {
                let gap = clock.center().y - other.center().y;
                assert!(gap.abs() <= px(1.), "{width}: {clock:?} {other:?}");
            }
            assert!(clock.right() <= graph.left() && graph.right() <= pause.left());
        });
    }
}

/// The list on screen and a request under way share the turns of a revision.
#[gpui_kit::test]
fn a_new_transcript_is_shared_instead_of_copied(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            meeting(v, cx);
            let mut row = store::TranscriptTurn::new(1, "We ship on Friday");
            row.manual_edit = Some("We ship on Monday".into());
            row.audio_file = "audio.wav".into();
            let turns = Arc::new(vec![row]);
            let mut next = sample(v, 61_000, [0.; 2]);
            next.transcript = Some(crate::Transcript {
                text: "[00:58] Ada · We ship on Monday".into(),
                turns: turns.clone(),
                mixed_voices: Default::default(),
            });
            v.show_sample(next, v.session.pause_revision, w, cx);
            assert!(Arc::ptr_eq(&v.turns, &turns));
            assert_eq!(v.lines.as_slice(), ["[00:58] Ada · We ship on Monday"]);
            // An edit on screen leaves the revision in use elsewhere alone.
            v.captions("[00:58] Ada · Edited".into(), cx);
            assert_eq!(turns[0].visible(), "We ship on Monday");
        });
    });
}

#[gpui_kit::test]
fn a_silent_mic_warns_once_and_keeps_the_remote_wave(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    for (width, polish) in [(1400., false), (1400., true), (960., false), (600., true)] {
        f.resize(cx, width, 900.);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                meeting(v, cx);
                v.prefs.polish = polish;
                crate::i18n::set_ui_language(if polish { "pl" } else { "en" });
                v.meter["mic_signal"] = json!(false);
                v.meter["levels"] = json!([0., 0.25]);
                v.reset_levels();
                v.sample_levels();
                cx.notify();
            });
            w.render_frame(cx);
            assert_eq!(w.find("deck-status").label(), Some(t("Recording")));
            let warning = "No microphone signal yet. Check that your microphone is on.";
            assert_eq!(w.find_all("waiting-for-mic").len(), 1);
            assert_eq!(w.find("waiting-for-mic").label(), Some(t(warning)));
            assert_eq!(w.find_all("mic-silent").len(), 1);
            assert!(w.find_all("audio-warning").is_empty());
            let graph = at(w, "energy-graph");
            let [up, down] = [0usize, 1].map(|i| w.find(("energy", i)).bounds());
            // The notice lies inside its half and never narrows the wave.
            assert!(inside(&at(w, "waiting-for-mic"), &up), "{width}");
            // A thin line, clear of the axis below it.
            let line = at(w, "mic-silent");
            assert_eq!(line.size.height, px(1.));
            assert_eq!(up.bottom() - line.bottom(), px(2.));
            assert!(up.bottom() < down.top() && down.bottom() <= graph.bottom());
            assert!(up.size.height > px(10.) && down.size.height > px(10.));
            assert!(down.size.width > px(40.), "{width} {down:?}");
            assert!(graph.right() <= at(w, "Pause").left());
            let peaks = &entity.read(cx).peaks;
            assert!(wave_paths(&peaks[0], up, true, cx.theme().primary).is_none());
            assert!(wave_paths(&peaks[1], down, false, cx.theme().success).is_some());
            entity.update(cx, |v, cx| {
                assert!(v.peaks[1][91] > 0.);
                v.meter["mic_signal"] = json!(true);
                cx.notify();
            });
            w.render_frame(cx);
            assert!(w.find_all("waiting-for-mic").is_empty());
            assert!(w.find_all("mic-silent").is_empty());
            assert_eq!(w.find(("energy", 1usize)).bounds(), down);
        });
    }
    crate::i18n::set_ui_language("en");
}

#[gpui_kit::test]
fn only_a_silent_channel_is_labeled_at_any_width(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    for width in [1400., 760., 600.] {
        f.resize(cx, width, 700.);
        f.run(cx, |entity, w, cx| {
            for (language, labels, tip) in [
                (
                    "en",
                    ["Mic · No signal", "Remote · No signal"],
                    "Top: Microphone (Me) · Bottom: Computer (Remote)",
                ),
                (
                    "pl",
                    ["Mik · brak", "Rozmówcy · brak"],
                    "Góra: mikrofon (Ja) · Dół: komputer (Rozmówcy)",
                ),
            ] {
                for quiet in [[false, false], [true, false], [false, true], [true, true]] {
                    entity.update(cx, |v, cx| {
                        meeting(v, cx);
                        crate::i18n::set_ui_language(language);
                        v.last_signal = quiet.map(|q| if q { 55_000 } else { 55_001 });
                        cx.notify();
                    });
                    w.render_frame(cx);
                    assert_eq!(w.find("energy-graph").label(), Some(tip));
                    for i in 0..2usize {
                        let found = w.find_all(("no-signal", i));
                        assert_eq!(found.len(), usize::from(quiet[i]), "{width} {quiet:?}");
                        if quiet[i] {
                            let notice = w.find(("no-signal", i));
                            assert_eq!(notice.label(), Some(labels[i]));
                            let half = w.find(("energy", i)).bounds();
                            assert!(inside(&notice.bounds(), &half), "{width} {i}");
                        }
                    }
                    assert_eq!(w.find_all("mic-silent").len(), usize::from(quiet[0]));
                }
            }
            entity.update(cx, |v, cx| {
                v.paused = true;
                cx.notify();
            });
            w.render_frame(cx);
            assert_eq!(w.find("deck-status").label(), Some("Wstrzymano"));
            for i in 0..2usize {
                assert!(w.find_all(("no-signal", i)).is_empty());
            }
            crate::i18n::set_ui_language("en");
        });
    }
}

#[gpui_kit::test]
fn a_new_device_starts_an_empty_wave(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, _, cx| {
        entity.update(cx, |v, cx| {
            meeting(v, cx);
            v.peaks = [[0.5; SAMPLES]; 2];
            v.meter_width = [0.7; 2];
            v.last_signal = [1000; 2];
            let same = v.devices.active.clone();
            assert!(!v.routes_changed(same));
            assert_eq!(v.peaks, [[0.5; SAMPLES]; 2]);
            assert_eq!(v.last_signal, [1000; 2]);
            assert!(v.routes_changed([Some("Headset".into()), Some("Speakers".into())]));
            assert_eq!(v.peaks, [[0.; SAMPLES], [0.5; SAMPLES]]);
            assert_eq!(v.meter_width, [0., 0.7]);
            assert_eq!(v.last_signal, [60_000, 1000]);
            assert!(v.routes_changed([Some("Headset".into()), None]));
            assert_eq!(v.peaks, [[0.; SAMPLES]; 2]);
            assert_eq!(v.devices.active, [Some("Headset".into()), None]);
        });
    });
}

fn luminance(color: Hsla) -> f32 {
    let c = color.to_rgb();
    let [r, g, b] = [c.r, c.g, c.b].map(|v| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[gpui_kit::test]
fn channel_colors_match_the_transcript_and_stay_readable(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 900.);
    for light in [false, true] {
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.prefs.light = Some(light);
                v.apply_theme(w, cx);
                meeting(v, cx);
                v.peaks = [[0.8; SAMPLES]; 2];
                cx.notify();
            });
            w.render_frame(cx);
            let c = cx.theme().colors;
            let colors = [true, false].map(|mic| crate::desktop::meeting::voice_color(mic, cx));
            assert_eq!(colors, [c.primary, c.success]);
            for color in colors {
                let (a, b) = (luminance(color), luminance(c.background));
                let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(contrast >= 4.5, "{light} {contrast}");
            }
            for (i, color) in colors.into_iter().enumerate() {
                let half = w.find(("energy", i)).bounds();
                let [(_, fill), (_, stroke)] =
                    wave_paths(&entity.read(cx).peaks[i], half, i == 0, color).unwrap();
                assert_eq!(stroke, color);
                assert_eq!(fill, color.opacity(0.3));
            }
        });
    }
}

#[gpui_kit::test]
fn the_recording_bar_frees_space_for_the_wave(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let mut shares = vec![];
    for width in [1400., 900., 700., 600.] {
        f.resize(cx, width, 900.);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                meeting(v, cx);
                v.prefs.account = "personal".into();
                cx.notify();
            });
            w.render_frame(cx);
            assert_eq!(w.find("deck-status").label(), Some("Recording"));
            // The dot alone takes seven pixels.
            let status = at(w, "deck-status").size.width;
            assert_eq!(status < px(10.), width < 940., "{width} {status:?}");
            let hold = w.find("hold-talk");
            assert_eq!(hold.label(), Some("Hold for command"));
            let buttons = ["hold-talk", "Pause", "Stop"].map(|id| at(w, id));
            assert!(
                buttons
                    .iter()
                    .all(|b| b.size.height == buttons[0].size.height)
            );
            let graph = at(w, "energy-graph");
            assert!(graph.right() < buttons[0].left());
            shares.push(f32::from(graph.size.width) / width);
            let recording = status;
            entity.update(cx, |v, cx| {
                v.paused = true;
                cx.notify();
            });
            w.render_frame(cx);
            assert_eq!(w.find("deck-status").label(), Some("Paused"));
            assert!(at(w, "deck-status").size.width > px(30.), "{recording:?}");
        });
    }
    assert!(shares.iter().all(|s| *s > 0.4), "{shares:?}");
}

#[gpui_kit::test]
fn docked_minimum_window_keeps_both_panes_and_their_divider(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 760., 600.);
    for (language, everything) in [("en", false), ("pl", false), ("en", true), ("pl", true)] {
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                meeting(v, cx);
                crate::i18n::set_ui_language(language);
                v.ui.show(Page::Audio);
                v.ui.metrics_collapsed = false;
                v.prefs.hint_share = 0.55;
                v.ui.layout_revision += 1;
                if everything {
                    // Every lane at once plus the line about a lost device.
                    v.prefs.account = "personal".into();
                    v.prefs.auto_repair = true;
                    v.set("speech", "gpt-live-transcribe", w, cx);
                    v.meter["audio_lane"] = json!({"from":20_000});
                    v.session.verification_from = Some(38_000);
                    v.prefs.audio[0].enabled = true;
                    v.devices.active[0] = None;
                } else {
                    v.session.drafts.listener = Some(Default::default());
                    v.session.drafts.updated_ms = Some(30_000);
                }
                cx.notify();
            });
            for _ in 0..3 {
                w.render_frame(cx);
            }
            assert_eq!(entity.read(cx).ui.width, 326.);
            let window = Bounds::new(point(px(0.), px(0.)), size(px(760.), px(600.)));
            let check = |w: &gpui_kit::Window| {
                let [panel, transcript, hints, notes, divider] = [
                    "metrics-panel",
                    "live-transcript",
                    "live-hints",
                    "live-notes",
                    "divider-Live",
                ]
                .map(|id| at(w, id));
                for area in [panel, transcript, hints, notes, divider] {
                    assert!(inside(&area, &window), "{language} {everything} {area:?}");
                }
                assert!(transcript.size.height > px(80.), "{transcript:?}");
                assert!(transcript.bottom() <= panel.top());
                assert!(panel.bottom() <= hints.top());
                // Each pane keeps its minimum of 110 pixels.
                assert!(divider.top() - panel.bottom() >= px(108.), "{divider:?}");
                assert!(
                    window.bottom() - divider.bottom() >= px(108.),
                    "{divider:?}"
                );
                assert!(inside(&at(w, "analysis-lag"), &panel));
                divider
            };
            let start = check(w);
            let mut moved = |w: &mut Window, by: f32| {
                let from = at(w, "divider-Live").center();
                w.drag(from, point(from.x, from.y + px(by)), cx);
                for _ in 0..3 {
                    w.render_frame(cx);
                }
                check(w).top()
            };
            let low = moved(w, 300.);
            let high = moved(w, -300.);
            assert!(
                low - high >= px(12.),
                "{language} {everything} {high:?} {low:?}"
            );
            assert!(high <= start.top() && start.top() <= low);
            crate::i18n::set_ui_language("en");
        });
    }
}

#[gpui_kit::test]
fn the_home_screen_has_a_mirrored_wave(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |_, w, cx| {
        w.render_frame(cx);
        let [up, down] = [0usize, 1].map(|i| w.find(("energy", i)).bounds());
        assert!(up.size.height > px(20.) && up.size.height == down.size.height);
        assert!(w.find_all(("no-signal", 0usize)).is_empty());
    });
    let [up, down] = decoration();
    assert!(up.iter().chain(&down).all(|v| (0. ..=1.).contains(v)));
    assert_ne!(up, down);
}

#[gpui_kit::test]
fn metrics_sit_above_the_panes_in_every_layout(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let sizes = [
        (1400., 900.),
        (1244., 900.),
        (960., 900.),
        (600., 900.),
        (960., 600.),
        (760., 600.),
        (600., 600.),
    ];
    for (width, height) in sizes {
        f.resize(cx, width, height);
        for (no_hints, no_notes) in [(false, false), (true, false), (false, true), (true, true)] {
            for collapsed in [false, true] {
                f.run(cx, |entity, w, cx| {
                    entity.update(cx, |v, cx| {
                        meeting(v, cx);
                        v.captions("[00:01] Ada · Hello".into(), cx);
                        v.session.drafts.listener = Some(Default::default());
                        v.session.drafts.updated_ms = Some(86_000);
                        v.ui.no_hints = no_hints;
                        v.ui.no_notes = no_notes;
                        v.ui.metrics_collapsed = collapsed;
                        cx.notify();
                    });
                    w.render_frame(cx);
                    let case = format!("{width}x{height} {no_hints} {no_notes} {collapsed}");
                    let window = Bounds::new(point(px(0.), px(0.)), size(px(width), px(height)));
                    let panel = at(w, "metrics-panel");
                    let transcript = at(w, "live-transcript");
                    let mut areas = vec![transcript];
                    if !no_hints {
                        areas.push(at(w, "hint-list"));
                    }
                    if !no_notes {
                        areas.push(at(w, "live-notes"));
                    }
                    let min = if height > 700. { 24. } else { 10. };
                    for area in &areas {
                        assert!(area.size.width > px(100.), "{case} {area:?}");
                        assert!(area.size.height >= px(min), "{case} {area:?}");
                        assert!(inside(area, &window), "{case} {area:?}");
                        assert!(!panel.intersects(area), "{case} {panel:?} {area:?}");
                    }
                    // Directly below: the pane that METRICS belongs to.
                    let below = if !no_hints {
                        at(w, "Modal(History)")
                    } else if !no_notes {
                        at(w, "live-notes")
                    } else {
                        transcript
                    };
                    let gap = below.top() - panel.bottom();
                    assert!(gap >= px(1.) && gap < px(24.), "{case} {gap:?}");
                    assert!(below.left() >= panel.left() && below.right() <= panel.right());
                    if width >= 1400. && !no_hints && !no_notes {
                        assert!(transcript.right() <= panel.left());
                        assert!(panel.right() <= at(w, "live-notes").left());
                        assert_eq!(panel.top(), transcript.top());
                    }
                    // Nothing spills out of the planned height.
                    assert!(inside(&at(w, "analysis-lag"), &panel), "{case}");
                    // A low window trades the tiles for the one-line summary.
                    let tiles = !w.find_all("Bill").is_empty();
                    assert_eq!(tiles, w.find_all("metrics-summary").is_empty(), "{case}");
                    assert!(!tiles || inside(&at(w, "Bill"), &panel), "{case}");
                    assert!(!(collapsed && tiles), "{case}");
                    assert!(collapsed || tiles || height < 700., "{case}");
                    let folded = panel.size.height <= px(40.);
                    assert_eq!(collapsed, folded, "{case}");
                });
            }
        }
    }
}

#[gpui_kit::test]
fn rail_labels_fit_both_languages_and_collapse_on_short_windows(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    let order = [
        "rail/HideTranscript",
        "rail/HideHints",
        "rail/HideNotes",
        "rail/Toggle(Metrics)",
        "rail/Panel(Ask)",
        "rail/Panel(Audio)",
        "rail/Panel(Models)",
        "rail/Bill",
        "rail/Panel(Language)",
        "rail/Panel(Prompts)",
        "rail/Panel(Keys)",
    ];
    let mut assets = std::collections::BTreeSet::new();
    for (language, names) in [
        (
            "en",
            [
                "Audio",
                "Models",
                "Costs",
                "Languages",
                "Prompts",
                "Accounts",
            ],
        ),
        (
            "pl",
            ["Audio", "Modele", "Koszty", "Języki", "Prompty", "Konta"],
        ),
    ] {
        for height in [900., 600., 580., 579., 440., 360.] {
            f.resize(cx, 960., height);
            f.run(cx, |entity, w, cx| {
                entity.update(cx, |v, cx| {
                    meeting(v, cx);
                    crate::i18n::set_ui_language(language);
                });
                w.render_frame(cx);
                let mut bottom = px(0.);
                for id in order {
                    let b = at(w, id);
                    assert!(
                        b.top() >= bottom && b.bottom() <= px(height),
                        "{language} {height} {id}: {b:?} vs {bottom:?}"
                    );
                    assert!(b.left() >= px(920.) && b.right() <= px(960.));
                    assert!(w.find(id).label().is_some_and(|s| !s.is_empty()));
                    bottom = b.bottom();
                }
                assert_eq!(w.find("audio-count").label(), Some("2"));
                assert!(inside(&at(w, "audio-count"), &at(w, "rail/Panel(Audio)")));
                for (i, page) in [
                    Page::Audio,
                    Page::Models,
                    Page::Costs,
                    Page::Language,
                    Page::Prompts,
                    Page::Keys,
                ]
                .into_iter()
                .enumerate()
                {
                    let id = format!("rail-label-{page:?}");
                    if height < 580. {
                        assert!(w.find_all(id).is_empty());
                        continue;
                    }
                    let node = w.find(id);
                    assert_eq!(node.label(), Some(names[i]));
                    assert!(inside(&node.bounds(), &at(w, order[i + 5])));
                    let (_, bytes, length) = resources::rail_label(page);
                    assets.insert(bytes);
                    let doc =
                        roxmltree::Document::parse(std::str::from_utf8(bytes).unwrap()).unwrap();
                    let root = doc.root_element();
                    assert!(root.has_tag_name("svg"));
                    assert_eq!(
                        root.attribute("height").unwrap().parse::<f32>().unwrap(),
                        length
                    );
                    assert_eq!(node.bounds().size.height, px(length));
                    let path = root.first_element_child().unwrap();
                    assert!(
                        path.has_tag_name("path") && path.attribute("d").unwrap().starts_with('M')
                    );
                    assert!(path.attribute("transform").unwrap().ends_with("rotate(90)"));
                }
                crate::i18n::set_ui_language("en");
            });
        }
    }
    assert_eq!(assets.len(), 11);
}

#[gpui_kit::test]
fn hidden_transcript_releases_all_space_with_or_without_metrics(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    for (width, height) in [(1440., 900.), (960., 740.), (600., 600.)] {
        f.resize(cx, width, height);
        for metrics in [false, true] {
            f.run(cx, |entity, w, cx| {
                entity.update(cx, |v, cx| {
                    meeting(v, cx);
                    v.prefs.metrics = metrics;
                    v.ui.no_transcript = false;
                    v.ui.no_notes = false;
                    v.ui.no_hints = false;
                });
                w.render_frame(cx);
                w.click("rail/HideTranscript", cx);
                for (hints, notes) in [(true, true), (false, true), (true, false)] {
                    entity.update(cx, |v, cx| {
                        v.ui.no_hints = !hints;
                        v.ui.no_notes = !notes;
                        cx.notify();
                    });
                    for _ in 0..3 {
                        w.render_frame(cx);
                    }
                    assert!(w.find_all("live-transcript").is_empty());
                    assert_eq!(!w.find_all("live-hints").is_empty(), hints);
                    assert_eq!(!w.find_all("live-notes").is_empty(), notes);
                    let first = at(w, if hints { "live-hints" } else { "live-notes" });
                    let last = at(w, if notes { "live-notes" } else { "live-hints" });
                    assert!(
                        first.left() < px(20.) && last.right() > px(width - 60.),
                        "{width} {first:?} {last:?}"
                    );
                    if hints && notes {
                        if width > 720. {
                            assert!(first.right() <= last.left());
                            assert!(
                                first.size.width > px(width * 0.4)
                                    && last.size.width > px(width * 0.4)
                            );
                        } else {
                            assert!(first.bottom() < at(w, "divider-Live").top());
                            assert!(at(w, "divider-Live").bottom() <= last.top());
                        }
                    }
                    assert_eq!(!w.find_all("metrics-panel").is_empty(), metrics);
                    if metrics {
                        let panel = at(w, "metrics-panel");
                        assert!(panel.bottom() <= first.top());
                        assert!(panel.left() <= first.left() && panel.right() >= first.right());
                    }
                }
            });
        }
    }
}

#[gpui_kit::test]
fn metrics_disclosure_tracks_automatic_folding_when_space_runs_out(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, _, cx| entity.update(cx, meeting));
    for (height, expanded) in [(900., true), (470., false), (900., true)] {
        f.resize(cx, 600., height);
        f.run(cx, |entity, w, cx| {
            w.render_frame(cx);
            assert!(!entity.read(cx).ui.metrics_collapsed);
            let fold = w.find("FoldMetrics");
            assert_eq!(fold.bounds().size.height, px(HEADER));
            assert_eq!(fold.expanded(), Some(expanded));
            assert_eq!(fold.checked(), Some(expanded));
            assert_eq!(!w.find_all("metrics/Bill").is_empty(), expanded);
            assert!(inside(&at(w, "metrics-title"), &fold.bounds()));
        });
    }
}

#[gpui_kit::test]
fn metrics_collapse_to_one_line_and_hide_completely(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 900.);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, meeting);
        w.render_frame(cx);
        assert_eq!(w.find("metrics-title").label(), Some("METRICS"));
        assert_eq!(w.find("FoldMetrics").label(), Some("Metrics"));
        assert_eq!(w.find("FoldMetrics").expanded(), Some(true));
        assert_eq!(w.find("metrics/Bill").expanded(), None);
        assert_eq!(w.find("FoldMetrics").checked(), Some(true));
        let open = at(w, "metrics-panel");
        let hints = at(w, "hint-list");
        let bar = at(w, "cache-bar");
        let ratio = f32::from(at(w, "cache-fill").size.width) / f32::from(bar.size.width);
        assert!((ratio - 0.879).abs() < 0.02, "{ratio}");
        assert_eq!(w.find(("bill-value", 1usize)).label(), Some("0.5454 USD"));

        w.click("FoldMetrics", cx);
        w.render_frame(cx);
        assert_eq!(w.find("metrics-title").label(), Some("METRICS"));
        assert_eq!(w.find("FoldMetrics").expanded(), Some(false));
        assert_eq!(w.find("FoldMetrics").checked(), Some(false));
        assert_eq!(w.find("metrics-summary").label(), Some("$0.60 · 87.9%"));
        assert_eq!(w.find_all("analysis-lag").len(), 1);
        assert!(w.find_all("notes-lag").is_empty());
        let folded = at(w, "metrics-panel");
        assert!(folded.size.height <= px(40.) && open.size.height > px(140.));
        assert_eq!(
            at(w, "hint-list").top(),
            hints.top() - open.size.height + folded.size.height
        );
        entity.update(cx, |_, cx| {
            crate::i18n::set_ui_language("pl");
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find("metrics-title").label(), Some("METRYKI"));
        assert_eq!(w.find("FoldMetrics").label(), Some("Metryki"));
        assert_eq!(w.find("FoldMetrics").expanded(), Some(false));
        crate::i18n::set_ui_language("en");
        w.click("FoldMetrics", cx);
        w.render_frame(cx);
        assert_eq!(at(w, "metrics-panel"), open);

        for id in ["Bill", "metrics/Bill"] {
            w.click(id, cx);
            assert!(entity.read(cx).ui.bill && entity.read(cx).ui.visible(Page::Costs));
            w.render_frame(cx);
            assert_eq!(w.find_all("transcription-charge").len(), 1);
            w.click(id, cx);
            assert!(!entity.read(cx).ui.visible(Page::Costs));
            w.render_frame(cx);
        }

        w.click("rail/Toggle(Metrics)", cx);
        w.render_frame(cx);
        assert!(!entity.read(cx).prefs.metrics);
        assert!(w.find_all("metrics-panel").is_empty());
        assert!(w.find_all("analysis-lag").is_empty());
        assert!(at(w, "hint-list").top() < hints.top() - open.size.height);
        // The panes start right under the recording bar.
        let start = at(w, "live-transcript").top() - at(w, "energy-graph").bottom();
        assert!(start < px(24.), "{start:?}");
    });
}

#[gpui_kit::test]
fn folding_metrics_gives_its_height_to_both_panes(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    for width in [960., 600.] {
        f.resize(cx, width, 900.);
        f.run(cx, |entity, w, cx| {
            let mut show = |w: &mut Window, metrics, collapsed| {
                entity.update(cx, |v, cx| {
                    meeting(v, cx);
                    v.prefs.metrics = metrics;
                    v.ui.metrics_collapsed = collapsed;
                });
                // The draggable split settles on the second frame.
                for _ in 0..3 {
                    w.render_frame(cx);
                }
                let top = at(w, "live-hints").top();
                let middle = at(w, "live-notes").top();
                let share = f32::from(middle - top) / f32::from(px(900.) - top);
                assert!(
                    (share - 0.55).abs() < 0.04,
                    "{width} {metrics} {collapsed} {share}"
                );
                (top, middle)
            };
            let open = show(w, true, false);
            let folded = show(w, true, true);
            let hidden = show(w, false, false);
            assert!(open.0 > folded.0 && open.1 > folded.1, "{width}");
            // A narrow window lends the open panel some transcript height.
            assert!(folded.0 > hidden.0 && folded.1 > hidden.1, "{width}");
            assert_eq!(show(w, true, false), open);
        });
    }
}

#[gpui_kit::test]
fn values_never_move_the_metrics_grid(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    for (width, polish) in [
        (600., true),
        (760., true),
        (960., false),
        (1244., true),
        (1600., true),
    ] {
        f.resize(cx, width, 720.);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                meeting(v, cx);
                v.prefs.polish = polish;
                crate::i18n::set_ui_language(if polish { "pl" } else { "en" });
            });
            // The draggable split measures its pane on the first frame.
            w.render_frame(cx);
            w.render_frame(cx);
            let layout = |w: &gpui_kit::Window| {
                let cells = [0usize, 1, 2, 3].map(|i| {
                    let value = w.find(("bill-value", i)).bounds();
                    (w.find(("bill-metric", i)).bounds(), value)
                });
                (at(w, "Bill"), at(w, "hint-list"), cells)
            };
            let before = layout(w);
            for (tile, value) in before.2 {
                assert!(inside(&tile, &before.0), "{width} {tile:?}");
                assert!(value.size.width >= px(100.), "{width} {value:?}");
            }
            for cost in [
                Value::Null,
                json!({}),
                json!({"audio_usd":12.3456,"partial_audio":true,"llm_usd":123.4567,
                    "tasks":[{"input":1000,"cached":1000}]}),
            ] {
                entity.update(cx, |v, cx| {
                    v.meter["costs"] = cost;
                    v.captions("[00:01] Ada · Hello".into(), cx);
                    cx.notify();
                });
                w.render_frame(cx);
                assert_eq!(layout(w), before, "{width}");
            }
            // A lost device adds one line and keeps the grid itself.
            entity.update(cx, |v, cx| {
                v.prefs.audio[0].enabled = true;
                v.devices.active[0] = None;
                cx.notify();
            });
            w.render_frame(cx);
            assert_eq!(w.find_all("audio-warning").len(), 1);
            assert_eq!(at(w, "Bill").size, before.0.size);
            crate::i18n::set_ui_language("en");
        });
    }
}

#[gpui_kit::test]
fn every_background_session_reports_its_own_lag(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 900.);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            meeting(v, cx);
            v.prefs.auto_repair = false;
            v.captions(
                "[00:10] Ada · One\n[00:20] Ada · Two\n[00:35] Ada · Three".into(),
                cx,
            );
            let ids = v.turns.iter().map(|r| r.turn_id).collect::<Vec<_>>();
            v.session.drafts.covered.extend(&ids);
            v.session.drafts.noted.insert(ids[0]);
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find("analysis-lag").label(), Some("Topics: Caught up"));
        assert_eq!(w.find("notes-lag").label(), Some("Notes: 40s · 2 pending"));
        assert!(w.find_all("audio-lag").is_empty());
        assert!(w.find_all("repair-lag").is_empty());

        // Rolling audio has its own schedule. A stopped worker reports nothing.
        entity.update(cx, |v, cx| {
            v.meter["audio_lane"] = json!({"from":null});
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find("audio-lag").label(), Some("Audio: Caught up"));
        entity.update(cx, |v, cx| {
            v.meter["audio_lane"] = json!({"from":20_000});
            v.prefs.auto_repair = true;
            v.prefs.account = "personal".into();
            v.session.verification_from = Some(38_000);
            v.set("speech", "gpt-live-transcribe", w, cx);
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find("audio-lag").label(), Some("Audio: 40s"));
        assert_eq!(w.find("repair-lag").label(), Some("Repair: 22s"));
        let panel = at(w, "metrics-panel");
        let pills = ["analysis-lag", "notes-lag", "audio-lag", "repair-lag"].map(|id| at(w, id));
        for (i, pill) in pills.iter().enumerate() {
            assert!(inside(pill, &panel), "{i} {pill:?}");
            assert!(pills[..i].iter().all(|p| !p.intersects(pill)));
        }
        assert!(inside(&at(w, "Bill"), &panel));

        // Only the audio lane speaks about audio.
        let tip = |delay, turns| resources::lag_label(delay, turns);
        assert_eq!(tip(22, None), "22s behind");
        crate::i18n::set_ui_language("pl");
        assert_eq!(tip(22, None), "22 s w tyle");
        crate::i18n::set_ui_language("en");

        // The collapsed line keeps the lane that is furthest behind.
        entity.update(cx, |v, cx| {
            v.ui.metrics_collapsed = true;
            crate::i18n::set_ui_language("pl");
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(
            w.find("notes-lag").label(),
            Some("Notatki: 40 s · 2 oczek.")
        );
        assert!(w.find_all("analysis-lag").is_empty());
        assert!(w.find_all("audio-lag").is_empty());
        crate::i18n::set_ui_language("en");
    });
}

#[gpui_kit::test]
fn enabling_live_notes_starts_a_fresh_queue(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            meeting(v, cx);
            v.click(A::NoteTime("0".into()), w, cx);
            v.captions("[00:10] Ada · One".into(), cx);
            let id = v.turns[0].turn_id;
            v.session.drafts.covered.insert(id);
            assert!(v.lanes(cx).iter().all(|l| l.id != "notes-lag"));
            v.click(A::NoteTime("1".into()), w, cx);
            let notes = v
                .lanes(cx)
                .into_iter()
                .find(|l| l.id == "notes-lag")
                .unwrap();
            assert_eq!(notes.label(), "Notes: Caught up");
        });
    });
}

#[gpui_kit::test]
fn text_drafts_have_a_lane_with_a_slow_schedule(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, |v, cx| {
            meeting(v, cx);
            v.prefs.account = "personal".into();
            v.session.mode = Some(Mode::Device);
            v.prefs.final_notes = true;
            v.set("final_model", "gpt-6.3-astra", w, cx);
            v.recording = false;
            v.click(A::AstraNotes("live".into()), w, cx);
            v.recording = true;
            assert!(v.live_drafts(cx));
            v.captions("[00:10] Ada · One".into(), cx);
            v.session.drafts.covered.insert(v.turns[0].turn_id);
            v.session.drafts.noted.insert(v.turns[0].turn_id);
            v.meter["ms"] = json!(200_000);
            let lanes = v.lanes(cx);
            let draft = *lanes.iter().find(|l| l.id == "draft-lag").unwrap();
            assert_eq!(draft.label(), "Draft: 3m 10s · 1 pending");
            // Waiting for the next scheduled draft is not a problem yet.
            assert_eq!(draft.late(), 0);
            v.meter["ms"] = json!(370_000);
            let lanes = v.lanes(cx);
            let draft = Lane::worst(&lanes).unwrap();
            assert_eq!(draft.id, "draft-lag");
            assert!(draft.late() >= 60);
        });
    });
}

#[test]
fn the_folded_panel_names_the_largest_delay() {
    let lane = |id, delay, grace| Lane {
        frontier: None,
        id,
        name: id,
        delay,
        turns: Some(1),
        grace,
    };
    let worst = |lanes: &[Lane]| Lane::worst(lanes).unwrap().id;
    let topics = lane("topics", 20, SETTLED);
    let draft = lane("draft", 190, 285);
    assert!(topics.late() > draft.late());
    assert_eq!(worst(&[topics, draft]), "draft");
    assert_eq!(worst(&[draft, topics]), "draft");
    // The main lane wins a tie.
    assert_eq!(worst(&[topics, lane("notes", 20, SETTLED)]), "topics");
    assert_eq!(Lane::worst(&[]), None);
}

#[gpui_kit::test]
fn lag_color_tracks_backlog_thresholds(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.run(cx, |_, _, cx| {
        let c = cx.theme().colors;
        assert_eq!(Desktop::lag_color(75, Some(0), cx), c.success);
        assert_eq!(Desktop::lag_color(29, Some(1), cx), c.muted_foreground);
        assert_eq!(Desktop::lag_color(30, Some(3), cx), c.warning);
        assert_eq!(Desktop::lag_color(59, None, cx), c.warning);
        assert_eq!(Desktop::lag_color(60, None, cx), c.danger);
        assert_eq!(Desktop::lag_color(75, Some(8), cx), c.danger);
    });
}
