use super::*;
use gpui_kit::component::{checkbox::Checkbox, switch::Switch};
/// One height for every button in the recording bar.
pub(super) const DECK_BUTTON: f32 = 28.;
pub(super) const RAIL_WIDTH: f32 = 40.;
const RAIL_BUTTON_WIDTH: f32 = 35.;
pub(super) fn row() -> Div {
    div().flex().items_center()
}
pub(super) fn left_row() -> Div {
    row().w_full().min_w_0().justify_start().gap_2()
}
pub(super) fn panel_edge(cx: &App) -> Hsla {
    let c = cx.theme().colors;
    c.border.blend(c.muted_foreground.opacity(0.55))
}
pub(super) fn column() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}

// GPUI positions the scrollbar overlay inside its parent. Keep it beside the
// scrolling content so both the thumb and its hit target stay in the viewport.
#[track_caller] // GPUI uses the call site as the scrollbar ID.
pub(super) fn scroll_panel(
    body: impl IntoElement + Styled + StatefulInteractiveElement,
    scroll: &ScrollHandle,
) -> Div {
    column()
        .relative()
        .flex_1()
        .child(
            body.flex_1()
                .pr(gpui_kit::component::scroll::Scrollbar::width())
                .overflow_y_scroll()
                .track_scroll(scroll),
        )
        .vertical_scrollbar(scroll)
}

