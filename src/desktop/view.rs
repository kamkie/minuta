use super::*;
use gpui_kit::component::tooltip::Tooltip;

#[derive(Clone, Copy)]
pub(super) struct Colors {
    pub bg: u32,
    pub panel: u32,
    pub rail: u32,
    pub hint: u32,
    pub soft: u32,
    pub line: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub other: u32,
}
const DARK: Colors = Colors {
    bg: 0x080f20,
    panel: 0x111e35,
    rail: 0x0c172e,
    hint: 0x0a3045,
    soft: 0x163653,
    line: 0x243958,
    text: 0xebf5ff,
    muted: 0x99b3d2,
    accent: 0x68e8ff,
    other: 0x35e9de,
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

pub(super) fn row() -> Div {
    div().flex().items_center()
}
pub(super) fn column() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}

pub(super) fn icon(id: &str, size: f32) -> Svg {
    let id = match id {
        "sound" | "sourceQuick" | "toolAudio" => "mic",
        "all" | "files" => "folder",
        "modelQuick" => "wave",
        _ => id,
    };
    svg()
        .data(asset(id).as_bytes())
        .text_color(rgb(DARK.accent))
        .size(px(size))
        .flex_shrink_0()
}
pub(super) fn heading(label: impl Into<String>, color: u32) -> Div {
    div()
        .flex_shrink_0()
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(color))
        .child(label.into().to_uppercase())
}
pub(super) fn clock(ms: u64) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

pub(super) fn stamp(id: &str) -> String {
    let Ok(d) = chrono::NaiveDateTime::parse_from_str(id, "%Y%m%d%H%M%S%3f") else {
        return id.into();
    };
    d.format(tr("%Y-%m-%d · %H:%M", "%d.%m.%Y · %H:%M"))
        .to_string()
}
fn today() -> String {
    use chrono::Datelike;
    let date = chrono::Local::now();
    if crate::i18n::current() == crate::i18n::Language::English {
        return date.format("%A, %B %-d").to_string();
    }
    let days = [
        "Poniedziałek",
        "Wtorek",
        "Środa",
        "Czwartek",
        "Piątek",
        "Sobota",
        "Niedziela",
    ];
    let months = [
        "stycznia",
        "lutego",
        "marca",
        "kwietnia",
        "maja",
        "czerwca",
        "lipca",
        "sierpnia",
        "września",
        "października",
        "listopada",
        "grudnia",
    ];
    format!(
        "{}, {} {}",
        days[date.weekday().num_days_from_monday() as usize],
        date.day(),
        months[date.month0() as usize]
    )
}

