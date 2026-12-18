#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#[macro_use]
#[path = "../../../src/i18n.rs"]
pub mod i18n;
#[path = "../../../src/audio.rs"]
pub mod audio;
mod metrics;
mod recording;
mod replay;
mod speech;
mod studio;
#[path = "../../../src/whisper.rs"]
pub mod whisper;

fn runtime_dir(name: &str) -> Option<std::path::PathBuf> {
    let home = std::env::var_os("MINUTA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::current_exe()
                .ok()?
                .parent()
                .map(std::path::Path::to_path_buf)
        })?;
    Some(home.join(name))
}
#[cfg(test)]
mod tests;

use gpui_kit::{
    assets::{AllAssets, IconName as Glyph},
    base::{SelectableText, TextSelectionHandle},
    component::{
        Icon, Sizable, Theme, ThemeMode,
        input::{Input, InputState},
        text::TextView,
    },
    prelude::*,
    *,
};
use replay::*;
use std::time::Duration;

#[derive(Clone, Copy)]
struct Colors {
    bg: u32,
    panel: u32,
    rail: u32,
    hint: u32,
    soft: u32,
    line: u32,
    text: u32,
    muted: u32,
    accent: u32,
    other: u32,
}
const DARK: Colors = Colors {
    bg: 0x080f1f,
    panel: 0x111e34,
    rail: 0x0b162a,
    hint: 0x0a3045,
    soft: 0x173550,
    line: 0x263953,
    text: 0xe7f0fc,
    muted: 0x99b3d2,
    accent: 0x5fe8ff,
    other: 0x47e8cc,
};
const LIGHT: Colors = Colors {
    bg: 0xf6f9ff,
    panel: 0xffffff,
    rail: 0xe8f1ff,
    hint: 0xe1f8fb,
    soft: 0xd6e8fe,
    line: 0xd7e3f4,
    text: 0x0c2244,
    muted: 0x506985,
    accent: 0x1556db,
    other: 0x007e78,
};

fn row() -> Div {
    div().flex().items_center()
}
fn column() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}
fn icon(name: Glyph, size: f32) -> Icon {
    Icon::new(name).with_size(px(size))
}
fn heading(label: impl Into<SharedString>, color: u32) -> Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(color))
        .child(label.into())
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Pause,
    Stop,
    Hints,
    Notes,
    Collapse,
    Refresh,
    Why,
    Suggest,
    History,
    Pin(usize),
    Dismiss(usize),
    Theme(bool),
    Metrics,
    Question,
    Ask,
    Follow,
}
impl Action {
    fn label(self) -> Option<&'static str> {
        Some(match self {
            Self::Pin(_) => "Toggle pinned hint",
            Self::Dismiss(_) => "Dismiss hint",
            Self::Theme(true) => "Light theme",
            Self::Theme(false) => "Dark theme",
            Self::Question => "Toggle questions",
            Self::History => "Hint history",
            Self::Hints => "Toggle hints",
            Self::Notes => "Toggle live notes",
            Self::Metrics => "Toggle replay metrics",
            _ => return None,
        })
    }
}

struct Meeting {
    tick: usize,
    frozen: bool,
    paused: bool,
    stopped: bool,
    list: ListState,
    selection: TextSelectionHandle,
    light: bool,
    show_hints: bool,
    show_notes: bool,
    collapsed: bool,
    why: bool,
    history: bool,
    seen: [bool; 3],
    pinned: [bool; 3],
    shown: [bool; 3],
    hint_tick: [usize; 3],
    split: f32,
    dragging: bool,
    metrics: bool,
    refreshed: Option<usize>,
    asking: bool,
    input: Entity<InputState>,
    answer: Option<(String, Option<usize>)>,
}

