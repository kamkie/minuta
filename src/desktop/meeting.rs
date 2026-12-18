use super::view::{clock, column, heading, icon, row};
use super::*;
use gpui_kit::component::text::TextView;

fn amount(value: f64) -> String {
    format!("{value:.4} USD")
}
pub(super) fn values(cost: &Value, ms: u64) -> Vec<(&'static str, String)> {
    let speech = cost["audio_usd"].as_f64();
    let llm = cost["llm_usd"].as_f64().unwrap_or_default();
    let partial = speech.is_none()
        || cost["partial_audio"] == true
        || cost["missing"].as_u64().unwrap_or_default() > 0;
    let total = speech.unwrap_or_default() + llm;
    let later = cost["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v["mode"] == "followup")
        .filter_map(|v| v["usd"].as_f64())
        .sum::<f64>();
    vec![
        (
            t(if cost["partial_audio"] == true {
                "Transcript segment"
            } else {
                "Transcript"
            }),
            speech.map_or_else(|| t("rate unavailable").into(), amount),
        ),
        (
            "LLM",
            if llm == 0. && cost["missing"].as_u64().unwrap_or_default() > 0 {
                t("unpriced").into()
            } else {
                amount(llm)
            },
        ),
        (
            t(if partial {
                "Partial total"
            } else {
                "Total ≈"
            }),
            if partial && total == 0. {
                t("unpriced").into()
            } else {
                amount(total)
            },
        ),
        (
            t(if partial { "Partial rate" } else { "Average" }),
            if ms == 0 || partial && total <= later {
                "—".into()
            } else {
                format!(
                    "{:.3} USD/h",
                    (total - later).max(0.) * 3600000. / ms as f64
                )
            },
        ),
    ]
}

impl Desktop {
    fn bill(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        if !self.meter["costs"].is_object() {
            return div();
        }
        let mut bar = self
            .control(
                "panel/bill",
                t("Costs and response times"),
                self.ui.visible(Page::Costs) && self.ui.bill,
                true,
                cx,
            )
            .flex_wrap()
            .justify_between()
            .w_full()
            .h_auto()
            .min_h(px(36.))
            .py(px(6.))
            .bg(rgb(c.panel))
            .border_1()
            .border_color(rgb(c.line))
            .text_size(px(12.));
        for (name, value) in values(&self.meter["costs"], self.ms()) {
            bar = bar.child(
                row()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_color(rgb(c.muted))
                            .font_weight(FontWeight::NORMAL)
                            .child(name),
                    )
                    .child(value),
            );
        }
        div().my(px(6.)).flex_shrink_0().child(bar)
    }
    fn turns(&self, live: bool, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut d = column()
            .flex_1()
            .bg(rgb(c.panel))
            .px(px(11.))
            .py(px(9.))
            .gap(px(8.));
        if live {
            let mut bar = row()
                .h(px(24.))
                .flex_shrink_0()
                .gap(px(6.))
                .child(heading(t("Live transcript"), c.muted));
            if !self.list.is_following_tail() {
                bar = bar.child(self.button("follow", t("↓ Live"), true, cx).h(px(22.)));
            }
            let mut status = vec![];
            if let Some(state) = self.meter["voices"].as_str() {
                status.push(match state {
                    "failed" => t("pyannote unavailable").to_string(),
                    "starting" => t("Starting pyannote…").into(),
                    _ => format!("pyannote · {}", self.meter["voiceCount"]),
                });
            }
            if let Some(name) = self.meter["speaker"].as_str() {
                status.push(format!("Teams · {name}"));
            } else if status.is_empty() && self.prefs.teams {
                status.push(t("Me / Others").into());
            }
            d = d.child(
                bar.child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_right()
                        .text_size(px(12.))
                        .text_color(rgb(c.other))
                        .child(status.join(" / ")),
                ),
            );
        }
        let lines = self.lines.clone();
        let lang = crate::i18n::current();
        let selection = self.selection.clone();
        let weak = cx.entity().downgrade();
        let quote = self
            .ui
            .selected
            .and_then(|i| self.topics.topics.get(i))
            .map(|t| t.quote.clone())
            .unwrap_or_default();
        let preview = self.meter["preview"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if lines.is_empty() && preview.is_empty() {
            d = d.child(self.small(if live {
                t("Waiting for the first turn…")
            } else {
                t("No transcript.")
            }));
        }
        let transcript = list(self.list.clone(), move |i, _, _| {
            let Some(line) = lines.get(i) else {
                if !live || preview.is_empty() {
                    return div().into_any_element();
                }
                let (speaker, words) = preview.split_once(" · ").unwrap_or(("", &preview));
                return div()
                    .flex()
                    .w_full()
                    .line_height(px(22.))
                    .gap(px(9.))
                    .bg(rgb(c.soft))
                    .rounded(px(5.))
                    .border_l_2()
                    .border_color(rgb(c.accent))
                    .px(px(6.))
                    .py(px(2.))
                    .min_h(px(25.))
                    .child(
                        div()
                            .w(px(42.))
                            .flex_shrink_0()
                            .text_size(px(12.))
                            .text_color(rgb(c.accent))
                            .font_family("Consolas")
                            .child(t("Now")),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(c.other))
                            .max_w(relative(0.35))
                            .truncate()
                            .child(lang.speaker(speaker).to_owned()),
                    )
                    .child(div().min_w_0().flex_1().child(words.to_owned()))
                    .into_any_element();
            };
            let (stamp, speaker, text) = actions::split_line(line);
            let mut r = div()
                .flex()
                .gap(px(9.))
                .px(px(6.))
                .pb(px(7.))
                .line_height(px(22.))
                .w_full()
                .when(!quote.is_empty() && text.contains(&quote), |d| {
                    d.bg(rgb(c.soft)).border_l_2().border_color(rgb(c.accent))
                });
            if !stamp.is_empty() {
                r = r.child(
                    div()
                        .w(px(44.))
                        .flex_shrink_0()
                        .font_family("Consolas")
                        .text_color(rgb(c.muted))
                        .text_size(px(12.))
                        .child(stamp.to_owned()),
                );
            }
            if !speaker.is_empty() {
                let name = lang.speaker(speaker).to_owned();
                let person = div()
                    .text_color(rgb(if speaker == "Ja" { c.accent } else { c.other }))
                    .font_weight(FontWeight::BOLD)
                    .max_w(relative(0.35))
                    .truncate()
                    .child(name.clone());
                if speaker == "Ja" {
                    r = r.child(person);
                } else {
                    let weak = weak.clone();
                    r = r.child(
                        person
                            .id(("speaker", i))
                            .role(Role::Button)
                            .aria_label(name)
                            .test_support()
                            .cursor_pointer()
                            .underline()
                            .on_click(move |_, w, cx| {
                                let _ =
                                    weak.update(cx, |v, cx| v.click(&format!("edit/{i}"), w, cx));
                            }),
                    );
                }
            }
            r.child(
                div().min_w_0().flex_1().child(
                    SelectableText::with_handle(("caption", i), selection.clone(), text.to_owned())
                        .document_order(i as u64),
                ),
            )
            .into_any_element()
        })
        .min_h_0()
        .flex_1()
        .w_full();
        d = d.child(transcript);
        if live {
            let mut learning = row()
                .flex_shrink_0()
                .border_t_1()
                .border_color(rgb(c.line))
                .h(px(36.))
                .gap(px(5.));
            let suggestions = self.pending_terms(cx);
            if let Some((i, value)) = suggestions.first() {
                learning = learning
                    .child(self.small(t("Add to vocabulary?")))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_color(rgb(c.other))
                            .child(value.clone()),
                    )
                    .child(
                        self.button(format!("add/{i}"), t("Add"), false, cx)
                            .bg(rgb(c.soft))
                            .h(px(23.))
                            .px(px(4.)),
                    )
                    .child(
                        self.button(format!("ignore/{i}"), t("Skip"), false, cx)
                            .px(px(3.)),
                    );
            } else {
                if let Some((_, value)) = self.ui.learned.first() {
                    learning = learning.child(self.button(
                        "forget/0",
                        format!("{}{}{}", t("Added "), value, t(" · Undo")),
                        false,
                        cx,
                    ));
                }
                learning = learning.child(div().flex_1());
            }
            let n = suggestions.len().saturating_sub(1);
            d = d.child(
                learning.child(
                    self.button(
                        "panel/terms",
                        if n > 0 {
                            format!("{}{n}) ›", t("Vocabulary (+"))
                        } else {
                            t("Vocabulary ›").to_owned()
                        },
                        false,
                        cx,
                    )
                    .text_size(px(12.))
                    .text_color(rgb(c.muted))
                    .px(px(2.)),
                ),
            );
        }
        d
    }
    fn stats(&self, mode: &str, cx: &Context<Self>) -> Div {
        let running =
            self.processing == Some(mode) || (mode == "hint" && self.processing == Some("memory"));
        // Wrap header actions around the whole group. Keep its slots even between updates.
        let mut d = row()
            .flex_grow_1()
            .flex_shrink_0()
            .justify_end()
            .gap(px(5.))
            .child(div().size(px(13.)).when(running, |slot| {
                slot.child(
                    gpui_kit::component::spinner::Spinner::new()
                        .with_size(px(13.))
                        .color(rgb(self.colors().accent).into()),
                )
            }));
        if self.prefs.metrics {
            let timing = self
                .ui
                .elapsed
                .get(mode)
                .map(|ms| format!("{:.1} s", *ms as f32 / 1000.))
                .unwrap_or_else(|| "—".into());
            d = d.child(
                self.button("panel/bill", timing, false, cx)
                    .h(px(22.))
                    .min_w(px(44.))
                    .px(px(4.))
                    .text_size(px(11.))
                    .bg(rgb(self.colors().soft)),
            );
        }
        if mode != "hint" && !self.prefs.metrics {
            return d;
        }
        let paused = self.paused || (mode == "hint" && self.reading_hints());
        let label = if paused {
            t("Paused").to_owned()
        } else if self.prefs.metrics && running {
            format!("{} s", self.ui.work_seconds)
        } else if self.prefs.metrics {
            let last = if mode == "hint" {
                self.last_hint
            } else {
                self.last_summary
            };
            let every = self
                .get(&format!("{mode}_seconds"), cx)
                .parse::<u64>()
                .unwrap_or_default();
            if every > 0 {
                format!(
                    "{} s",
                    every.saturating_sub(self.ms().saturating_sub(last) / 1000)
                )
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        let id = match (mode, paused) {
            ("hint", true) => "hints-paused",
            ("hint", false) => "hints-timer",
            (_, true) => "notes-paused",
            (_, false) => "notes-timer",
        };
        d.child(
            self.small(label.clone())
                .id(id)
                .aria_label(label)
                .test_support()
                .min_w(px(if self.prefs.polish { 74. } else { 44. }))
                .whitespace_nowrap()
                .when(paused, |d| d.text_color(rgb(self.colors().accent))),
        )
    }
    fn advice(&self, width: f32, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let count = self.hints.iter().filter(|h| !h.hidden).count();
        let mut header = row()
            .gap(px(3.))
            .flex_shrink_0()
            .flex_wrap()
            .child(heading(
                if count > 0 {
                    format!("{} · {count}", t("Hints"))
                } else {
                    t("Hints").into()
                },
                c.other,
            ))
            .child(self.stats("hint", cx));
        if self.ui.undone.is_some() {
            header = header.child(
                self.button("undo-hint", t("Undo dismiss"), false, cx)
                    .h(px(24.))
                    .px(px(3.)),
            );
        }
        header = header.child(
            self.control("modal/history", t("Hint history"), false, true, cx)
                .size(px(24.))
                .p_0()
                .child(icon("hintHistory", 16.)),
        );
        if count > 0 {
            header = header.child(
                self.button(
                    "show-why",
                    t(if self.ui.why { "Hide context" } else { "Why?" }),
                    self.ui.why,
                    cx,
                )
                .h(px(24.))
                .px(px(5.))
                .text_size(px(12.)),
            );
        }
        header = header.child(
            self.button(
                "hint",
                if !self.hints.iter().any(|h| !h.hidden && !h.pinned) {
                    t("Get hint")
                } else {
                    t("New wording")
                },
                false,
                cx,
            )
            .bg(rgb(c.soft))
            .h(px(24.))
            .px(px(7.))
            .text_size(px(12.)),
        );
        let mut items = column()
            .id("hint-list")
            .test_support()
            .overflow_y_scroll()
            .flex_1()
            .on_hover(cx.listener(|v, hover, _, cx| {
                v.hover = *hover;
                cx.notify();
            }));
        if count == 0 {
            items = items.child(self.small(self.hint_placeholder()));
        }
        let timers_paused = self.paused || self.reading_hints();
        let mut visible = self
            .hints
            .iter()
            .enumerate()
            .filter(|(_, h)| !h.hidden)
            .collect::<Vec<_>>();
        visible.sort_by_key(|(_, h)| !h.pinned);
        for (i, h) in visible {
            let kind = h.label();
            let color = if h.kind == "revisit" || h.kind == "challenge" {
                0xf7ba67
            } else {
                c.other
            };
            let mut text = div()
                .flex()
                .flex_1()
                .min_w_0()
                .gap(px(6.))
                .when(width < 398., |d| d.flex_col())
                .child(
                    div()
                        .w(px(if self.prefs.polish { 99. } else { 75. }))
                        .flex_shrink_0()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(color))
                        .child(format!("↪  {kind}")),
                );
            let mut words = column().flex_1().gap(px(5.)).child(
                div()
                    .line_height(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(h.text.clone()),
            );
            if self.ui.why {
                words = words.child(self.small(h.why.clone()));
            }
            if !h.pinned {
                words = words.child(
                    row()
                        .gap(px(7.))
                        .child(
                            div()
                                .id(("hint-track", i))
                                .test_support()
                                .flex_1()
                                .h(px(4.))
                                .rounded_full()
                                .bg(rgb(c.soft))
                                .child(
                                    div().h_full().rounded_full().bg(rgb(c.accent)).w(relative(
                                        (h.remaining.as_secs_f32()
                                            / h.lifetime.as_secs_f32().max(1.))
                                        .min(1.),
                                    )),
                                ),
                        )
                        .child(div().flex_shrink_0().w(px(7.)).h(px(9.)).when(
                            timers_paused,
                            |slot| {
                                slot.child(
                                    div()
                                        .id(("hint-pause", i))
                                        .test_support()
                                        .aria_label(t("Paused"))
                                        .size_full()
                                        .border_x_2()
                                        .border_color(rgb(c.accent)),
                                )
                            },
                        ))
                        .child(
                            self.small(format!("{} s", h.remaining.as_secs_f32().ceil() as u64))
                                .min_w(px(29.))
                                .text_right(),
                        ),
                );
            }
            text = text.child(words);
            let topic = self.hint_topic(i);
            items = items.child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .gap(px(4.))
                    .py(px(10.))
                    .border_b_1()
                    .border_color(rgb(c.line))
                    .child(text.id(("idea", i)).when_some(topic, |d, n| {
                        d.cursor_pointer().on_click(cx.listener(move |v, _, w, cx| {
                            if !v.ui.visible(Page::Topics) {
                                v.select_panel(Page::Topics, w, cx);
                            }
                            v.click(&format!("evidence/{n}"), w, cx);
                        }))
                    }))
                    .child(
                        self.control(
                            format!("pin/{i}"),
                            if h.pinned {
                                tr("Unpin", "Odepnij")
                            } else {
                                tr("Pin", "Przypnij")
                            },
                            h.pinned,
                            true,
                            cx,
                        )
                        .size(px(23.))
                        .p_0()
                        .child("⚐"),
                    )
                    .child(
                        self.button(format!("hide/{i}"), "×", false, cx)
                            .size(px(22.))
                            .p_0()
                            .text_color(rgb(c.muted)),
                    ),
            );
        }
        column()
            .bg(rgb(c.hint))
            .px(px(11.))
            .py(px(9.))
            .gap(px(5.))
            .child(header)
            .child(items)
    }
    fn live_notes(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let header = row()
            .gap(px(5.))
            .flex_shrink_0()
            .flex_wrap()
            .child(heading(t("Live notes"), c.muted))
            .child(self.stats("summary", cx))
            .child(
                self.button("summary", t("Refresh"), false, cx)
                    .bg(rgb(c.soft))
                    .text_size(px(12.))
                    .h(px(24.))
                    .px(px(6.)),
            )
            .child(
                self.button(
                    "fold",
                    if self.ui.folded {
                        t("Expand")
                    } else {
                        t("Collapse")
                    },
                    false,
                    cx,
                )
                .bg(rgb(c.soft))
                .text_size(px(12.))
                .h(px(24.))
                .px(px(6.)),
            );
        let text = if self.processing == Some("summary") && !self.output.is_empty() {
            &self.output
        } else {
            &self.summary
        };
        column()
            .px(px(11.))
            .py(px(9.))
            .gap(px(6.))
            .bg(rgb(c.panel))
            .child(header)
            .when(!self.ui.folded, |d| {
                d.child(column().id("summary").flex_1().overflow_y_scroll().child(
                    if text.is_empty() {
                        div()
                            .child(t("Decisions, tasks and open questions will appear here."))
                            .into_any_element()
                    } else {
                        TextView::markdown("notes", text.clone()).into_any_element()
                    },
                ))
            })
    }

    pub(super) fn live_view(&self, width: f32, h: f32, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let a = self.prefs.analysis && !self.ui.no_hints;
        let n = self.prefs.analysis && !self.ui.no_summary;
        let narrow = width <= 680.;
        let wide = width >= 1320. && a && n;
        let mut head = column()
            .flex_shrink_0()
            .px(px(10.))
            .mt(px(9.))
            .child(self.deck(width, h, cx));
        if self.prefs.metrics {
            let mut meters = row().gap(px(14.)).py(px(6.));
            for (i, key) in ["Microphone", "Computer"].into_iter().enumerate() {
                let silent = !self.paused
                    && self.ms().saturating_sub(self.last_signal[i]) >= 5000
                    && self
                        .devices
                        .iter()
                        .any(|d| d.2 == (i == 0) && self.prefs.ids.contains(&d.0));
                meters = meters
                    .child(self.small(t(key)))
                    .child(
                        div()
                            .flex_1()
                            .h(px(6.))
                            .rounded_full()
                            .bg(rgb(c.soft))
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(rgb(c.other))
                                    .w(relative(self.level(i).sqrt())),
                            ),
                    )
                    .when(silent, |d| {
                        d.child(self.small(tr("No signal", "Brak sygnału")))
                    });
            }
            head = head.child(meters).child(self.bill(cx));
        } else {
            head = head.mb(px(16.));
        }
        let mut panes = div()
            .flex()
            .min_h_0()
            .flex_1()
            .border_t_1()
            .border_color(rgb(c.line))
            .bg(rgb(c.line))
            .gap(px(1.))
            .when(narrow, |d| d.flex_col())
            .child(self.turns(true, cx));
        if wide {
            panes = panes
                .child(self.advice(width * 0.263, cx).w(relative(0.263)))
                .child(self.live_notes(cx).w(relative(0.313)));
        } else if a || n {
            let mut side = column()
                .bg(rgb(c.bg))
                .when(narrow, |d| d.h(relative(0.65)))
                .when(!narrow, |d| d.w(relative(0.5)));
            let total =
                (h - if self.prefs.metrics { 213. } else { 140. }) * if narrow { 0.65 } else { 1. };
            if a {
                side = side.child(
                    self.advice(if narrow { width } else { width / 2. }, cx)
                        .when(n && !self.ui.folded, |d| {
                            d.h(px(total * self.prefs.hint_share.clamp(0.10, 0.9)))
                                .min_h(px(110.))
                                .max_h(relative(0.8))
                        })
                        .when(!n || self.ui.folded, |d| d.flex_1()),
                );
            }
            if n && a && !self.ui.folded {
                side = side.child(self.divider(Split::Live, total, cx));
            }
            if n {
                side = side.child(
                    self.live_notes(cx)
                        .when(!self.ui.folded || !a, |d| d.flex_1())
                        .when(self.ui.folded && a, |d| d.min_h(px(44.)).flex_shrink_0()),
                );
            }
            panes = panes.child(side);
        }
        column().flex_1().child(head).child(panes)
    }
    pub(super) fn chosen(&self) -> Div {
        let mut d = column().gap(px(9.));
        for (i, q) in self.questions.iter().enumerate() {
            if q.question_in_note {
                d = d.child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(q.question.clone()),
                );
            }
            if let Some(a) = q.answer.as_ref().filter(|_| q.in_note) {
                d = d.child(TextView::markdown(("chosen", i), a.clone()));
            }
        }
        d
    }
    // Keep the draft empty until a suggested title can be applied after Stop.
    pub(super) fn meeting_heading(&self, cx: &App) -> String {
        let title = self.get("title", cx);
        if !title.trim().is_empty() {
            return title;
        }
        let Some(id) = self.id.as_deref() else {
            return t("New meeting").into();
        };
        if let Some(meeting) = self
            .history
            .iter()
            .find(|m| m.id == id && !m.title.trim().is_empty())
        {
            return meeting.title.clone();
        }
        // The sidebar refresh runs asynchronously when a recording starts.
        chrono::NaiveDateTime::parse_from_str(id, "%Y%m%d%H%M%S%3f")
            .map(crate::default_meeting_title)
            .unwrap_or_else(|_| t("Meeting").into())
    }

    pub(super) fn result_view(&self, width: f32, h: f32, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let compact = width < 530. || h < 700.;
        let mut d = column().flex_1().pb(px(10.));
        if self.ui.rename {
            let mut edit = row().gap(px(8.)).child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(Input::new(&self.fields["title_edit"]).aria_label(t("Meeting title"))),
            );
            if !self.ui.suggested.is_empty() || !self.summary.is_empty() {
                edit = edit.child(
                    self.control("suggest-title", t("Suggest another title"), false, true, cx)
                        .child(icon("suggestTitle", 17.)),
                );
            }
            d = d.child(
                column()
                    .bg(rgb(c.panel))
                    .p(px(12.))
                    .rounded(px(12.))
                    .mt(px(10.))
                    .gap(px(6.))
                    .child(heading(t("Meeting title"), c.muted))
                    .child(edit)
                    .child(
                        row()
                            .gap(px(6.))
                            .child(div().flex_1().child(self.small(t("Meeting saved"))))
                            .child(self.button("cancel-title", t("Cancel"), false, cx))
                            .child(self.button("rename", t("Save"), true, cx)),
                    ),
            );
        } else {
            d = d.child(
                row()
                    .gap(px(10.))
                    .my(px(if compact { 6. } else { 15. }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .line_clamp(2)
                            .text_size(px(if compact { 23. } else { 34. }))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.meeting_heading(cx)),
                    )
                    .child(
                        self.control("edit-title", t("Rename meeting"), false, true, cx)
                            .child(icon("rename", 18.)),
                    ),
            );
        }
        d = d
            .child(
                row()
                    .gap(px(6.))
                    .child(div().flex_1().child(self.small(clock(self.ms()))))
                    .child(
                        self.control("folder", t("Meeting files"), false, true, cx)
                            .child(icon("folder", 16.))
                            .child(t("Meeting files")),
                    )
                    .child(
                        self.control(
                            "start",
                            t("Resume"),
                            false,
                            self.busy.is_none() && self.processing.is_none() && !self.ui.finishing,
                            cx,
                        )
                        .bg(rgb(self.primary()))
                        .text_color(rgb(self.ink()))
                        .child(icon("resume", 15.).text_color(rgb(self.ink())))
                        .child(t("Resume")),
                    ),
            )
            .child(self.bill(cx));
        let mut tabs = row().flex_wrap().gap(px(5.)).mb(px(8.)).flex_shrink_0();
        for (id, key, tab) in [
            ("tab/brief", "Notes", Tab::Brief),
            ("tab/full", "Transcript", Tab::Full),
            ("tab/questions", "Questions", Tab::Questions),
            ("tab/quality", "Quality", Tab::Quality),
            ("tab/history", "Hint history", Tab::History),
        ] {
            let mut name = t(key).to_owned();
            if tab == Tab::Questions && !self.questions.is_empty() {
                name.push_str(&format!(" · {}", self.questions.len()));
            }
            tabs = tabs.child(
                self.button(id, name, tab == self.ui.tab, cx)
                    .px(px(if compact { 5. } else { 11. })),
            );
        }
        d = d.child(tabs);

        match self.ui.tab {
            Tab::Full => d.child(self.turns(false, cx)),
            Tab::Questions => d.child(self.qa(cx)),
            Tab::Quality | Tab::History => {
                let (id, content) = if self.ui.tab == Tab::Quality {
                    ("quality-tab", self.quality(cx))
                } else {
                    ("history-tab", self.hint_history(cx))
                };
                d.child(
                    column()
                        .id(id)
                        .test_support()
                        .flex_1()
                        .overflow_y_scroll()
                        .p(px(15.))
                        .bg(rgb(c.panel))
                        .rounded(px(12.))
                        .child(content),
                )
            }
            Tab::Brief => {
                let manual = self.get("manual", cx);
                let mut body = column()
                    .id("brief")
                    .flex_1()
                    .overflow_y_scroll()
                    .gap(px(13.))
                    .p(px(15.))
                    .bg(rgb(c.panel))
                    .rounded(px(12.));
                if !manual.is_empty() {
                    body = body.child(heading(t("My notes"), c.accent)).child(manual);
                }
                if !self.summary.is_empty() {
                    body = body.child(TextView::markdown("saved-summary", self.summary.clone()));
                }
                body = body.child(self.chosen());
                if self.ui.finishing || self.processing == Some("final") {
                    if !self.output.is_empty() && self.processing == Some("final") {
                        body = body.child(self.small(self.output.clone()));
                    }
                    return d.child(body);
                }
                body = body.child(self.small(if self.transcript.is_empty() {
                    t("No transcript. Find the recording in the meeting files.")
                } else if self.summary.is_empty() {
                    t("No summary. Open the transcript.")
                } else {
                    t("AI summary · Minuta.md")
                }));
                d.child(body)
            }
        }
    }
}