impl Desktop {
    pub(super) fn colors(&self) -> Colors {
        if self.prefs.light { LIGHT } else { DARK }
    }
    pub(super) fn primary(&self) -> u32 {
        if self.prefs.light { 0x1556db } else { 0x43e7f3 }
    }
    pub(super) fn ink(&self) -> u32 {
        if self.prefs.light { 0xffffff } else { 0x041a33 }
    }
    pub(super) fn control<I: Into<String>, L: Into<String>>(
        &self,
        id: I,
        title: L,
        active: bool,
        enabled: bool,
        cx: &Context<Self>,
    ) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement + use<I, L> {
        let id = id.into();
        let label = title.into();
        let c = self.colors();
        row()
            .id(SharedString::from(id.clone()))
            .role(Role::Button)
            .aria_label(label.clone())
            .test_support()
            .flex_shrink_0()
            .min_w_0()
            .rounded(px(9.))
            .gap(px(7.))
            .h(px(34.))
            .px(px(9.))
            .justify_center()
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(c.accent))
            .when(active, |d| d.bg(rgb(c.soft)))
            .when(!enabled, |d| d.opacity(0.55))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|d| d.bg(rgb(c.soft)))
                    .tooltip(move |w, cx| Tooltip::new(label.clone()).build(w, cx))
                    .on_click(cx.listener(move |v, _, w, cx| v.click(&id, w, cx)))
            })
    }
    pub(super) fn button<I: Into<String>, L: Into<String>>(
        &self,
        id: I,
        label: L,
        on: bool,
        cx: &Context<Self>,
    ) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement + use<I, L> {
        let label = label.into();
        self.control(id.into(), label.clone(), false, true, cx)
            .when(on, |d| {
                d.bg(rgb(self.primary()))
                    .text_color(rgb(self.ink()))
                    .hover(|d| d.bg(rgb(self.primary())).opacity(0.86))
            })
            .child(div().truncate().child(label))
    }
    pub(super) fn toggle(
        &self,
        id: &str,
        label: &str,
        on: bool,
        cx: &Context<Self>,
    ) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement + use<> {
        let enabled = !matches!(
            id,
            "voices" | "teams" | "adaptive" | "analysis" | "auto-repair"
        ) || !self.recording;
        self.check(format!("toggle/{id}"), label.to_owned(), on, enabled, cx)
    }
    pub(super) fn check(
        &self,
        id: String,
        label: String,
        on: bool,
        enabled: bool,
        cx: &Context<Self>,
    ) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement + use<> {
        let c = self.colors();
        self.control(id, label.clone(), on, enabled, cx)
            .justify_start()
            .h_auto()
            .min_h(px(35.))
            .py(px(6.))
            .text_color(rgb(if on { c.accent } else { c.text }))
            .child(
                div()
                    .flex_shrink_0()
                    .size(px(16.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(rgb(if on { c.accent } else { c.muted }))
                    .when(on, |d| d.bg(rgb(c.accent)).text_color(rgb(c.bg)).child("✓"))
                    .text_center()
                    .line_height(px(14.)),
            )
            .child(div().flex_1().child(label))
    }
    pub(super) fn field(&self, id: &'static str, label: &'static str) -> Div {
        column()
            .gap(px(5.))
            .flex_shrink_0()
            .when(!label.is_empty(), |d| {
                d.child(div().font_weight(FontWeight::SEMIBOLD).child(label))
            })
            .child(if let Some(e) = self.areas.get(id) {
                Textarea::new(e).into_any_element()
            } else {
                Input::new(&self.fields[id])
                    .id(id)
                    .aria_label(label)
                    .readonly(self.recording && matches!(id, "context" | "pair"))
                    .into_any_element()
            })
    }
    pub(super) fn small(&self, s: impl Into<SharedString>) -> Div {
        div()
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(rgb(self.colors().muted))
            .child(s.into())
    }
    fn library(&self, width: f32, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let idle = !self.recording && self.busy.is_none();
        let mut list = column().id("list").overflow_y_scroll().flex_1();
        if self.history.is_empty() {
            list = list.child(
                div()
                    .p(px(7.))
                    .text_color(rgb(c.muted))
                    .text_size(px(13.))
                    .child(t("Your recordings and notes will appear here.")),
            );
        }
        for m in &self.history {
            list = list.child(
                self.control(
                    format!("open/{}", m.id),
                    m.title.clone(),
                    self.id.as_ref() == Some(&m.id),
                    idle && self.processing.is_none(),
                    cx,
                )
                .flex_col()
                .items_start()
                .h(px(60.))
                .gap(px(4.))
                .child(div().w_full().truncate().child(m.title.clone()))
                .child(self.small(stamp(&m.id)).font_weight(FontWeight::NORMAL)),
            );
        }
        let mut d = column()
            .w(px(width))
            .h_full()
            .flex_shrink_0()
            .bg(rgb(c.rail))
            .border_r_1()
            .border_color(rgb(c.line))
            .px(px(if width < 200. { 12. } else { 16. }))
            .pt(px(28.))
            .pb(px(18.))
            .child(
                row()
                    .pl(px(6.))
                    .gap(px(10.))
                    .mb(px(30.))
                    .child(
                        row()
                            .justify_center()
                            .size(px(34.))
                            .rounded(px(10.))
                            .bg(rgb(if self.prefs.light { 0x1556db } else { 0x123c78 }))
                            .text_color(rgb(0x4af5f1))
                            .child(icon("wave", 24.)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(23.))
                            .font_weight(FontWeight::BOLD)
                            .child("Minuta"),
                    )
                    .child(
                        self.control(
                            "modal/locale",
                            t("Interface language"),
                            false,
                            idle && self.processing.is_none(),
                            cx,
                        )
                        .border_1()
                        .border_color(rgb(c.line))
                        .h(px(30.))
                        .px(px(6.))
                        .text_size(px(12.))
                        .child(tr("EN", "PL")),
                    ),
            )
            .child(
                self.control(
                    "new",
                    t("New meeting"),
                    false,
                    idle && self.processing.is_none(),
                    cx,
                )
                .h(px(42.))
                .bg(rgb(0x1556db))
                .text_color(rgb(0xffffff))
                .hover(|d| d.bg(rgb(0x1e6af0)))
                .child(div().text_size(px(20.)).child("＋"))
                .child(t("New meeting")),
            )
            .child(
                self.control("modal/teams", t("Test Teams"), false, idle, cx)
                    .mt(px(10.))
                    .h(px(42.))
                    .border_1()
                    .border_color(rgb(c.line))
                    .bg(rgb(c.panel))
                    .child(icon("testTeams", 17.))
                    .child(t("Test Teams")),
            )
            .child(
                heading(t("Recent meetings"), c.muted)
                    .ml(px(7.))
                    .mt(px(32.))
                    .mb(px(12.)),
            )
            .child(list);
        for (id, glyph, label) in [
            ("panel/keys", "menuKeys", t("API keys")),
            ("panel/costs", "spending", t("API costs")),
            ("all", "all", t("Meetings folder")),
            ("modal/updates", "updates", t("Updates")),
        ] {
            let update = id == "modal/updates";
            let title = if update && let Some(v) = self.update["available"].as_str() {
                format!("{}{}", t("Download "), v)
            } else {
                label.into()
            };
            d = d.child(
                self.control(
                    id,
                    label,
                    update && self.update["available"].is_string(),
                    !update || idle,
                    cx,
                )
                .h(px(39.))
                .justify_start()
                .when(id == "all", |d| {
                    d.mt(px(3.))
                        .border_t_1()
                        .border_color(rgb(c.line))
                        .rounded_none()
                })
                .child(icon(glyph, 17.).text_color(rgb(c.accent)))
                .child(title),
            );
        }
        d
    }
    fn rail(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut rail = column()
            .w(px(44.))
            .flex_shrink_0()
            .bg(rgb(if self.prefs.light { 0xf6f9ff } else { 0x0b152a }))
            .border_l_1()
            .border_color(rgb(c.line))
            .items_center()
            .py(px(12.))
            .gap(px(5.));
        for (name, page, label, key) in [
            ("toolNotes", Page::Notes, "My notes", "panel/notes"),
            ("toolQA", Page::Ask, "Questions", "panel/qa"),
            ("toolHint", Page::Hints, "Hint", "hide-hints"),
            ("toolSummary", Page::Transcript, "Live notes", "hide-notes"),
            (
                "toolTopics",
                Page::Topics,
                "Meeting goal and topics",
                "panel/topics",
            ),
            (
                "toolModels",
                Page::Models,
                "Models and account",
                "panel/models",
            ),
            (
                "toolTerms",
                Page::Language,
                "Languages and vocabulary",
                "panel/terms",
            ),
            ("toolPrompts", Page::Prompts, "Prompts", "panel/prompts"),
            ("toolAudio", Page::Audio, "Audio", "panel/audio"),
            (
                "toolCosts",
                Page::Costs,
                "Costs and response times",
                if self.id.is_some() {
                    "panel/bill"
                } else {
                    "panel/costs"
                },
            ),
            ("toolKeys", Page::Keys, "API keys", "panel/keys"),
        ] {
            let live = matches!(
                page,
                Page::Notes | Page::Ask | Page::Hints | Page::Transcript
            );
            if live && (!self.recording || (page != Page::Notes && !self.prefs.analysis)) {
                continue;
            }
            if page == Page::Topics && self.recording {
                rail = rail
                    .child(div().flex_1())
                    .child(div().w(px(24.)).h(px(1.)).bg(rgb(c.line)));
            }
            let active = match page {
                Page::Hints => !self.ui.no_hints,
                Page::Transcript => !self.ui.no_summary,
                _ => self.ui.visible(page),
            };
            rail = rail.child(
                self.control(key, t(label), active, true, cx)
                    .size(px(36.))
                    .p_0()
                    .text_color(rgb(if active { c.accent } else { c.muted }))
                    .child(icon(name, 20.).text_color(rgb(if active {
                        c.accent
                    } else {
                        c.muted
                    }))),
            );
        }
        rail
    }
    fn toolbar(&self, width: f32, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let small = width <= 680.;
        let visible = self.sidebar && self.ui.sidebar(self.ui.width + width + 51.) > 0.;
        let mut bar = row()
            .gap(px(if small { 3. } else { 9. }))
            .h(px(34.))
            .flex_shrink_0()
            .child(
                self.control("sidebar", t("Meeting list"), visible, true, cx)
                    .px(px(6.))
                    .child(icon("toggleMeetings", 17.).text_color(rgb(c.accent))),
            );
        let title = if self.recording {
            let name = self.get("title", cx);
            if name.trim().is_empty() {
                t("New meeting").into()
            } else {
                name
            }
        } else if small {
            String::new()
        } else {
            self.id.as_deref().map(stamp).unwrap_or_else(today)
        };
        bar = bar.child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.))
                .text_color(rgb(c.muted))
                .when(self.recording, |d| {
                    d.text_size(px(if small { 15. } else { 19. }))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(c.text))
                })
                .child(title),
        );
        for (id, glyph, title, on) in [
            (
                "panel/qa",
                "historyQA",
                if self.ui.visible(Page::Ask) {
                    "Hide questions"
                } else {
                    "Ask a question"
                },
                self.ui.visible(Page::Ask),
            ),
            (
                "toggle/metrics",
                "toggleMetrics",
                "Metrics",
                self.prefs.metrics,
            ),
            (
                "panel/prompts",
                "editPrompts",
                "Prompts",
                self.ui.visible(Page::Prompts),
            ),
            (
                "panel/audio",
                "sound",
                "Audio",
                self.ui.visible(Page::Audio),
            ),
            (
                "settings",
                "settings",
                "Settings",
                self.ui.docked()
                    && self
                        .ui
                        .panels
                        .iter()
                        .any(|p| !matches!(p, Page::Notes | Page::Ask)),
            ),
        ] {
            if !self.recording && !matches!(glyph, "sound" | "settings")
                || glyph == "historyQA" && !self.prefs.analysis
            {
                continue;
            }
            let show = if self.recording {
                width > 700. || (width > 550. && glyph != "toggleMetrics")
            } else {
                width > 440.
            };
            bar = bar.child(
                self.control(id, t(title), on, self.busy.is_none(), cx)
                    .px(px(if small { 5. } else { 9. }))
                    .child(icon(glyph, 17.).text_color(rgb(c.accent)))
                    .when(show, |d| d.child(t(title)))
                    .when(glyph == "sound" && width > 550., |d| {
                        d.child(
                            div()
                                .text_size(px(11.))
                                .px(px(5.))
                                .py(px(2.))
                                .rounded(px(5.))
                                .bg(rgb(c.soft))
                                .child(self.prefs.ids.len().to_string()),
                        )
                    }),
            );
        }
        let mut themes = row()
            .border_1()
            .border_color(rgb(c.line))
            .rounded(px(10.))
            .p(px(3.));
        for (id, glyph, name, active) in [
            ("theme/light", "themeLight", "Light theme", self.prefs.light),
            ("theme/dark", "themeDark", "Dark theme", !self.prefs.light),
        ] {
            themes = themes.child(
                self.control(id, t(name), false, true, cx)
                    .size(px(25.))
                    .p_0()
                    .rounded(px(7.))
                    .text_color(rgb(c.muted))
                    .when(active, |d| {
                        d.bg(rgb(self.primary())).text_color(rgb(self.ink()))
                    })
                    .child(icon(glyph, 16.).text_color(rgb(if active {
                        self.ink()
                    } else {
                        c.muted
                    }))),
            );
        }
        bar.child(themes)
    }

    pub(super) fn divider(&self, axis: Split, space: f32, cx: &Context<Self>) -> impl IntoElement {
        let horizontal = axis == Split::Width;
        let start = match axis {
            Split::Width => self.ui.width,
            Split::Tools => self.ui.tool_share,
            Split::Live => self.prefs.hint_share,
        };
        let c = self.colors();
        row()
            .id(SharedString::from(format!("divider-{axis:?}")))
            .test_support()
            .justify_center()
            .flex_shrink_0()
            .bg(rgb(c.bg))
            .when(horizontal, |d| d.w(px(7.)).h_full().cursor_col_resize())
            .when(!horizontal, |d| d.h(px(8.)).w_full().cursor_row_resize())
            .hover(|d| d.bg(rgb(c.soft)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                    w.focus(&v.focus, cx);
                    v.ui.handle = Some(axis);
                    if e.click_count == 2 {
                        v.resize(
                            axis,
                            match axis {
                                Split::Width => 0.,
                                Split::Live => 0.55,
                                Split::Tools => 0.5,
                            },
                        );
                        v.ui.drag = None;
                        cx.notify();
                        return;
                    }
                    v.ui.drag = Some((
                        axis,
                        if horizontal {
                            e.position.x.into()
                        } else {
                            e.position.y.into()
                        },
                        start,
                        space.max(1.),
                    ));
                }),
            )
            .child(if horizontal {
                div().w(px(1.)).h_full().bg(rgb(c.line))
            } else {
                div().w(px(36.)).h(px(3.)).rounded_full().bg(rgb(c.muted))
            })
    }
    pub(super) fn deck(&self, width: f32, height: f32, cx: &Context<Self>) -> Div {
        let live = self.recording;
        let narrow = width <= 680.;
        let tight = height <= 700.;
        let label = self.busy.unwrap_or_else(|| {
            if !live {
                t("Ready to record")
            } else if self.paused {
                t("Paused")
            } else {
                t("Recording")
            }
        });
        let status = row()
            .gap(px(if narrow { 5. } else { 9. }))
            .child(
                div()
                    .size(px(7.))
                    .rounded_full()
                    .bg(rgb(if live && !self.paused {
                        0xff39b6
                    } else {
                        0x2bf5e2
                    })),
            )
            .child(
                div()
                    .text_size(px(if width < 400. { 11. } else { 13. }))
                    .child(label),
            );
        let clock = div()
            .text_size(px(if narrow { 17. } else { 22. }))
            .font_family("Consolas")
            .font_weight(FontWeight::MEDIUM)
            .child(clock(self.ms()));
        let mut deck = div()
            .flex()
            .flex_shrink_0()
            .rounded(px(if live { 15. } else { 21. }))
            .text_color(rgb(0xffffff))
            .border_1()
            .border_color(rgb(0x24518a))
            .bg(linear_gradient(
                112.,
                linear_color_stop(rgb(0x0b2551), 0.),
                linear_color_stop(rgb(0x0c497d), 1.),
            ));
        let wave_h = if live {
            if tight { 32. } else { 36. }
        } else {
            (height * 0.09).clamp(54., 95.)
        };
        let mut wave = row().h(px(wave_h)).justify_between().min_w_0();
        for (i, p) in self.peaks.iter().enumerate() {
            let x = i as f32;
            let env = (x * std::f32::consts::PI / 92.).sin();
            let value = if live {
                *p
            } else {
                env * (0.12 + 0.88 * (x * 0.133 + 0.7).sin().powi(4))
                    * (0.34 + 0.64 * (x * 1.7).cos().abs())
            };
            let mix = (x * 0.065).sin().powi(2);
            let color = rgb(0x38b2ff).blend(rgb(0x5cffdb).opacity(mix));
            wave = wave.child(
                div()
                    .rounded_full()
                    .w(relative(0.00576))
                    .min_w(px(2.))
                    .bg(color)
                    .opacity(if live { 0.97 } else { 0.58 + 0.42 * env })
                    .h(px(
                        (wave_h * value * 0.94).max(1.) + if live { 2. } else { 3.5 }
                    )),
            );
        }
        let available = self.busy.is_none();
        if live {
            let pause = if self.paused { t("Resume") } else { t("Pause") };
            let mut actions = row().gap(px(if narrow { 4. } else { 9. }));
            for (id, text) in [("pause", pause), ("stop", t("Stop"))] {
                let stop = id == "stop";
                actions = actions.child(
                    self.control(id, text, false, available, cx)
                        .rounded_full()
                        .h(px(if narrow { 32. } else { 39. }))
                        .px(px(if narrow { 8. } else { 16. }))
                        .text_size(px(if narrow { 12. } else { 13. }))
                        .bg(if stop {
                            rgba(0xff62baff)
                        } else {
                            rgba(0xffffff22)
                        })
                        .text_color(rgb(if stop { 0x31001c } else { 0xffffff }))
                        .hover(|d| {
                            d.opacity(0.8).bg(if stop {
                                rgba(0xff86d0ff)
                            } else {
                                rgba(0xffffff44)
                            })
                        })
                        .when(stop, |d| {
                            d.child(div().size(px(11.)).rounded(px(2.)).bg(rgb(0x31001c)))
                        })
                        .child(text),
                );
            }
            deck = deck
                .items_center()
                .gap(px(if narrow { 6. } else { 18. }))
                .h(px(if tight { 49. } else { 63. }))
                .px(px(if narrow { 8. } else { 17. }))
                .child(status)
                .child(clock);
            if width > 430. {
                deck = deck.child(wave.flex_1());
            } else {
                deck = deck.child(div().flex_1());
            }
            deck.child(actions)
        } else {
            deck.flex_col()
                .py(px(17.))
                .px(px(25.))
                .child(
                    row()
                        .justify_between()
                        .h(px(26.))
                        .child(status)
                        .child(clock),
                )
                .child(wave.w_full().mt(px(8.)).mb(px(15.)))
                .child(
                    row().justify_center().child(
                        self.control(
                            "start",
                            t("Start recording"),
                            false,
                            available && self.needs(cx).is_none() && !self.prefs.ids.is_empty(),
                            cx,
                        )
                        .h(px(45.))
                        .px(px(22.))
                        .gap(px(10.))
                        .text_size(px(14.))
                        .rounded_full()
                        .bg(linear_gradient(
                            110.,
                            linear_color_stop(rgb(0x2bf3d0), 0.),
                            linear_color_stop(rgb(0x42ddff), 1.),
                        ))
                        .hover(|d| d.bg(rgb(0x54f5ee)))
                        .text_color(rgb(0x031c3d))
                        .child(div().size(px(12.)).rounded_full().bg(rgb(0x031c3d)))
                        .child(t("Start recording")),
                    ),
                )
        }
    }
    fn home(&self, width: f32, h: f32, w: &Window, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let title = self.get("title", cx);
        let config = self.config(cx);
        let local = config.model == "whisper";
        let profile = match self.prefs.account.as_str() {
            "personal" => t("Personal"),
            "work" => t("Work"),
            _ => t("Choose an account"),
        };
        let chosen = self
            .prefs
            .ids
            .iter()
            .map(|id| {
                self.devices
                    .iter()
                    .find(|d| &d.0 == id)
                    .map_or(t("Disconnected device"), |d| d.1.as_str())
            })
            .collect::<Vec<_>>()
            .join(" · ");
        let mut quick = column()
            .flex_shrink_0()
            .bg(rgb(c.panel))
            .border_1()
            .border_color(rgb(c.line))
            .rounded(px(16.))
            .px(px(18.));
        let model = if local { "Whisper" } else { &config.model };
        let tag = if local && !self.prefs.analysis {
            format!("{model}{}", t(" · local"))
        } else {
            format!("{model} · {profile}")
        };
        let languages = if config.languages.is_empty() {
            t("Detect").into()
        } else {
            config.languages.join(" + ").to_uppercase()
        };
        for (p, id, glyph, label, detail) in [
            (
                Page::Audio,
                "panel/audio",
                "mic",
                "Audio",
                if chosen.is_empty() {
                    t("Choose devices").into()
                } else {
                    chosen
                },
            ),
            (
                Page::Models,
                "panel/models",
                "wave",
                "Models and account",
                tag,
            ),
            (
                Page::Language,
                "panel/terms",
                "languageQuick",
                "Languages and vocabulary",
                format!(
                    "{languages}{}{}",
                    t(" · Terms: "),
                    actions::entries(&self.get("words", cx)).len()
                ),
            ),
        ] {
            quick = quick.child(
                self.control(id, t(label), self.ui.visible(p), true, cx)
                    .justify_start()
                    .p_0()
                    .px(px(4.))
                    .h(px(72.))
                    .gap(px(15.))
                    .rounded_none()
                    .when(p != Page::Audio, |d| {
                        d.border_t_1().border_color(rgb(c.line))
                    })
                    .child(
                        div()
                            .text_color(rgb(c.other))
                            .child(icon(glyph, 20.).text_color(rgb(c.other))),
                    )
                    .child(
                        column()
                            .flex_1()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .text_color(rgb(if self.ui.visible(p) {
                                        c.accent
                                    } else {
                                        c.text
                                    }))
                                    .child(t(label)),
                            )
                            .child(
                                self.small(detail)
                                    .truncate()
                                    .font_weight(FontWeight::NORMAL),
                            ),
                    )
                    .child(div().text_size(px(20.)).text_color(rgb(c.muted)).child("›")),
            );
        }
        let mut notice = if local {
            t("Whisper processes audio locally. ").to_string()
        } else {
            format!(
                "{}{}. ",
                t("Audio is sent to "),
                super::settings::brand(&config.model)
            )
        };
        if self.prefs.analysis {
            let mut providers = Vec::new();
            for (key, _) in migration::MODELS.iter().skip(1) {
                let model = self.get(key, cx);
                let name = super::settings::brand(&model);
                if !model.is_empty() && !providers.contains(&name) {
                    providers.push(name);
                }
            }
            if !providers.is_empty() {
                notice.push_str(&format!(
                    "{}{}. ",
                    t("Transcripts and prompts are sent to "),
                    providers.join(", ")
                ));
            }
            if self.prefs.final_notes {
                notice.push_str(t("Full notes also include your own notes, vocabulary and selected questions or answers. "));
            }
        }
        if !local || self.prefs.analysis {
            notice.push_str(t("API usage incurs charges. "));
        }
        notice.push_str(t("Let participants know you are recording."));
        let editor = &self.fields["title"];
        let mut d = column()
            .flex_shrink_0()
            .child(div().h(px(45.)).my(px(16.)).child(
                if editor.read(cx).focus_handle(cx).is_focused(w) {
                    Input::new(editor)
                        .appearance(false)
                        .h(px(45.))
                        .with_size(px(36.))
                        .aria_label(t("Meeting title"))
                        .into_any_element()
                } else {
                    div()
                        .id("title")
                        .role(Role::Button)
                        .aria_label(t("Meeting title"))
                        .test_support()
                        .cursor_text()
                        .truncate()
                        .on_click(cx.listener(|v, _, w, cx| {
                            v.fields["title"].update(cx, |e, cx| e.focus(w, cx));
                            cx.notify();
                        }))
                        .text_size(px(if width <= 680. { 24. } else { 36. }))
                        .line_height(px(45.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(if title.is_empty() {
                            t("New meeting").into()
                        } else {
                            title
                        })
                        .into_any_element()
                },
            ))
            .child(self.deck(width, h, cx))
            .child(
                heading(t("Before the meeting"), c.muted)
                    .mt(px(25.))
                    .mb(px(10.)),
            )
            .child(quick)
            .child(
                self.button("panel/topics", t("Meeting goal and topics ›"), false, cx)
                    .justify_start()
                    .p_0()
                    .mt(px(3.)),
            )
            .child(self.small(notice).mt(px(10.)));
        if let Some(reason) = self.needs(cx) {
            let key = if reason.starts_with(t("Missing API key")) {
                "panel/keys"
            } else {
                "settings"
            };
            d = d.child(self.button(key, reason, true, cx).mt(px(9.)));
        }
        d
    }
}
impl Render for Desktop {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors();
        let width = f32::from(w.viewport_size().width);
        let h = f32::from(w.viewport_size().height);
        self.ui.width = Workspace::width(width, self.prefs.panel_width);
        let side = if self.sidebar {
            self.ui.sidebar(width)
        } else {
            0.
        };
        let dock = if self.ui.docked() {
            self.ui.width + 7.
        } else {
            0.
        };
        let available = (width - 44. - side - dock).max(1.);
        let pad = if self.recording {
            10.
        } else if dock > 0. {
            14.
        } else if width <= 900. {
            20.
        } else {
            (width * 0.04).clamp(22., 48.)
        };
        let content = if self.recording {
            available
        } else {
            available.min(1100.)
        };
        let inner = content - 2. * pad;
        let mut body = column()
            .w(px(content))
            .h_full()
            .pt(px(if self.recording {
                if h <= 700. { 6. } else { 10. }
            } else {
                24.
            }))
            .child(
                div()
                    .id("toolbar")
                    .px(px(pad))
                    .child(self.toolbar(inner, cx)),
            );
        if let Some(error) = (!self.message.is_empty())
            .then_some(self.message.as_str())
            .or_else(|| self.meter["error"].as_str().filter(|_| self.recording))
        {
            body = body.child(
                row()
                    .px(px(pad))
                    .bg(rgb(c.soft))
                    .child(div().flex_1().child(error.to_string()))
                    .child(self.button("dismiss", "×", false, cx)),
            );
        }
        if self.recording {
            body = body.child(self.live_view(content, h, cx));
        } else if self.id.is_some() {
            body = body.child(self.result_view(inner, h, cx).mx(px(pad)));
        } else {
            body = body.child(
                column()
                    .id("setup")
                    .overflow_y_scroll()
                    .flex_1()
                    .px(px(pad))
                    .pb(px(24.))
                    .child(self.home(inner, h, w, cx)),
            );
        }
        let mut screen = row()
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .items_stretch()
            .bg(rgb(c.bg))
            .text_color(rgb(c.text))
            .text_size(px(14.))
            .font_family("Segoe UI")
            .capture_key_down(cx.listener(|v, e: &KeyDownEvent, w, cx| v.hotkey(e, w, cx)))
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, _, cx| {
                if let Some((axis, pos, initial, space)) = v.ui.drag
                    && e.dragging()
                {
                    let delta = if axis == Split::Width {
                        pos - f32::from(e.position.x)
                    } else {
                        (f32::from(e.position.y) - pos) / space
                    };
                    v.resize(axis, initial + delta);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    if v.ui.drag.take().is_some() {
                        let _ = v.persist(cx);
                    }
                }),
            );
        if side > 0. {
            screen = screen.child(self.library(side, cx));
        }
        screen = screen.child(row().flex_1().min_w_0().justify_center().child(body));
        if dock > 0. {
            screen = screen
                .child(self.divider(Split::Width, 1., cx))
                .child(self.dock(h, cx));
        }
        screen = screen.child(
            row()
                .id("rail")
                .items_stretch()
                .flex_shrink_0()
                .child(self.rail(cx)),
        );
        if let Some(page) = self.ui.modal {
            screen = screen.child(self.modal(page, width, h, cx));
        }
        screen
    }
}