impl Meeting {
    fn new(window: &mut Window, cx: &mut Context<Self>, freeze: bool, tick: usize) -> Self {
        let list = ListState::new(frame(tick).0 + 1, ListAlignment::Top, px(100.));
        list.set_follow_mode(FollowMode::Tail);
        if !freeze {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(150))
                        .await;
                    if this.update(cx, |view, cx| view.advance(cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        Self {
            tick,
            frozen: freeze,
            paused: false,
            stopped: false,
            list,
            selection: TextSelectionHandle::new("", cx),
            light: false,
            show_hints: true,
            show_notes: true,
            collapsed: false,
            why: false,
            history: false,
            seen: [true, true, false],
            pinned: [false; 3],
            shown: [true, true, false],
            hint_tick: [tick; 3],
            split: 0.55,
            dragging: false,
            metrics: false,
            refreshed: None,
            asking: false,
            input: cx.new(|cx| InputState::new(window, cx).placeholder("Ask about the pilot…")),
            answer: None,
        }
    }

    fn advance(&mut self, cx: &mut Context<Self>) {
        if self.paused || self.stopped {
            return;
        }
        self.tick += 1;
        if self.tick.is_multiple_of(40) {
            let count = self.list.item_count();
            self.list.splice(count - 1..count, 2);
        }
        for (i, started) in self.hint_tick.iter().enumerate() {
            if !self.pinned[i] && self.tick - started >= 400 {
                self.shown[i] = false;
            }
        }
        cx.notify();
    }

    fn colors(&self) -> Colors {
        if self.light { LIGHT } else { DARK }
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        use crate::Action::*;
        match action {
            Pause if self.stopped => {
                self.stopped = false;
            }
            Pause => self.paused = !self.paused,
            Stop => {
                self.stopped = true;
                self.paused = false;
                self.tick = 0;
                self.hint_tick.fill(0);
                self.pinned = [false; 3];
                self.shown = [true, true, false];
                self.seen = self.shown;
                self.history = false;
                self.list.reset(TURNS.len() + 1);
                self.list.set_follow_mode(FollowMode::Tail);
                self.refreshed = None;
                self.answer = None;
            }
            Follow => self.list.set_follow_mode(FollowMode::Tail),
            Hints => {
                self.show_hints = self.asking || !self.show_hints;
                self.asking = false;
            }
            Notes => {
                self.show_notes = self.asking || !self.show_notes;
                self.asking = false;
            }
            Collapse => self.collapsed = !self.collapsed,
            Refresh => {
                self.refreshed = Some(self.tick);
                self.collapsed = false;
            }
            Why => self.why = !self.why,
            History => self.history = !self.history,
            Suggest => {
                self.history = false;
                self.hint_tick.fill(self.tick);
                let next = self.shown.iter().position(|v| !v).unwrap_or(0);
                self.shown = self.pinned;
                self.shown[next] = true;
                self.shown[(next + 1) % 3] = true;
                self.seen[next] = true;
                self.seen[(next + 1) % 3] = true;
            }
            Pin(i) => {
                self.pinned[i] = !self.pinned[i];
                self.hint_tick[i] = self.tick;
                self.shown[i] = true;
            }
            Dismiss(i) => {
                self.shown[i] = false;
                self.pinned[i] = false;
            }
            Theme(light) => {
                self.light = light;
                gpui_kit::component::Theme::change(
                    if light {
                        ThemeMode::Light
                    } else {
                        ThemeMode::Dark
                    },
                    Some(window),
                    cx,
                );
            }
            Metrics => self.metrics = !self.metrics,
            Question => self.asking = !self.asking,
            Ask => {
                let q = self.input.read(cx).value().trim().to_owned();
                if !q.is_empty() {
                    self.answer = Some((
                        q,
                        if self.paused || self.stopped || self.frozen {
                            None
                        } else {
                            Some(self.tick)
                        },
                    ));
                }
            }
        }
        cx.notify();
    }

    fn button(
        &self,
        id: impl Into<ElementId>,
        action: Action,
        cx: &Context<Self>,
    ) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement {
        let c = self.colors();
        row()
            .id(id)
            .role(Role::Button)
            .when_some(action.label(), |b, label| b.aria_label(label))
            .test_support()
            .justify_center()
            .gap(px(5.))
            .rounded(px(6.))
            .cursor_pointer()
            .flex_shrink_0()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .h(px(24.))
            .px(px(6.))
            .bg(rgb(c.soft))
            .text_color(rgb(c.accent))
            .hover(move |d| d.bg(rgb(c.line)))
            .on_click(cx.listener(move |view, _, w, cx| view.act(action, w, cx)))
    }

    fn toolbar(&self, width: f32, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut bar = row()
            .h(px(if width < 950. { 49. } else { 53. }))
            .px(px(10.))
            .gap(px(if width < 950. { 6. } else { 14. }))
            .text_color(rgb(c.accent))
            .child(div().px(px(5.)).child(icon(Glyph::PanelLeft, 17.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(c.text))
                    .text_size(px(if width < 900. { 16. } else { 19. }))
                    .child(TITLE),
            );
        for (i, (glyph, label, action)) in [
            (Glyph::SquarePen, "Ask a question", Some(Action::Question)),
            (Glyph::Activity, "Metrics", Some(Action::Metrics)),
            (Glyph::SquareTerminal, "Prompts", None),
            (Glyph::Mic, "Audio  2", None),
            (Glyph::SlidersHorizontal, "Settings", None),
        ]
        .into_iter()
        .enumerate()
        {
            let show = width >= 960. || matches!(i, 0 | 2 | 4);
            let item = row()
                .gap(px(6.))
                .child(icon(glyph, 16.))
                .when(show, |d| d.child(label));
            bar = if let Some(action) = action {
                bar.child(
                    self.button(("top", i), action, cx)
                        .h(px(30.))
                        .text_size(px(13.))
                        .when(!(i == 0 && self.asking || i == 1 && self.metrics), |b| {
                            b.bg(transparent_black())
                        })
                        .child(item),
                )
            } else {
                bar.child(
                    item.px(px(7.))
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD),
                )
            };
        }
        let mut switch = row()
            .border_1()
            .border_color(rgb(c.line))
            .p(px(2.))
            .rounded(px(8.));
        for light in [true, false] {
            switch = switch.child(
                self.button(("theme", light as usize), Action::Theme(light), cx)
                    .size(px(26.))
                    .px_0()
                    .when(light == self.light, |d| {
                        d.bg(rgb(c.accent)).text_color(rgb(c.bg))
                    })
                    .when(light != self.light, |d| {
                        d.bg(transparent_black()).text_color(rgb(c.muted))
                    })
                    .child(icon(if light { Glyph::Sun } else { Glyph::Moon }, 15.)),
            );
        }
        bar.child(switch)
    }

    fn deck(&self, compact: bool, cx: &Context<Self>) -> Div {
        let t = START + self.tick * 150 / 1000;
        let running = !self.paused && !self.stopped;
        let wave = waveform((0..92).map(|i| level(self.tick + i)));
        row()
            .mx(px(10.))
            .px(px(17.))
            .gap(px(16.))
            .h(px(if compact { 49. } else { 63. }))
            .rounded(px(15.))
            .border_1()
            .border_color(rgb(0x245482))
            .bg(linear_gradient(
                110.,
                linear_color_stop(rgb(0x0b2551), 0.),
                linear_color_stop(rgb(0x0e4877), 1.),
            ))
            .text_color(rgb(0xffffff))
            .text_size(px(13.))
            .child(
                row()
                    .gap(px(8.))
                    .child(div().size(px(8.)).rounded_full().bg(rgb(if running {
                        0xff39b6
                    } else {
                        0x2bf5e2
                    })))
                    .child(if self.stopped {
                        "Stopped"
                    } else if running {
                        "Recording"
                    } else {
                        "Paused"
                    }),
            )
            .child(
                div()
                    .font_family("Consolas")
                    .text_size(px(20.))
                    .child(format!("{:02}:{}", t / 3600, time(t % 3600))),
            )
            .child(wave)
            .child(
                self.button("pause", Action::Pause, cx)
                    .rounded_full()
                    .h(px(39.))
                    .px(px(16.))
                    .bg(rgba(0xffffff25))
                    .text_color(rgb(0xffffff))
                    .text_size(px(13.))
                    .child(if self.stopped {
                        "Replay"
                    } else if running {
                        "Pause"
                    } else {
                        "Resume"
                    }),
            )
            .child(
                self.button("stop", Action::Stop, cx)
                    .rounded_full()
                    .h(px(39.))
                    .px(px(16.))
                    .bg(rgb(0xff61ba))
                    .hover(|b| b.bg(rgb(0xff88cc)))
                    .text_color(rgb(0x320020))
                    .text_size(px(13.))
                    .child(div().size(px(12.)).bg(rgb(0x320020)).rounded(px(3.)))
                    .child("Stop"),
            )
    }

    fn transcript(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let (count, speaker, draft) = frame(self.tick);
        let selection = self.selection.clone();
        let mut header = row()
            .justify_between()
            .h(px(24.))
            .child(heading("LIVE TRANSCRIPT", c.muted))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(c.other))
                    .child(format!("Teams · {speaker}")),
            );
        if !self.list.is_following_tail() {
            header = header.child(self.button("follow", Action::Follow, cx).child("Follow ↓"));
        }
        let captions = list(self.list.clone(), move |i, _, _| {
            let preview = i == count;
            let (t, name, words) = turn(i);
            let stamp = if preview { "Now".to_owned() } else { time(t) };
            let line = if preview { draft.as_str() } else { words };
            caption_row(i, &stamp, name, line, preview, &selection, c)
        })
        .flex_1()
        .min_h_0()
        .w_full();
        column()
            .flex_1()
            .px(px(11.))
            .pt(px(9.))
            .gap(px(5.))
            .bg(rgb(c.panel))
            .child(header)
            .child(captions)
            .child(
                row()
                    .h(px(36.))
                    .border_t_1()
                    .border_color(rgb(c.line))
                    .justify_end()
                    .text_color(rgb(c.muted))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(12.))
                    .child("Vocabulary ›"),
            )
    }

    fn hints(&self, compact: bool, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let count = self.shown.iter().filter(|v| **v).count();
        let header = row()
            .gap(px(5.))
            .flex_wrap()
            .child(div().flex_1().child(heading(
                if self.history {
                    "HISTORY".into()
                } else {
                    format!("HINTS · {count}")
                },
                c.other,
            )))
            .child(
                self.button("history", Action::History, cx)
                    .child(icon(Glyph::Clock, 15.)),
            )
            .child(self.button("why", Action::Why, cx).child(if self.why {
                "Hide context"
            } else {
                "Why?"
            }))
            .child(
                self.button("suggest", Action::Suggest, cx)
                    .child(if count > 0 { "New wording" } else { "Get hint" }),
            );
        let mut body = column().id("ideas").overflow_y_scroll().flex_1();
        for (i, &(kind, text, reason)) in HINTS.iter().enumerate() {
            if !(if self.history {
                self.seen[i]
            } else {
                self.shown[i]
            }) {
                continue;
            }
            let remaining = 60usize.saturating_sub((self.tick - self.hint_tick[i]) * 150 / 1000);
            let pinned = self.pinned[i];
            let label = row()
                .h(px(20.))
                .gap(px(5.))
                .w(px(82.))
                .flex_shrink_0()
                .text_size(px(12.))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(if i == 0 { c.accent } else { c.other }))
                .child(icon(
                    if i == 0 {
                        Glyph::Lightbulb
                    } else {
                        Glyph::MessageCircleQuestionMark
                    },
                    15.,
                ))
                .child(kind);
            let mut words = column().flex_1().gap(px(4.)).child(
                div()
                    .font_weight(if i == 0 {
                        FontWeight::BOLD
                    } else {
                        FontWeight::SEMIBOLD
                    })
                    .text_size(px(if compact { 13. } else { 14. }))
                    .line_height(px(if compact { 18. } else { 20. }))
                    .child(SelectableText::new(("idea", i), text)),
            );
            if self.why {
                words = words.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(c.muted))
                        .child(reason),
                );
            }
            if !pinned && !self.history {
                words = words.child(
                    row()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .h(px(4.))
                                .rounded_full()
                                .bg(rgb(c.line))
                                .child(
                                    div()
                                        .h_full()
                                        .rounded_full()
                                        .w(relative(remaining as f32 / 60.))
                                        .bg(rgb(c.accent)),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(c.muted))
                                .child(format!("{remaining} s")),
                        ),
                );
            }
            body = body.child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .py(px(if compact { 6. } else { 8. }))
                    .gap(px(5.))
                    .border_b_1()
                    .border_color(rgb(c.line))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .flex_1()
                            .when(compact, |d| d.flex_col())
                            .child(label)
                            .child(words),
                    )
                    .child(
                        self.button(("pin", i), Action::Pin(i), cx)
                            .px_0()
                            .size(px(24.))
                            .when(!pinned, |d| {
                                d.bg(transparent_black()).text_color(rgb(c.muted))
                            })
                            .child(icon(Glyph::Pin, 15.)),
                    )
                    .when(!self.history, |d| {
                        d.child(
                            self.button(("dismiss", i), Action::Dismiss(i), cx)
                                .px_0()
                                .size(px(24.))
                                .bg(transparent_black())
                                .text_color(rgb(c.muted))
                                .child(icon(Glyph::X, 15.)),
                        )
                    }),
            );
        }
        if count == 0 && !self.history {
            body = body.child(
                div()
                    .mt(px(12.))
                    .text_color(rgb(c.muted))
                    .child("Select “Get hint” for a suggestion."),
            );
        }
        column()
            .size_full()
            .p(px(11.))
            .bg(rgb(c.hint))
            .gap(px(6.))
            .child(header)
            .child(body)
    }

    fn notes(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut pane = column()
            .size_full()
            .bg(rgb(c.panel))
            .p(px(11.))
            .gap(px(5.))
            .child(
                row()
                    .gap(px(5.))
                    .child(div().flex_1().child(heading("LIVE NOTES", c.muted)))
                    .child(self.button("refresh", Action::Refresh, cx).child("Refresh"))
                    .child(
                        self.button("collapse", Action::Collapse, cx)
                            .child(if self.collapsed { "Expand" } else { "Collapse" }),
                    ),
            );
        if !self.collapsed {
            let mut body = column()
                .id("summary")
                .flex_1()
                .overflow_y_scroll()
                .gap(px(11.));
            if let Some(tick) = self.refreshed {
                body = body.child(heading(
                    format!("UPDATED AT {}", time(START + tick * 150 / 1000)),
                    c.muted,
                ));
            }
            for (i, (title, words)) in NOTES.iter().enumerate() {
                body = body.child(
                    column()
                        .flex_shrink_0()
                        .gap(px(5.))
                        .child(
                            div()
                                .text_color(rgb(c.accent))
                                .font_weight(FontWeight::BOLD)
                                .child(*title),
                        )
                        .child(TextView::markdown(("section", i), *words)),
                );
            }
            pane = pane.child(body);
        }
        pane
    }

    fn question(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut box_ = column()
            .p(px(12.))
            .bg(rgb(c.panel))
            .gap(px(9.))
            .child(
                row()
                    .justify_between()
                    .child(heading("ASK A QUESTION", c.muted))
                    .child(self.button("hide-qa", Action::Question, cx).child("Close")),
            )
            .child(
                row()
                    .gap(px(8.))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.input)
                                .id("question")
                                .aria_label("Question"),
                        ),
                    )
                    .child(self.button("ask", Action::Ask, cx).child("Ask")),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(c.muted))
                    .child("Sample response · No request is sent"),
            );
        if let Some((q, at)) = &self.answer {
            let text = "Pilot completion rose from 71% to 78%. The next test will measure whether customers can find the discount field on mobile.";
            let words = text
                .split_whitespace()
                .take(at.map_or(usize::MAX, |start| 1 + self.tick - start))
                .collect::<Vec<_>>()
                .join(" ");
            box_ = box_
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .truncate()
                        .child(q.clone()),
                )
                .child(words);
        }
        box_
    }

    fn rail(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut tools = column()
            .w(px(44.))
            .flex_shrink_0()
            .items_center()
            .py(px(11.))
            .gap(px(5.))
            .bg(rgb(c.rail))
            .text_color(rgb(c.muted))
            .border_l_1()
            .border_color(rgb(c.line));
        let tool = |g| row().size(px(36.)).justify_center().child(icon(g, 19.));
        tools = tools.child(tool(Glyph::SquarePen));
        for (id, g, a, enabled) in [
            (
                "qa",
                Glyph::MessageCircleQuestionMark,
                Action::Question,
                self.asking,
            ),
            (
                "hints",
                Glyph::Lightbulb,
                Action::Hints,
                self.show_hints && !self.asking,
            ),
            (
                "notes",
                Glyph::ListChecks,
                Action::Notes,
                self.show_notes && !self.asking,
            ),
        ] {
            tools = tools.child(
                self.button(id, a, cx)
                    .size(px(36.))
                    .rounded(px(9.))
                    .when(!enabled, |d| {
                        d.bg(transparent_black()).text_color(rgb(c.muted))
                    })
                    .child(icon(g, 19.)),
            );
        }
        tools
            .child(div().flex_1())
            .child(div().w(px(24.)).h(px(1.)).bg(rgb(c.line)))
            .children(
                [
                    Glyph::ClipboardCheck,
                    Glyph::Layers,
                    Glyph::BookOpen,
                    Glyph::SquareTerminal,
                    Glyph::Mic,
                    Glyph::ChartColumn,
                    Glyph::KeyRound,
                ]
                .map(tool),
            )
    }
}

