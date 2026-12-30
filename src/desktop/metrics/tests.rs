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
    let mut peaks = [0.; BARS];
    peaks[BARS - 1] = 1.;
    let wide = bars(&peaks, 460., 20.);
    assert_eq!(wide.len(), BARS);
    let tight = bars(&peaks, 60., 20.);
    assert_eq!(tight.len(), 20);
    for bars in [&wide, &tight] {
        let (x, thick, tall) = *bars.last().unwrap();
        assert!((tall - 18.8).abs() < 0.01);
        assert!(x + thick <= bars.len() as f32 * if bars.len() == BARS { 5. } else { 3. });
        assert_eq!(bars[0].2, 1.);
    }
    assert!(bars(&peaks, 0., 20.).is_empty());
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
            assert_eq!([v.peaks[0][91], v.peaks[1][91]], [0.5, 0.2]);
            assert_eq!(v.last_signal, [60_000; 2]);
            v.meter["ms"] = json!(61_000);
            v.meter["levels"] = json!([0., 0.81]);
            v.sample_levels();
            assert_eq!(v.peaks[0][90..], [0.5, 0.]);
            assert_eq!(v.peaks[1][90..], [0.2, 0.9]);
            assert_eq!(v.last_signal, [60_000, 61_000]);
            assert!(v.meter_width.iter().all(|w| *w > 0.));
            v.recording = false;
            v.click(A::New, w, cx);
            assert_eq!(v.peaks, [[0.; BARS]; 2]);
            assert_eq!(v.meter_width, [0.; 2]);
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
            assert!(up.bottom() < down.top() && down.bottom() <= graph.bottom());
            assert!(up.size.height > px(10.) && down.size.height > px(10.));
            assert!(down.size.width > px(40.), "{width} {down:?}");
            assert!(graph.right() <= at(w, "Pause").left());
            // Bars taller than the one-pixel baseline.
            let scale = w.scale_factor();
            let painted = |half: Bounds<Pixels>| {
                w.painted_quads()
                    .iter()
                    .map(|q| q.bounds.map(|v| px(f64::from(v) as f32 / scale)))
                    .filter(|b| inside(b, &half) && b.size.height > px(2.5))
                    .filter(|b| b.size.width < px(8.))
                    .count()
            };
            assert_eq!(painted(up), 0, "{width}");
            assert!(painted(down) > 0, "{width}");
            entity.update(cx, |v, cx| {
                assert!(v.peaks[1][91] > 0.);
                v.meter["mic_signal"] = json!(true);
                cx.notify();
            });
            w.render_frame(cx);
            assert!(w.find_all("waiting-for-mic").is_empty());
            assert!(w.find_all("mic-silent").is_empty());
        });
    }
    f.resize(cx, 1400., 900.);
    f.run(cx, |entity, w, cx| {
        for (polish, labels) in [
            (
                false,
                [
                    "↑ Mic",
                    "↓ Remote",
                    "↑ Mic · No signal",
                    "↓ Remote · No signal",
                ],
            ),
            (
                true,
                ["↑ Mik", "↓ Rozmówca", "↑ Mik · brak", "↓ Rozmówca · brak"],
            ),
        ] {
            for quiet in [false, true] {
                entity.update(cx, |v, cx| {
                    crate::i18n::set_ui_language(if polish { "pl" } else { "en" });
                    v.last_signal = [if quiet { 55_000 } else { 55_001 }; 2];
                    cx.notify();
                });
                w.render_frame(cx);
                for i in 0..2usize {
                    let expected = labels[i + if quiet { 2 } else { 0 }];
                    assert_eq!(w.find(("energy-label", i)).label(), Some(expected));
                }
                assert_eq!(w.find_all("mic-silent").len(), usize::from(quiet));
            }
        }
        entity.update(cx, |v, cx| {
            v.paused = true;
            v.devices.active[1] = None;
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find(("energy-label", 0usize)).label(), Some("↑ Mik"));
        assert!(w.find_all(("energy-label", 1usize)).is_empty());
        crate::i18n::set_ui_language("en");
    });
}

#[gpui_kit::test]
fn the_home_screen_has_a_mirrored_wave(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    f.run(cx, |_, w, cx| {
        w.render_frame(cx);
        let [up, down] = [0usize, 1].map(|i| w.find(("energy", i)).bounds());
        assert!(up.size.height > px(20.) && up.size.height == down.size.height);
        assert!(w.find_all(("energy-label", 0usize)).is_empty());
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
                    let content = if collapsed { "analysis-lag" } else { "Bill" };
                    assert!(inside(&at(w, content), &panel), "{case}");
                    assert!(inside(&at(w, "analysis-lag"), &panel), "{case}");
                    assert_eq!(collapsed, w.find_all("Bill").is_empty(), "{case}");
                });
            }
        }
    }
}

#[gpui_kit::test]
fn metrics_collapse_to_one_line_and_hide_completely(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    f.resize(cx, 1400., 900.);
    f.run(cx, |entity, w, cx| {
        entity.update(cx, meeting);
        w.render_frame(cx);
        assert_eq!(w.find("metrics-title").label(), Some("▾ METRICS"));
        assert_eq!(w.find("FoldMetrics").checked(), Some(true));
        let open = at(w, "metrics-panel");
        let hints = at(w, "hint-list");
        let bar = at(w, "cache-bar");
        let ratio = f32::from(at(w, "cache-fill").size.width) / f32::from(bar.size.width);
        assert!((ratio - 0.879).abs() < 0.02, "{ratio}");
        assert_eq!(w.find(("bill-value", 1usize)).label(), Some("0.5454 USD"));

        w.click("FoldMetrics", cx);
        w.render_frame(cx);
        assert_eq!(w.find("metrics-title").label(), Some("▸ METRICS"));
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
        assert_eq!(w.find("metrics-title").label(), Some("▸ METRYKI"));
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

        w.click("toolbar/Toggle(Metrics)", cx);
        w.render_frame(cx);
        assert!(!entity.read(cx).prefs.metrics);
        assert!(w.find_all("metrics-panel").is_empty());
        assert!(w.find_all("analysis-lag").is_empty());
        assert!(at(w, "hint-list").top() < hints.top() - open.size.height);
        // The panes start right under the recording bar.
        let start = at(w, "live-transcript").top() - at(w, "energy-graph").bottom();
        assert!(start < px(16.), "{start:?}");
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
        assert_eq!(w.find("notes-lag").label(), Some("Notes: 40s · 2t"));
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

        // The collapsed line keeps the lane that is furthest behind.
        entity.update(cx, |v, cx| {
            v.ui.metrics_collapsed = true;
            crate::i18n::set_ui_language("pl");
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find("notes-lag").label(), Some("Notatki: 40 s · 2 wyp."));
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
            assert_eq!(draft.label(), "Draft: 3m 10s · 1t");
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