pub(super) fn icon(id: Glyph, size: f32, cx: &App) -> Svg {
    svg()
        .data(&resources::icon_svg(&id.path()))
        .text_color(cx.theme().muted_foreground)
        .size(px(size))
        .flex_shrink_0()
}
fn icon_button(button: Button, glyph: Glyph, active: bool, cx: &App) -> Button {
    button
        .w(px(RAIL_BUTTON_WIDTH))
        .p_0()
        .child(icon(glyph, 20., cx).when(active, |i| i.text_color(cx.theme().colors.primary)))
}
pub(super) fn disclosure(expanded: bool, cx: &App) -> Svg {
    let glyph = if expanded {
        Glyph::ChevronDown
    } else {
        Glyph::ChevronRight
    };
    icon(glyph, 16., cx)
}
pub(super) fn heading(label: impl Into<String>, color: Hsla) -> Div {
    div()
        .flex_shrink_0()
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .text_color(color)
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
    pub(super) fn control(
        &self,
        id: A,
        title: impl Into<String>,
        active: bool,
        enabled: bool,
        cx: &Context<Self>,
    ) -> Button {
        self.control_in("", id, title, active, enabled, cx)
    }
    pub(super) fn control_in(
        &self,
        scope: &str,
        id: A,
        title: impl Into<String>,
        active: bool,
        enabled: bool,
        cx: &Context<Self>,
    ) -> Button {
        let label = title.into();
        // Live notes stay readable while Stop saves them.
        let enabled = enabled && !(self.session.stopping && id.edits_notes());
        Button::new(format!("{scope}{id:?}"))
            .ghost()
            .small()
            .selected(active)
            .toggled(active)
            .accessibility_label(label.clone())
            .tooltip(label)
            .disabled(!enabled)
            .on_click(cx.listener(move |v, _, w, cx| v.click(id.clone(), w, cx)))
    }
    pub(super) fn button(&self, id: A, label: impl Into<String>, cx: &Context<Self>) -> Button {
        let label = label.into();
        let enabled = match id {
            A::Check | A::Install | A::Releases => {
                !self.ui.checking && !self.working() && !self.recording
            }
            A::Tab(_) => self.session.tab != Tab::Quality || self.progress.is_none(),
            _ => true,
        };
        self.control(id, label.clone(), false, enabled, cx)
            .label(label)
    }
    pub(super) fn toggle(&self, id: Flag, label: &str, on: bool, cx: &Context<Self>) -> Switch {
        let enabled = match id {
            Flag::AgentFast => self.agent_settings_enabled(),
            Flag::Analysis | Flag::AutoRepair | Flag::AstraDelta | Flag::AgentPersist => {
                self.idle()
            }
            Flag::Voices | Flag::VoiceCommands | Flag::Teams | Flag::Adaptive => !self.recording,
            Flag::EchoSuppression | Flag::MicBoost => self.busy.is_none(),
            _ => true,
        };
        Switch::new(format!("{id:?}"))
            .label(label.to_owned())
            .checked(on)
            .disabled(!enabled)
            .on_change(cx.listener(move |v, _, w, cx| v.click(A::Toggle(id), w, cx)))
    }
    pub(super) fn check(
        &self,
        id: A,
        label: String,
        on: bool,
        enabled: bool,
        cx: &Context<Self>,
    ) -> Checkbox {
        Checkbox::new(format!("{id:?}"))
            .label(label)
            .checked(on)
            .disabled(!enabled)
            .on_change(cx.listener(move |v, _, w, cx| v.click(id.clone(), w, cx)))
    }
    pub(super) fn field(&self, id: &'static str, label: &'static str) -> Div {
        let saving = self.session.stopping && matches!(id, "goal" | "goal_suggestion" | "topic");
        column()
            .gap_1p5()
            .flex_shrink_0()
            .when(!label.is_empty(), |d| {
                d.child(div().font_weight(FontWeight::SEMIBOLD).child(label))
            })
            .child(if let Some(e) = self.areas.get(id) {
                Textarea::new(e)
                    .readonly(self.recording && id == "context" || saving)
                    .into_any_element()
            } else {
                Input::new(&self.fields[id])
                    .id(id)
                    .aria_label(label)
                    .readonly(self.recording && id == "pair" || saving)
                    .into_any_element()
            })
    }
    pub(super) fn small(&self, s: impl Into<SharedString>) -> Div {
        div()
            .text_xs()
            .line_height(px(18.))
            .opacity(0.8)
            .child(s.into())
    }
    pub(super) fn captioned(&self, title: impl Into<SharedString>, detail: String) -> Div {
        column()
            .flex_1()
            .gap_1()
            .child(div().truncate().child(title.into()))
            .child(
                self.small(detail)
                    .truncate()
                    .font_weight(FontWeight::NORMAL),
            )
    }
    fn library(&self, width: f32, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let idle = self.idle();
        let mut list = column().id("list").flex_1();
        if self.history.is_empty() {
            let note = t(match self.library {
                Library::Loading => "Loading meetings…",
                Library::Ready => "Your recordings and notes will appear here.",
                Library::Failed => "Could not load meetings.",
            });
            list = list.child(
                div()
                    .id("library-status")
                    .test_support()
                    .aria_label(note)
                    .p_2()
                    .text_color(c.muted_foreground)
                    .text_size(px(13.))
                    .child(note),
            );
        }
        for m in &self.history {
            list = list.child(
                self.control_in(
                    "library/",
                    A::Open(m.id.clone()),
                    m.title.clone(),
                    self.id.as_ref() == Some(&m.id),
                    idle,
                    cx,
                )
                .h(px(60.))
                .child(left_row().child(self.captioned(m.title.clone(), stamp(&m.id)))),
            );
        }
        let mut d = column()
            .w(px(width))
            .h_full()
            .flex_shrink_0()
            .bg(c.sidebar)
            .border_r_1()
            .border_color(c.border)
            .px(px(if width < 200. { 12. } else { 16. }))
            .pt_7()
            .pb_4()
            .child(
                row()
                    .pl_1p5()
                    .gap_2p5()
                    .mb_7()
                    .child(
                        row()
                            .justify_center()
                            .size(px(34.))
                            .rounded_lg()
                            .bg(c.primary)
                            .text_color(c.primary_foreground)
                            .child(
                                icon(Glyph::AudioLines, 24., cx).text_color(c.primary_foreground),
                            ),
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
                            A::Modal(Page::Locale),
                            t("Interface language"),
                            false,
                            idle,
                            cx,
                        )
                        .border_1()
                        .border_color(c.border)
                        .h(px(30.))
                        .px_1p5()
                        .text_xs()
                        .child(tr("EN", "PL")),
                    ),
            )
            .child(
                self.control(A::New, t("New meeting"), false, idle, cx)
                    .h(px(42.))
                    .primary()
                    .child(div().text_size(px(20.)).child("＋"))
                    .child(t("New meeting")),
            )
            .child(
                self.control(A::Modal(Page::Tools), t("Test Teams"), false, idle, cx)
                    .mt_2p5()
                    .h(px(42.))
                    .border_1()
                    .border_color(c.border)
                    .bg(c.popover)
                    .child(icon(Glyph::Activity, 17., cx))
                    .child(t("Test Teams")),
            )
            .child(
                heading(t("Recent meetings"), c.muted_foreground)
                    .ml_2()
                    .mt_8()
                    .mb_3(),
            )
            .child(list.overflow_y_scrollbar());
        for (id, glyph, label) in [
            (A::Panel(Page::Keys), Glyph::KeyRound, t("Accounts")),
            (A::Panel(Page::Costs), Glyph::ChartColumn, t("API costs")),
            (A::All, Glyph::Folder, t("Meetings folder")),
            (A::Modal(Page::Update), Glyph::Download, t("Updates")),
        ] {
            let all = id == A::All;
            let update = id == A::Modal(Page::Update);
            let title = if update && let Some(v) = self.update["available"].as_str() {
                format!("{}{}", t("Download "), v)
            } else {
                label.into()
            };
            d = d.child(
                self.control_in(
                    "library/",
                    id,
                    label,
                    update && self.update["available"].is_string(),
                    !update || idle,
                    cx,
                )
                .h(px(39.))
                .when(all, |d| {
                    d.mt_1().border_t_1().border_color(c.border).rounded_none()
                })
                .child(left_row().child(icon(glyph, 17., cx)).child(title)),
            );
        }
        d
    }
    fn rail(&self, height: f32, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let analysis = self.analysis_enabled();
        let top = if self.recording {
            let mut items = vec![];
            items.push((
                A::HideTranscript,
                Glyph::FileText,
                "Live transcript",
                self.ui.transcript_visible(analysis),
            ));
            if analysis {
                items.push((A::HideHints, Glyph::Lightbulb, "Hints", !self.ui.no_hints));
            }
            items.push((
                A::HideNotes,
                Glyph::NotebookPen,
                "Live notes",
                !self.ui.no_notes,
            ));
            items.push((
                A::Toggle(Flag::Metrics),
                Glyph::Activity,
                "Metrics",
                self.prefs.metrics,
            ));
            if analysis {
                items.push((
                    A::Panel(Page::Ask),
                    Glyph::MessageSquareText,
                    "Questions",
                    self.ui.visible(Page::Ask),
                ));
            }
            items
        } else {
            vec![(
                A::Panel(Page::Topics),
                Glyph::ClipboardCheck,
                "Meeting goal and topics",
                self.ui.visible(Page::Topics),
            )]
        };
        let tabs = [
            (Page::Audio, Glyph::Mic),
            (Page::Models, Glyph::Layers),
            (Page::Costs, Glyph::ChartColumn),
            (Page::Language, Glyph::BookOpen),
            (Page::Prompts, Glyph::SquareTerminal),
            (Page::Keys, Glyph::KeyRound),
        ]
        .map(|(page, glyph)| (page, glyph, resources::rail_label(page)));
        // Reserve room for the localized paths, padding and divider. Share the
        // remaining height across all buttons, leaving surplus as a spacer.
        let lengths: f32 = tabs.iter().map(|(_, _, (_, _, length))| length).sum();
        let count = (top.len() + tabs.len()) as f32;
        let room = height - 13.;
        let labels = height >= 580. && room >= lengths + 27. * count;
        let step = ((room - if labels { lengths } else { 0. }) / count)
            .floor()
            .clamp(1., 40.);
        let gap = if step >= 34. { 3. } else { 2. };
        let button = step - gap;
        let color = |active| {
            if active {
                c.primary
            } else {
                c.muted_foreground
            }
        };
        let mut rail = column()
            .w(px(RAIL_WIDTH))
            .flex_shrink_0()
            .bg(c.sidebar)
            .border_l_1()
            .border_color(c.border)
            .items_center()
            .py(px(6.));
        for (action, glyph, label, active) in top {
            let enabled = self.ui.can_toggle_pane(&action, analysis);
            let control = self.control_in("rail/", action, t(label), active, enabled, cx);
            rail = rail.child(
                icon_button(control, glyph, active, cx)
                    .h(px(button))
                    .mb(px(gap)),
            );
        }
        rail = rail
            .child(div().flex_1())
            .child(div().w(px(26.)).h(px(1.)).bg(c.border));
        for (page, glyph, (label, data, length)) in tabs {
            let active = self.ui.visible(page);
            let action = if page == Page::Costs
                && self.meter["costs"].is_object()
                && (!active || self.ui.bill)
            {
                A::Bill
            } else {
                A::Panel(page)
            };
            let mut content = column().items_center().gap(px(3.)).child(
                row()
                    .relative()
                    .justify_center()
                    .w(px(32.))
                    .h(px(18.))
                    .child(icon(glyph, 18., cx).text_color(color(active)))
                    .when(page == Page::Audio, |d| {
                        let count = self.audio_routes().iter().flatten().count().to_string();
                        d.child(
                            row()
                                .id("audio-count")
                                .test_support()
                                .aria_label(count.clone())
                                .absolute()
                                .right_0()
                                .top(px(if button < 27. { -2. } else { -3. }))
                                .size(px(13.))
                                .rounded_full()
                                .justify_center()
                                .text_size(px(10.))
                                .line_height(px(13.))
                                .bg(c.primary)
                                .text_color(c.primary_foreground)
                                .child(count),
                        )
                    }),
            );
            if labels {
                content = content.child(
                    div()
                        .id(format!("rail-label-{page:?}"))
                        .test_support()
                        .aria_label(label)
                        .w(px(16.))
                        .h(px(length))
                        .child(svg().data(data).size_full().text_color(color(active))),
                );
            }
            rail = rail.child(
                self.control_in("rail/", action, panels::name(page), active, true, cx)
                    .w(px(RAIL_BUTTON_WIDTH))
                    .h(px(button + if labels { length } else { 0. }))
                    .mt(px(gap))
                    .p_0()
                    .child(content),
            );
        }
        rail
    }
    fn toolbar(&self, width: f32, visible: bool, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let small = width <= 680.;
        let mut bar = row()
            .gap(px(if small { 3. } else { 9. }))
            .h(px(34.))
            .flex_shrink_0()
            .child(self.sidebar_button(visible, cx));
        let title = if self.recording {
            let title = self.meeting_heading(cx);
            let goal = self.get("goal", cx);
            if goal.trim().is_empty() {
                title
            } else {
                format!(
                    "{title}  ·  {}",
                    goal.split_whitespace().collect::<Vec<_>>().join(" ")
                )
            }
        } else if small {
            String::new()
        } else {
            today()
        };
        if self.recording && self.id.is_some() {
            bar = bar.child(self.copy_path(cx));
        }
        bar = bar.child(
            div()
                .id("toolbar-title")
                .test_support()
                .aria_label(title.clone())
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.))
                .text_color(c.muted_foreground)
                .when(self.recording, |d| {
                    d.text_size(px(if small { 15. } else { 19. }))
                        .font_weight(FontWeight::BOLD)
                        .text_color(c.foreground)
                })
                .child(title),
        );
        bar.child(self.theme_switch(true, cx))
    }
    pub(super) fn sidebar_button(&self, visible: bool, cx: &Context<Self>) -> Button {
        let c = cx.theme().colors;
        self.control(A::Sidebar, t("Meeting list"), visible, true, cx)
            .px_1p5()
            .child(icon(Glyph::PanelLeft, 17., cx).when(visible, |i| i.text_color(c.primary)))
    }
    pub(super) fn copy_path(&self, cx: &Context<Self>) -> Button {
        self.control(A::CopyMeetingPath, t("Copy meeting path"), false, true, cx)
            .px_1p5()
            .flex_shrink_0()
            .child(icon(Glyph::Copy, 16., cx))
    }
    /// Both themes, or only the other one where space is short.
    pub(super) fn theme_switch(&self, both: bool, cx: &Context<Self>) -> Div {
        let mut themes = row().flex_shrink_0().gap(px(3.));
        for (id, glyph, name, active) in [
            (
                A::Theme(true),
                Glyph::Sun,
                "Light theme",
                !cx.theme().is_dark(),
            ),
            (
                A::Theme(false),
                Glyph::Moon,
                "Dark theme",
                cx.theme().is_dark(),
            ),
        ]
        .into_iter()
        .filter(|(.., active)| both || !active)
        {
            let control = self.control(id, t(name), active, true, cx);
            themes = themes.child(icon_button(control, glyph, active, cx).h(px(32.)));
        }
        themes
    }

    pub(super) fn split(
        &self,
        axis: Split,
        initial: f32,
        first: Div,
        second: Div,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        use gpui_kit::component::resizable::*;
        let id = format!("{axis:?}-{}", self.ui.layout_revision);
        let pane = |child| {
            resizable_panel()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(child)
        };
        let mut a = pane(first);
        let mut b = pane(second);
        let group = if axis == Split::Width {
            b = b.fixed().size(px(initial)).size_range(px(254.)..px(700.));
            a = a.size_range(px(330.)..px(10000.));
            h_resizable(id)
        } else {
            let min = if axis == Split::Tools { 164. } else { 110. };
            a = a.size(px(initial)).size_range(px(min)..px(10000.));
            b = b.size_range(px(min)..px(10000.));
            v_resizable(id)
        };
        let view = cx.entity().downgrade();
        let c = cx.theme().colors;
        let edge = panel_edge(cx);
        group
            .child(a)
            .child(b)
            .with_handle_appearance(std::rc::Rc::new(move |h, _, _| {
                let view = view.clone();
                // Paint across the one-pixel seam without changing the draggable area.
                let vertical = axis == Split::Width;
                let active = h.is_active();
                let grip = div()
                    .flex_none()
                    .rounded_full()
                    .bg(if active {
                        c.primary
                    } else {
                        c.muted_foreground
                    })
                    .map(|d| {
                        if vertical {
                            d.w(px(5.)).h(px(36.)).ml(px(-1.))
                        } else {
                            d.h(px(5.)).w(px(36.)).mt(px(-1.))
                        }
                    });
                let divider = div()
                    .flex()
                    .flex_none()
                    .bg(edge)
                    .map(|d| {
                        if vertical {
                            d.w(px(3.)).h_full().ml(px(-1.)).items_center()
                        } else {
                            d.h(px(3.)).w_full().mt(px(-1.)).justify_center()
                        }
                    })
                    .child(grip);
                Some(
                    divider
                        .id(format!("divider-{axis:?}"))
                        .test_support()
                        .on_mouse_down(MouseButton::Left, move |e, w, cx| {
                            let _ = view.update(cx, |v, cx| {
                                w.focus(&v.focus, cx);
                                v.ui.handle = Some(axis);
                                if e.click_count == 2 {
                                    v.ui.layout_revision += 1;
                                    v.resize(
                                        axis,
                                        match axis {
                                            Split::Width => 0.,
                                            Split::Live => 0.55,
                                            Split::Tools => 0.5,
                                        },
                                    );
                                    cx.notify();
                                }
                            });
                        })
                        .into_any_element(),
                )
            }))
            .on_resize(
                cx.listener(move |v, state: &Entity<ResizableState>, _, cx| {
                    if let [a, b] = state.read(cx).sizes().as_slice() {
                        let (a, b) = (f32::from(*a), f32::from(*b));
                        v.resize(
                            axis,
                            match axis {
                                Split::Width => b,
                                Split::Tools => (a - 164.) / (a + b - 328.).max(1.),
                                Split::Live => a / (a + b).max(1.),
                            },
                        );
                        // Save layout preferences with the other settings in can_close.
                        cx.notify();
                    }
                }),
            )
    }
    pub(super) fn deck(&self, width: f32, height: f32, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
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
                    .bg(if live && !self.paused {
                        c.danger
                    } else {
                        c.success
                    }),
            )
            // Below full width the red dot alone means recording.
            .when(
                !live || self.paused || width >= 900. || self.busy.is_some(),
                |d| {
                    d.child(
                        div()
                            .text_size(px(if width < 400. { 11. } else { 13. }))
                            .child(label),
                    )
                },
            )
            .id("deck-status")
            .test_support()
            .aria_label(label);
        let mut deck = div()
            .flex()
            .flex_shrink_0()
            .text_color(c.foreground)
            .map(|d| {
                if live {
                    d.border_t_1().border_color(c.border).bg(c.background)
                } else {
                    d.border_1()
                        .border_color(c.border)
                        .rounded(px(21.))
                        .bg(c.primary.opacity(0.08))
                }
            });
        let wave_h = if live {
            if tight { 37. } else { 47. }
        } else {
            (height * 0.09).clamp(54., 95.)
        };
        let available = self.busy.is_none();
        if live {
            let pause = if self.paused { t("Resume") } else { t("Pause") };
            let mut actions = row().flex_shrink_0().gap(px(if narrow { 4. } else { 6. }));
            if self.analysis_enabled() && !self.paused {
                let size = if narrow {
                    talk::TalkLabel::Icon
                } else if width < 900. {
                    talk::TalkLabel::Short
                } else {
                    talk::TalkLabel::Full
                };
                actions = actions.child(self.talk_control(talk::Destination::Command, size, cx));
            }
            for (id, text) in [(A::Pause, pause), (A::Stop, t("Stop"))] {
                let stop = id == A::Stop;
                actions = actions.child(
                    self.control(id, text, false, available, cx)
                        .rounded_md()
                        .h(px(DECK_BUTTON))
                        .px(px(if narrow { 8. } else { 12. }))
                        .text_xs()
                        .map(|b| if stop { b.danger() } else { b.bg(c.secondary) })
                        .label(text),
                );
            }
            deck = deck
                .items_center()
                .gap(px(if narrow { 8. } else { 14. }))
                .h(px(if tight { 49. } else { 63. }))
                .px(px(if narrow { 8. } else { 12. }))
                .child(status)
                .child(self.live_clock(narrow));
            if let Some(talk) = &self.session.talk {
                deck = deck.child(
                    self.talk_status(talk, cx)
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden(),
                );
            } else {
                deck = deck.child(self.live_graph(wave_h, narrow, cx));
            }
            deck.child(actions)
        } else {
            deck.flex_col()
                .py_4()
                .px_6()
                .child(
                    row()
                        .justify_between()
                        .h(px(26.))
                        .child(status)
                        .child(self.clock_face(narrow)),
                )
                .child(self.energy_graph(wave_h, false, cx).mt_2().mb_4())
                .child(
                    row().justify_center().child(
                        self.control(
                            A::Start,
                            t("Start recording"),
                            false,
                            available
                                && self.needs(cx).is_none()
                                && self.prefs.audio.iter().any(|p| p.enabled),
                            cx,
                        )
                        .h(px(45.))
                        .px_5()
                        .gap_2p5()
                        .text_sm()
                        .rounded_full()
                        .primary()
                        .label(t("Start recording")),
                    ),
                )
        }
    }
    fn home(&self, width: f32, h: f32, w: &Window, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let title = self.get("title", cx);
        let config = self.config(cx);
        let local = crate::cohere::local(&config.model);
        let profile = match self.prefs.account.as_str() {
            "personal" => t("Personal"),
            "work" => t("Work"),
            _ => t("Choose an account"),
        };
        let chosen = self
            .audio_routes()
            .iter()
            .enumerate()
            .filter_map(|(i, id)| {
                let key = id.as_ref()?;
                self.prefs.audio[i]
                    .order
                    .iter()
                    .find(|d| &d.id == key)
                    .map(|d| d.name.as_str())
            })
            .collect::<Vec<_>>()
            .join(" · ");
        let mut quick = column()
            .flex_shrink_0()
            .bg(c.popover)
            .border_1()
            .border_color(c.border)
            .rounded_xl()
            .px_4();
        let model = if local {
            settings::brand(&config.model)
        } else {
            &config.model
        };
        let tag = if self.mode() != Mode::Custom {
            format!("{} · {model}", self.mode().label())
        } else if local && !self.analysis_enabled() {
            format!("{model}{}", t(" · local"))
        } else {
            format!("{model} · {profile}")
        };
        let languages = if config.languages.is_empty() {
            t("Detect").into()
        } else {
            config.languages.join(" + ").to_uppercase()
        };
        let devices = if chosen.is_empty() {
            t("Choose devices").into()
        } else {
            chosen
        };
        let terms = actions::entries(&self.get("words", cx)).len();
        let languages = format!("{languages}{}{terms}", t(" · Terms: "));
        for (page, glyph, detail) in [
            (Page::Audio, Glyph::Mic, devices),
            (Page::Models, Glyph::AudioLines, tag),
            (Page::Language, Glyph::Globe, languages),
        ] {
            let label = panels::name(page);
            quick = quick.child(
                self.control_in(
                    "home/",
                    A::Panel(page),
                    label,
                    self.ui.visible(page),
                    true,
                    cx,
                )
                .px_1()
                .h(px(72.))
                .gap_4()
                .rounded_none()
                .when(page != Page::Audio, |d| {
                    d.border_t_1().border_color(c.border)
                })
                .child(
                    left_row()
                        .gap_4()
                        .child(icon(glyph, 20., cx))
                        .child(self.captioned(label, detail))
                        .child("›"),
                ),
            );
        }
        let mut notice = if self.private_meeting() {
            tr(
                "Private meeting. Audio and text stay on this PC. ",
                "Spotkanie prywatne. Audio i tekst zostają na komputerze. ",
            )
            .to_string()
        } else if config.model == crate::cohere::ID {
            tr(
                "Cohere transcribes locally. ",
                "Cohere przetwarza audio lokalnie. ",
            )
            .to_string()
        } else if local {
            t("Whisper processes audio locally. ").to_string()
        } else {
            format!(
                "{}{}. ",
                t("Audio is sent to "),
                super::settings::brand(&config.model)
            )
        };
        let mut paid_api = !local;
        if let Some(backend) = self.astra_backend() {
            match backend {
                crate::quality::AstraBackend::Api => {
                    paid_api = true;
                    notice.push_str(tr(
                        "Astra sends audio to OpenAI after Stop using the API key. ",
                        "Astra wysyła audio do OpenAI po zatrzymaniu przez klucz API. ",
                    ));
                }
                _ => notice.push_str(tr(
                    "Astra sends audio to OpenAI through the Codex login. ",
                    "Astra wysyła audio do OpenAI przez konto Codex. ",
                )),
            }
        }
        if self.analysis_enabled() {
            let mut providers = Vec::new();
            for key in settings::MODELS.into_iter().skip(1) {
                let model = self.get(key, cx);
                let name = if self.uses_plan() && super::settings::brand(&model) == "OpenAI" {
                    t("ChatGPT plan")
                } else {
                    paid_api |= !model.is_empty();
                    super::settings::brand(&model)
                };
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
        if paid_api {
            notice.push_str(t("API usage incurs charges. "));
        }
        notice.push_str(t("Let participants know you are recording."));
        let editor = &self.fields["title"];
        let mut d = column()
            .flex_shrink_0()
            .child(div().h(px(45.)).my_4().child(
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
                heading(t("Before the meeting"), c.muted_foreground)
                    .mt_6()
                    .mb_2p5(),
            )
            .child(quick)
            .child(
                self.control_in(
                    "home/",
                    A::Panel(Page::Topics),
                    t("Meeting goal and topics ›"),
                    self.ui.visible(Page::Topics),
                    true,
                    cx,
                )
                .child(left_row().child(t("Meeting goal and topics ›")))
                .p_0()
                .mt_1(),
            )
            .child(self.small(notice).mt_2p5());
        if let Some(reason) = self.needs(cx) {
            let key = if reason.starts_with(t("Missing API key"))
                || reason == t("ChatGPT plan unavailable")
            {
                A::Panel(Page::Keys)
            } else {
                A::Settings
            };
            d = d.child(
                self.control_in("home/", key, reason.clone(), false, true, cx)
                    .primary()
                    .label(reason)
                    .mt_2p5(),
            );
        }
        d
    }
}
impl Render for Desktop {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        let width = f32::from(w.viewport_size().width);
        let h = f32::from(w.viewport_size().height);
        self.refresh_lanes(cx);
        self.slots.clear(w.is_a11y_active());
        #[cfg(test)]
        {
            self.drawn += 1;
        }
        self.ui.width = Workspace::width(width, self.prefs.panel_width);
        let side = if self.sidebar {
            self.ui.sidebar(width)
        } else {
            0.
        };
        let dock = if self.ui.docked() { self.ui.width } else { 0. };
        let available = (width - RAIL_WIDTH - side - dock).max(1.);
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
            .pt(px(if self.recording || self.id.is_some() {
                if h <= 700. { 6. } else { 10. }
            } else {
                24.
            }))
            .child(div().id("toolbar").px(px(pad)).child(
                if !self.recording && self.id.is_some() {
                    self.saved_header(inner, side > 0., cx).into_any_element()
                } else {
                    self.toolbar(inner, side > 0., cx).into_any_element()
                },
            ));
        if !self.recording && self.ui.modal.is_none() {
            body = body.child(self.status(cx).mx(px(pad)));
        }
        if self.recording {
            body = body.child(self.live_view(content, h, cx));
        } else if self.id.is_some() {
            body = body.child(self.result_view(inner, h, cx).mx(px(pad)));
        } else {
            body = body.child(
                column()
                    .id("setup")
                    .flex_1()
                    .px(px(pad))
                    .pb_6()
                    .child(self.home(inner, h, w, cx))
                    .overflow_y_scrollbar(),
            );
        }
        let mut screen = row()
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .items_stretch()
            .bg(c.background)
            .text_color(c.foreground)
            .text_sm()
            .font_family("Segoe UI")
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| v.end_talk(false, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| v.end_talk(true, cx)),
            )
            .capture_key_down(cx.listener(|v, e: &KeyDownEvent, w, cx| v.hotkey(e, w, cx)));
        if side > 0. {
            screen = screen.child(self.library(side, cx));
        }
        let center = row().size_full().min_w_0().justify_center().child(body);
        screen = if dock > 0. {
            screen.child(column().flex_1().child(self.split(
                Split::Width,
                self.ui.width,
                center,
                self.dock(h, cx),
                cx,
            )))
        } else {
            screen.child(center.flex_1())
        };
        screen = screen.child(
            row()
                .id("rail")
                .items_stretch()
                .flex_shrink_0()
                .child(self.rail(h, cx)),
        );
        screen
    }
}