impl Render for Meeting {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors();
        let size = window.viewport_size();
        let width = f32::from(size.width);
        let compact = width < 950. || width >= 1364.;
        let top = if width < 950. { 114. } else { 132. } + if self.metrics { 32. } else { 0. };
        let available = f32::from(size.height) - top - 8.;
        let mut panes = div()
            .flex()
            .flex_1()
            .min_h_0()
            .gap(px(1.))
            .bg(rgb(c.line))
            .border_t_1()
            .border_color(rgb(c.line))
            .child(self.transcript(cx));
        if self.asking {
            panes = panes.child(self.question(cx).w(relative(0.5)));
        } else if self.show_notes && self.show_hints && width >= 1364. {
            panes = panes
                .child(self.hints(compact, cx).w(relative(0.263)))
                .child(self.notes(cx).w(relative(0.313)));
        } else if self.show_notes || self.show_hints {
            let mut side = column().w(relative(0.5)).bg(rgb(c.bg));
            if self.show_hints {
                let height = if !self.show_notes {
                    available + 8.
                } else if self.collapsed {
                    available + 8. - 48.
                } else {
                    self.split * available
                };
                side = side.child(self.hints(compact, cx).h(px(height)).flex_shrink_0());
            }
            if self.show_hints && self.show_notes && !self.collapsed {
                side = side.child(
                    row()
                        .h(px(8.))
                        .justify_center()
                        .id("splitter")
                        .test_support()
                        .cursor_row_resize()
                        .flex_shrink_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|view, _, _, _| view.dragging = true),
                        )
                        .child(div().w(px(36.)).h(px(3.)).rounded_full().bg(rgb(c.muted))),
                );
            }
            if self.show_notes {
                side = side.child(self.notes(cx).flex_1());
            }
            panes = panes.child(side);
        }
        let mut header = column()
            .h(px(top))
            .flex_shrink_0()
            .child(self.toolbar(width, cx))
            .child(self.deck(width < 950., cx));
        if self.metrics {
            header = header.child(
                row()
                    .px(px(15.))
                    .h(px(40.))
                    .text_size(px(12.))
                    .text_color(rgb(c.muted))
                    .child(format!(
                        "Sample replay   ·   {} turns   ·   Level {:.0}%   ·   150 ms updates",
                        self.list.item_count() - 1,
                        level(self.tick + 91) * 100.
                    )),
            );
        }
        row()
            .size_full()
            .items_stretch()
            .bg(rgb(c.bg))
            .text_color(rgb(c.text))
            .text_size(px(14.))
            .font_family("Segoe UI")
            .on_mouse_move(cx.listener(move |v, event: &MouseMoveEvent, _, cx| {
                if v.dragging && event.dragging() {
                    v.split = ((f32::from(event.position.y) - top) / available).clamp(0.24, 0.78);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, _, _, _| v.dragging = false),
            )
            .child(column().flex_1().child(header).child(panes))
            .child(self.rail(cx))
    }
}

fn waveform(peaks: impl Iterator<Item = f32>) -> Div {
    let mut wave = row().flex_1().min_w_0().justify_between();
    for (i, peak) in peaks.enumerate() {
        let mix = (i as f32 * 0.065).sin().powi(2);
        let tint = rgb(0x38b2ff).blend(rgb(0x5cffdb).opacity(mix));
        wave = wave.child(
            div()
                .rounded_full()
                .bg(tint)
                .w(relative(0.0058))
                .h(px(3. + peak * 32.)),
        );
    }

    wave
}

fn caption_row(
    i: usize,
    stamp: &str,
    name: &str,
    line: &str,
    preview: bool,
    selection: &TextSelectionHandle,
    c: Colors,
) -> AnyElement {
    let prefix = format!("{stamp}     ");
    let text = format!("{prefix}{name}   {line}");
    let color = if name == "Me" { c.accent } else { c.other };
    let run = SelectableText::with_handle(("caption", i), selection.clone(), text)
        .document_order(i as u64)
        .highlights([
            (
                0..stamp.len(),
                HighlightStyle {
                    color: Some(rgb(if preview { c.accent } else { c.muted }).into()),
                    ..Default::default()
                },
            ),
            (
                prefix.len()..prefix.len() + name.len(),
                HighlightStyle {
                    color: Some(rgb(color).into()),
                    font_weight: Some(FontWeight::BOLD),
                    ..Default::default()
                },
            ),
        ]);
    div()
        .w_full()
        .px(px(6.))
        .when(!preview, |d| d.pb(px(6.)))
        .line_height(px(23.))
        .when(preview, |d| {
            d.bg(rgb(c.soft))
                .border_l_2()
                .border_color(rgb(c.accent))
                .rounded(px(4.))
        })
        .child(run)
        .into_any_element()
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let demo = args
        .iter()
        .any(|a| matches!(a.as_str(), "--demo" | "--freeze" | "--long"));
    let benchmark = args
        .windows(2)
        .find(|a| a[0] == "--benchmark")
        .map(|a| std::path::PathBuf::from(&a[1]));
    let seconds = args
        .windows(2)
        .find(|a| a[0] == "--seconds")
        .and_then(|a| a[1].parse::<u64>().ok());
    let freeze = args.iter().any(|a| a == "--freeze");
    let tick = if args.iter().any(|a| a == "--long") {
        24000
    } else {
        0
    };
    let (w, h) = args
        .windows(3)
        .find(|a| a[0] == "--size")
        .map(|a| (a[1].parse().unwrap_or(1100.), a[2].parse().unwrap_or(820.)))
        .unwrap_or((1100., 820.));
    gpui_kit::application()
        .with_assets(AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(760.), px(600.))),
                focus: false,
                ..Default::default()
            };
            if !demo {
                gpui_kit::open_window(options, cx, move |window, cx| {
                    window.set_window_title("Minuta · GPUI recorder");
                    let view = cx.new(|cx| studio::Studio::new(benchmark, seconds, cx));
                    let weak = view.downgrade();
                    window.on_window_should_close(cx, move |_, cx| {
                        weak.update(cx, |v, cx| v.request_close(cx)).unwrap_or(true)
                    });
                    view
                })
                .detach_and_log_err(cx);
                return;
            }
            gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_window_title("Minuta · GPUI meeting replay");
                cx.new(|cx| Meeting::new(window, cx, freeze, tick))
            })
            .detach_and_log_err(cx);
        });
}
