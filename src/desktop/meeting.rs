use super::view::{clock, column, heading, icon, row};
use super::*;
use gpui_kit::component::text::TextView;

// Peak response is immediate. Release by 6 dB per meter tick.
pub(super) fn meter_width(peak: f32, previous: f32) -> f32 {
    let level = 1. + peak.clamp(0.001, 1.).log10() / 3.;
    level.max(previous - 0.1).clamp(0., 1.)
}

fn caption_ms(row: &store::TranscriptTurn, line: &str) -> Option<u64> {
    if let Some(span) = row.span {
        return Some(span.start);
    }
    // Legacy captions store elapsed minutes, including minutes past the hour.
    let stamp = actions::split_line(line).0;
    stamp
        .split(':')
        .try_fold(0u64, |acc, part| {
            acc.checked_mul(60)?.checked_add(part.parse().ok()?)
        })?
        .checked_mul(1000)
}

// Turns arrive in start-time order, including late ASR completions. Give
// interleaved turns a shared scale without changing the order or splitting text.
pub(super) fn overlaps(rows: &[store::TranscriptTurn]) -> Vec<Option<(u64, u64)>> {
    let mut groups = vec![None; rows.len()];
    let mut i = 0;
    while i < rows.len() {
        let Some(first) = rows[i].span.filter(|s| s.end > s.start) else {
            i += 1;
            continue;
        };
        let mut end = first.end;
        let mut j = i + 1;
        let mut mixed = false;
        while let Some(next) = rows.get(j).and_then(|r| r.span) {
            if next.start >= end || next.start < first.start || next.end <= next.start {
                break;
            }
            mixed |= next.source != first.source;
            end = end.max(next.end);
            j += 1;
        }
        if mixed {
            groups[i..j].fill(Some((first.start, end)));
        }
        i = j;
    }
    groups
}

fn time_range(
    turn: &store::TranscriptTurn,
    span: store::TurnSpan,
    (start, end): (u64, u64),
    cx: &App,
) -> impl IntoElement {
    let c = cx.theme().colors;
    let color = if span.source == 0 {
        c.primary
    } else {
        c.foreground
    };
    let short = |ms: u64| format!("{:02}:{:02}", ms / 60000, ms / 1000 % 60);
    let at = |ms: u64| format!("{}.{:03}", short(ms), ms % 1000);
    let tip = format!(
        "{} · {} – {}",
        t("Overlapping audio"),
        at(span.start),
        at(span.end)
    );
    let scale = 48. / (end - start) as f32;
    let width = ((span.end - span.start) as f32 * scale).clamp(3., 48.);
    let left = ((span.start - start) as f32 * scale).min(48. - width);
    column()
        .id(("overlap", turn.turn_id as usize))
        .aria_label(tip.clone())
        .test_support()
        .w(px(48.))
        .flex_shrink_0()
        .gap_0p5()
        .font_family("Consolas")
        .text_xs()
        .line_height(px(14.))
        .text_color(color)
        .child(short(span.start))
        .child(
            div().w_full().h(px(4.)).rounded_full().bg(c.border).child(
                div()
                    .ml(px(left))
                    .w(px(width))
                    .h_full()
                    .rounded_full()
                    .bg(color),
            ),
        )
        .child(
            div()
                .text_right()
                .text_color(c.muted_foreground)
                .child(short(span.end)),
        )
        .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
}

fn correction_marker(
    turn: &store::TranscriptTurn,
    rows: &[store::TranscriptTurn],
    generation: u64,
    selected: Option<u64>,
    view: WeakEntity<Desktop>,
    cx: &App,
) -> gpui_kit::component::popover::Popover {
    let (label, glyph, change, reason) = match turn.correction.as_ref() {
        _ if turn.manual_edit.is_some() => (t("Manual edit"), Glyph::Pencil, None, None),
        Some(c) if c.source == "memory" || c.source == "reference_spelling" => (
            t("Automatic correction"),
            Glyph::SpellCheck,
            Some(format!("{} → {}", c.heard, c.likely)),
            Some(c.reason.clone()),
        ),
        Some(c) if c.source == "script" => (
            t("Unexpected script"),
            Glyph::SpellCheck,
            Some(format!("{} → {}", c.heard, t("Hidden from transcript"))),
            None,
        ),
        _ => (t("Transcript repair"), Glyph::SpellCheck, None, None),
    };
    let original = turn.original_wording(rows);
    let displayed = turn.visible().to_owned();
    let mut tip = vec![label.to_string()];
    if let Some(text) = &change {
        tip.push(text.clone());
    }
    if let Some(reason) = &reason {
        tip.push(reason.clone());
    }
    tip.push(format!("{} · {original}", t("Original wording")));
    tip.push(t("Click for details").into());
    let tip = tip.join("\n");
    let id = turn.turn_id;
    let trigger = Button::new(("original", id as usize))
        .ghost()
        .small()
        .size(px(22.))
        .p_0()
        .child(icon(glyph, 16., cx).text_color(cx.theme().primary))
        .accessibility_label(tip.clone())
        .tooltip(tip);
    gpui_kit::component::popover::Popover::new(format!("correction-{generation}-{id}"))
        .trigger(trigger)
        .open(selected == Some(id))
        .on_open_change(move |open, _, cx| {
            let _ = view.update(cx, |v, cx| {
                if v.generation == generation {
                    if *open {
                        v.session.correction = Some(id);
                    } else if v.session.correction == Some(id) {
                        v.session.correction = None;
                    }
                    cx.notify();
                }
            });
        })
        .content(move |_, _, cx| {
            let c = cx.theme().colors;
            column()
                .id(("correction-scroll", id as usize))
                .w(px(340.))
                .max_h(px(300.))
                .gap_2()
                .text_sm()
                .child(
                    heading(label, c.primary)
                        .id(("correction-details", id as usize))
                        .aria_label(label)
                        .test_support(),
                )
                .when_some(change.clone(), |d, text| {
                    d.child(div().font_weight(FontWeight::SEMIBOLD).child(text))
                })
                .when_some(reason.clone(), |d, text| {
                    d.child(div().text_color(c.muted_foreground).child(text))
                })
                .child(heading(t("Original wording"), c.muted_foreground))
                .child(original.clone())
                .when(!displayed.is_empty(), |d| {
                    d.child(heading(t("Displayed wording"), c.muted_foreground))
                        .child(displayed.clone())
                })
                .overflow_y_scrollbar()
        })
}

fn amount(value: f64) -> String {
    format!("{value:.4} USD")
}
pub(super) fn values(cost: &Value, ms: u64) -> Vec<(&'static str, String)> {
    let audio = crate::costs::AudioCharges::from_costs(cost);
    let speech = audio.transcription;
    let llm = cost["llm_usd"].as_f64().unwrap_or_default();
    let partial = speech.is_none()
        || cost["partial_audio"] == true
        || cost["missing"].as_u64().unwrap_or_default() > 0;
    let total = audio.total + llm;
    let costs = crate::costs::ModelCosts::from_tasks(
        llm,
        cost["tasks"].as_array().into_iter().flatten().map(|task| {
            (
                task["mode"].as_str().unwrap_or_default(),
                task["usd"].as_f64().unwrap_or_default(),
                task["missing"].as_u64().unwrap_or_default(),
                task["calls"].as_u64().unwrap_or_default(),
                task["plan_calls"].as_u64().unwrap_or_default(),
                crate::costs::PlanEstimate::from_task(task),
            )
        }),
    );
    let live = speech.unwrap_or_default() + costs.live.usd;
    let partial_live = speech.is_none()
        || cost["partial_audio"] == true
        || costs.live.missing > 0
        || costs.other.present;
    let mut rows = Vec::new();
    rows.push((
        t(if cost["partial_audio"] == true {
            "Transcript segment"
        } else {
            "Transcript"
        }),
        speech.map_or_else(|| t("rate unavailable").into(), amount),
    ));
    if cost["repair_ms"].as_u64().unwrap_or_default() > 0 {
        rows.push((t("Transcript repair"), format!("{:.5} USD", audio.repair)));
    }
    let mut plan = crate::costs::PlanEstimate::from_task(&cost["astra_plan"]);
    let mut plan_calls = cost["astra_plan"]["plan_calls"]
        .as_u64()
        .unwrap_or_default();
    if plan_calls > 0 {
        rows.push((
            "Astra · Codex",
            super::billing::with_plan_price(
                format!("{} × {plan_calls}", t("ChatGPT plan")),
                plan,
                plan_calls,
            ),
        ));
    }
    for (name, group) in [
        (t("Live LLM"), &costs.live),
        (t("Final note"), &costs.final_note),
        (t("Post-meeting questions"), &costs.followup),
        (t("Other LLM"), &costs.other),
    ] {
        if group.present {
            plan_calls += group.plan_calls;
            plan.usd += group.plan.usd;
            plan.missing += group.plan.missing;
            let label = group.display(
                if group.usd == 0. && group.missing > 0 {
                    t("unpriced").into()
                } else {
                    amount(group.usd)
                },
                t("ChatGPT plan"),
            );
            rows.push((
                name,
                super::billing::with_plan_price(label, group.plan, group.plan_calls),
            ));
        }
    }
    let rate = |value: f64, incomplete: bool| {
        if ms == 0 || incomplete && value == 0. {
            "—".into()
        } else {
            format!("{:.3} USD/h", value * 3600000. / ms as f64)
        }
    };
    let estimate = |value, incomplete: bool| {
        if incomplete && value == 0. {
            t("unpriced").into()
        } else {
            amount(value)
        }
    };
    rows.push((
        t(if partial {
            "Partial total"
        } else if plan_calls > 0 {
            "API charges ≈"
        } else {
            "Total ≈"
        }),
        estimate(total, partial),
    ));
    if plan_calls > 0 {
        let incomplete = partial || plan.missing > 0;
        rows.push((
            t(if incomplete {
                "Partial estimated total"
            } else {
                "Estimated total"
            }),
            estimate(total + plan.usd, incomplete),
        ));
    }
    rows.push((
        t(if partial_live {
            "Partial live rate"
        } else {
            "Live rate"
        }),
        rate(live, partial_live),
    ));
    if costs.live.plan_calls > 0 {
        let incomplete = partial_live || costs.live.plan.missing > 0;
        rows.push((
            t(if incomplete {
                "Partial estimated live rate"
            } else {
                "Estimated live rate"
            }),
            rate(live + costs.live.plan.usd, incomplete),
        ));
    }
    if let Some(tasks) = cost["tasks"].as_array() {
        for (mode, label) in [
            ("memory", t("Live analysis cache")),
            ("hint", t("Hint cache")),
        ] {
            if let Some(rate) = super::billing::cache_rate(tasks, mode) {
                rows.push((label, rate));
            }
        }
    }
    rows
}

impl Desktop {
    fn bill(&self, width: f32, cx: &Context<Self>) -> (Div, f32) {
        let c = cx.theme().colors;
        if !self.meter["costs"].is_object() {
            return (div(), 0.);
        }
        let metrics = super::billing::meeting_metrics(&self.meter["costs"], self.ms());
        let details = metrics
            .iter()
            .map(|(k, v)| format!("{k}  {v}"))
            .collect::<Vec<_>>()
            .join("\n");
        let bar = self
            .control(
                A::Bill,
                t("Costs and response times"),
                self.ui.visible(Page::Costs) && self.ui.bill,
                true,
                cx,
            )
            .max_w(relative(1.))
            .tooltip(details)
            .px_1()
            .h_auto()
            .min_h(px(30.))
            .py_1()
            .bg(c.popover)
            .border_1()
            .border_color(c.border)
            .text_xs();
        // Only the available space chooses the layout. New digits, partial
        // estimates and missing readings must not push another cell down.
        let inline = width >= 900.;
        let columns = if width >= 600. { 4 } else { 2 };
        let compact = ((width - 40.).max(0.) / columns as f32).min(168.);
        let mut items = column().gap_1();
        for (r, group) in metrics.chunks(columns).enumerate() {
            let mut strip = row();
            for (j, (name, value)) in group.iter().enumerate() {
                let i = r * columns + j;
                let cell_width = if inline {
                    [178., 193., 201., 281.][i]
                } else {
                    compact
                };
                let cell = if inline {
                    row().gap_1()
                } else {
                    column().items_end()
                };
                strip = strip.child(
                    cell.w(px(cell_width))
                        .flex_none()
                        .px_1p5()
                        .when(j > 0, |cell| cell.border_l_1().border_color(c.border))
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .truncate()
                                .font_weight(FontWeight::NORMAL)
                                .text_color(c.muted_foreground)
                                .child(*name),
                        )
                        .child(
                            div()
                                .when(inline, |d| d.flex_1())
                                .when(!inline, |d| d.w_full())
                                .min_w_0()
                                .truncate()
                                .text_right()
                                .font_family("Consolas")
                                .text_size(px(13.))
                                .line_height(px(18.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(value.clone())
                                .id(("bill-value", i))
                                .test_support(),
                        )
                        .id(("bill-metric", i))
                        .test_support(),
                );
            }
            items = items.child(strip);
        }
        let height = if inline {
            38.
        } else if columns == 4 {
            52.
        } else {
            90.
        };
        let strip = row()
            .my_1()
            .flex_shrink_0()
            .child(bar.child(items).child(icon(Glyph::ChevronDown, 15., cx)));
        (strip, height)
    }
    fn vocabulary_strip(&self, width: f32, cx: &Context<Self>) -> impl IntoElement + use<> {
        let c = cx.theme().colors;
        let suggestions = self.pending_terms(cx);
        let undo = self.session.learned.first();
        let (total, added) = self.vocabulary_count(cx);
        let pending = suggestions.len();
        let (index, page) = super::settings::term_page(width, pending, self.session.term_page);
        let count = page.len();
        let hidden = pending - count;
        let range = if pending == 0 {
            t("Vocabulary").to_owned()
        } else if count == 1 {
            format!("{}{}{pending}", page.start + 1, t(" of "))
        } else {
            format!("{}–{}{}{pending}", page.start + 1, page.end, t(" of "))
        };
        let help = format!(
            "{} {total} · {} {added}\n{} {pending} · {} {hidden}",
            t("Vocabulary entries"),
            t("Added this session"),
            t("Pending suggestions"),
            t("Hidden from the strip")
        );
        let mut strip = row()
            .id("term-strip")
            .test_support()
            .flex_shrink_0()
            .border_t_1()
            .border_color(c.border)
            .h(px(36.))
            .gap(px(4.));
        for (i, value) in &suggestions[page.clone()] {
            let action = if self.suggestions[*i]["kind"] == "language" {
                t("Add language?")
            } else {
                t("Add")
            };
            strip = strip.child(
                row()
                    .id(("term-pill", *i))
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .rounded_full()
                    .bg(c.secondary)
                    .pl_1p5()
                    .pr_0p5()
                    .h(px(26.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .child(value.clone()),
                    )
                    .child(
                        self.control_in(
                            "pill/",
                            A::Add(*i),
                            format!("{action} {value}"),
                            false,
                            true,
                            cx,
                        )
                        .p_0()
                        .size(px(20.))
                        .text_color(c.primary)
                        .child("+"),
                    )
                    .child(
                        self.control_in(
                            "pill/",
                            A::Ignore(*i),
                            format!("{} {value}", t("Skip")),
                            false,
                            true,
                            cx,
                        )
                        .p_0()
                        .size(px(20.))
                        .child("×"),
                    ),
            );
        }
        if count == 0 {
            strip = strip.child(div().flex_1());
        }
        if let Some((_, value)) = undo {
            strip = strip.child(
                self.control_in(
                    "strip/",
                    A::Forget(0),
                    format!("{}{}{}", t("Added "), value, t(" · Undo")),
                    false,
                    true,
                    cx,
                )
                .p_0()
                .size(px(26.))
                .child("↶"),
            );
        }
        let counter = self
            .control_in(
                "strip/",
                A::Panel(Page::Language),
                range.clone(),
                false,
                true,
                cx,
            )
            .tooltip(help)
            .label(range)
            .px_1()
            .text_xs()
            .text_color(c.muted_foreground);
        if hidden == 0 {
            return strip.child(counter);
        }
        let arrow = |next: bool| {
            let (target, label, symbol, enabled) = if next {
                (index + 1, t("Next suggestions"), "›", page.end < pending)
            } else {
                (
                    index.saturating_sub(1),
                    t("Previous suggestions"),
                    "‹",
                    page.start > 0,
                )
            };
            self.control_in(
                if next { "next/" } else { "previous/" },
                A::TermPage(target),
                label,
                false,
                enabled,
                cx,
            )
            .p_0()
            .size(px(24.))
            .child(symbol)
        };
        strip.child(
            row()
                .flex_shrink_0()
                .child(arrow(false))
                .child(counter)
                .child(arrow(true)),
        )
    }
    pub(super) fn saved_transcript(&self) {
        self.list.set_follow_mode(FollowMode::Normal);
        self.list
            .reset_with_uniform_height(self.lines.len() + 1, px(56.));
    }
    fn turns(&self, live: bool, width: f32, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let mut d = column().flex_1().bg(c.popover).px_3().py_2p5().gap_2();
        if live {
            let mut bar = row()
                .h(px(24.))
                .flex_shrink_0()
                .gap_1p5()
                .child(heading(t("Live transcript"), c.muted_foreground));
            if !self.session.resume_tail && !self.list.is_following_tail() {
                bar = bar.child(self.button(A::Follow, t("↓ Live"), cx).primary().h(px(22.)));
            }
            if !self.paused
                && !self.session.stopping
                && let Some(name) = self.meter["currentVoice"].as_str()
            {
                bar = bar.child(
                    div()
                        .id("current-voice")
                        .aria_label(name.to_owned())
                        .test_support()
                        .max_w(relative(0.35))
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.primary)
                        .child(name.to_owned()),
                );
            }
            let mut status = vec![];
            if self.meter["splitDeferred"] == true {
                status.push(tr("Split deferred until Stop", "Podział po zatrzymaniu").to_owned());
            }
            if self.prefs.voice_commands {
                status.push(
                    match self.meter["muted"].as_bool() {
                        Some(true) if self.analysis_enabled() => tr(
                            "Teams muted · Voice commands",
                            "Teams wyciszone · Polecenia głosowe",
                        ),
                        Some(true) => tr(
                            "Teams muted · Analysis off",
                            "Teams wyciszone · Analiza wyłączona",
                        ),
                        Some(false) => tr("Teams live", "Teams · Mikrofon włączony"),
                        None => tr("Teams mic unavailable", "Brak stanu mikrofonu Teams"),
                    }
                    .to_owned(),
                );
            }
            if let Some(state) = self.meter["voices"].as_str() {
                status.push(match state {
                    "failed" => t("Speaker detection unavailable").to_string(),
                    "starting" => t("Starting speaker detection…").into(),
                    _ => format!(
                        "{} · {}",
                        if self.accounts["nemotron"] == true {
                            "Nemotron 3"
                        } else {
                            "pyannote"
                        },
                        self.meter["voiceCount"]
                    ),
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
                        .min_w_0()
                        .truncate()
                        .text_right()
                        .text_xs()
                        .text_color(c.primary)
                        .child(status.join(" / ")),
                ),
            );
        }
        let lines = self.lines.clone();
        let turns = self.turns.clone();
        let mixed_voices = self.session.mixed_voices.clone();
        let overlaps = self.overlaps.clone();
        let lang = crate::i18n::current();
        let local_name = tasks::local_owner(&self.topics).to_owned();
        let selection = self.selection.clone();
        let editable = self.busy.is_none();
        let weak = cx.entity().downgrade();
        let evidence = self
            .session
            .selected
            .and_then(|i| self.topics.topics.get(i))
            .and_then(|t| t.fields.get("evidence")?["turn_id"].as_u64())
            .and_then(|id| store::TranscriptTurn::presentation_index(&turns, id));
        let local_draft = self.meter["local_draft"] == true;
        let stable =
            [0, 1].map(|i: usize| self.meter["stable"][i].as_u64().unwrap_or_default() as usize);
        let preview = self.meter["preview"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        // Keep voice activity outside the caption array. Indices continue to address
        // real utterances for speaker edits, playback, selection and board citations.
        let mut private = BTreeMap::<usize, Vec<(usize, talk::Entry)>>::new();
        let show_actions = self.analysis_enabled() && self.can_ask() && !self.session.voice_pending;
        for (index, entry) in self.session.voice_entries.iter().enumerate() {
            let slot = turns
                .iter()
                .zip(lines.iter())
                .position(|(row, line)| caption_ms(row, line).is_some_and(|start| start > entry.ms))
                .unwrap_or(lines.len());
            private
                .entry(slot)
                .or_default()
                .push((index, entry.clone()));
        }
        if private.is_empty() && lines.is_empty() && preview.is_empty() {
            d = d.child(self.small(if live {
                t("Waiting for the first turn…")
            } else {
                t("No transcript.")
            }));
        }
        let generation = self.generation;
        let selected = self.session.correction;
        let open_turn = self.session.turn_menu;
        let transcript = list(self.list.clone(), move |i, _, cx| {
            let mut slot = column().w_full().flex_shrink_0();
            if let Some(entries) = private.get(&i) {
                for (index, entry) in entries {
                    let n = *index;
                    slot = slot.child(
                        column()
                            .id(("private-voice", n))
                            .test_support()
                            .flex_shrink_0()
                            .bg(c.primary.opacity(0.08))
                            .rounded_md()
                            .border_l_2()
                            .border_color(c.primary)
                            .mb_2()
                            .py_1()
                            .px_2()
                            .gap_1()
                            .child(
                                row()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(c.primary)
                                    .child(clock(entry.ms))
                                    .child(entry.label())
                                    .child(if entry.destination == talk::Destination::Note {
                                        tr("· My notes", "· Moje notatki")
                                    } else {
                                        tr("· Only you", "· Tylko Ty")
                                    }),
                            )
                            .child(div().whitespace_normal().child(entry.text.clone()))
                            .when(
                                show_actions && entry.destination != talk::Destination::Note,
                                |slot| {
                                    let mut buttons = row().gap_1().flex_wrap();
                                    for (action, label) in [
                                        (
                                            A::EditVoice(n),
                                            tr("Edit in Questions", "Edytuj w Pytaniach"),
                                        ),
                                        (
                                            A::VoiceCommand(n),
                                            tr("Run as command", "Wykonaj polecenie"),
                                        ),
                                    ] {
                                        let weak = weak.clone();
                                        buttons = buttons.child(
                                            Button::new(format!("{action:?}"))
                                                .ghost()
                                                .small()
                                                .text_xs()
                                                .px_1()
                                                .label(label)
                                                .on_click(move |_, w, cx| {
                                                    let _ = weak.update(cx, |v, cx| {
                                                        v.click(action.clone(), w, cx)
                                                    });
                                                }),
                                        );
                                    }
                                    slot.child(buttons)
                                },
                            ),
                    );
                }
            }
            let Some(line) = lines.get(i) else {
                if !live || preview.is_empty() {
                    return slot.into_any_element();
                }
                return slot
                    .w_full()
                    .gap_1()
                    .children(preview.lines().enumerate().map(|(index, line)| {
                        let (speaker, words) = line.split_once(" · ").unwrap_or(("", line));
                        div()
                            .id(("draft", index))
                            .aria_label(if speaker == "Ja" {
                                local_name.clone()
                            } else {
                                lang.speaker(speaker).to_owned()
                            })
                            .test_support()
                            .flex()
                            .w_full()
                            .min_w_0()
                            .flex_shrink_0()
                            .line_height(px(22.))
                            .gap_2p5()
                            .bg(c.secondary)
                            .rounded(px(5.))
                            .border_l_2()
                            .border_color(c.primary)
                            .px_1p5()
                            .py_0p5()
                            .min_h(px(25.))
                            .child(
                                div()
                                    .w(px(42.))
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(c.primary)
                                    .font_family("Consolas")
                                    .child(t("Now")),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c.primary)
                                    .max_w(relative(0.35))
                                    .truncate()
                                    .child(if speaker == "Ja" {
                                        local_name.clone()
                                    } else {
                                        lang.speaker(speaker).to_owned()
                                    }),
                            )
                            .child(
                                div()
                                    .id(("draft-text", index))
                                    .test_support()
                                    .min_w_0()
                                    .flex_1()
                                    .whitespace_normal()
                                    .child(if local_draft {
                                        let n = stable[usize::from(speaker != "Ja")];
                                        let n = if words.is_char_boundary(n) { n } else { 0 };
                                        StyledText::new(words.to_owned())
                                            .with_highlights((n < words.len()).then_some((
                                                n..words.len(),
                                                HighlightStyle {
                                                    color: Some(c.muted_foreground),
                                                    ..Default::default()
                                                },
                                            )))
                                            .into_any_element()
                                    } else {
                                        words.to_owned().into_any_element()
                                    }),
                            )
                    }))
                    .into_any_element();
            };
            if turns.get(i).is_some_and(store::TranscriptTurn::hidden) {
                return slot.into_any_element();
            }
            let (stamp, speaker, text) = actions::split_line(line);
            let mut r = div()
                .flex()
                .gap_2p5()
                .px_1p5()
                .pb_2()
                .line_height(px(22.))
                .w_full()
                .when(Some(i) == evidence, |d| {
                    d.bg(c.secondary).border_l_2().border_color(c.primary)
                });
            if let Some(turn) = turns.get(i)
                && let Some(span) = turn.span
                && let Some(group) = overlaps.get(i).copied().flatten()
            {
                r = r.child(time_range(turn, span, group, cx));
            } else if !stamp.is_empty() {
                r = r.child(
                    div()
                        .w(px(44.))
                        .flex_shrink_0()
                        .font_family("Consolas")
                        .text_color(c.muted_foreground)
                        .text_xs()
                        .child(stamp.to_owned()),
                );
            }
            if let Some(turn) = turns.get(i)
                && (turn.resegment.is_some()
                    || turn.correction.is_some()
                    || turn.manual_edit.is_some())
            {
                r = r.child(correction_marker(
                    turn,
                    &turns,
                    generation,
                    selected,
                    weak.clone(),
                    cx,
                ));
            }
            let dialogue = turns.get(i).and_then(|row| row.dialogue_text(line, "\n"));
            // A split turn names its speakers in the text, so its menu goes below.
            let split = dialogue.is_some();
            let mut edit_whole = None;
            if !speaker.is_empty() && (!split || editable) {
                let name = if split {
                    t("Edit whole turn").to_owned()
                } else if speaker == "Ja" {
                    local_name.clone()
                } else if live
                    && speaker == "Rozmówcy"
                    && let Some(voices) = turns.get(i).and_then(|r| mixed_voices.get(&r.turn_id))
                {
                    voices.clone()
                } else {
                    lang.speaker(speaker).to_owned()
                };
                let person = if split {
                    div().text_xs().text_color(c.muted_foreground)
                } else {
                    div()
                        .text_color(if live::local(speaker) {
                            c.primary
                        } else {
                            c.foreground
                        })
                        .font_weight(FontWeight::BOLD)
                }
                .truncate()
                .child(name.clone());
                if let Some(turn) = turns.get(i).filter(|_| editable) {
                    let id = turn.turn_id;
                    let view = weak.clone();
                    let content = weak.clone();
                    let trigger = Button::new(("speaker", i))
                        .ghost()
                        .small()
                        .h(px(22.))
                        .px_0()
                        .max_w(px(width * 0.35))
                        .accessibility_label(name)
                        .child(if split { person } else { person.underline() });
                    let menu = gpui_kit::component::popover::Popover::new(format!(
                        "speaker-menu-{generation}-{id}"
                    ))
                    .trigger(trigger)
                    .open(open_turn == Some(id))
                    .on_open_change(move |open, w, cx| {
                        let _ = view.update(cx, |v, cx| {
                            if v.generation == generation {
                                if *open && v.turns.get(i).is_some_and(|r| r.turn_id == id) {
                                    v.click(A::Edit(i), w, cx);
                                } else if !*open
                                    && v.session.turn_menu == Some(id)
                                    && v.editing == Some(i)
                                {
                                    v.clear_turn_menu();
                                    cx.notify();
                                    // Both triggers see this mouse-down. Resume scrolling
                                    // only after any replacement has taken over.
                                    if v.session.resume_tail {
                                        let view = cx.entity().downgrade();
                                        cx.defer(move |cx| {
                                            let _ = view.update(cx, |v, cx| {
                                                if v.generation == generation
                                                    && v.session.turn_menu.is_none()
                                                {
                                                    v.resume_turn_scroll();
                                                    cx.notify();
                                                }
                                            });
                                        });
                                    }
                                }
                            }
                        });
                    })
                    .content(move |_, w, cx| {
                        content
                            .update(cx, |v, cx| v.turn_menu(w, cx))
                            .unwrap_or_else(|_| div())
                    });
                    if split {
                        edit_whole = Some(row().child(menu));
                    } else {
                        r = r.child(menu);
                    }
                } else {
                    r = r.child(person.max_w(relative(0.35)));
                }
            }
            let body = dialogue
                .map(|s| lang.transcript(&s))
                .unwrap_or_else(|| lang.caption(text).into_owned());
            slot.child(
                r.child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            SelectableText::with_handle(("caption", i), selection.clone(), body)
                                .document_order(i as u64),
                        )
                        .children(edit_whole),
                ),
            )
            .into_any_element()
        })
        .min_h_0()
        .flex_1()
        .w_full();
        if live {
            d = d
                .child(transcript)
                .child(self.vocabulary_strip(width - 28., cx));
        } else {
            use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
            if !self.lines.is_empty() {
                d=d.child(self.small(tr("Select a speaker to change attribution or reinterpret a turn from audio.",
                    "Kliknij mówcę, aby zmienić przypisanie lub ponownie rozpoznać wypowiedź z nagrania.")));
            }
            let list_state = self.list.clone();
            let measured_width = self.session.transcript_width.clone();
            d = d.child(
                column()
                    .id("saved-transcript")
                    .test_support()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(column().flex_1().min_h_0().pr_3().child(transcript))
                    // ListState clears offscreen row estimates during the first layout and on width changes.
                    .child(
                        canvas(
                            move |_, w, _| {
                                let width = list_state.viewport_bounds().size.width;
                                if width > px(0.) && measured_width.replace(width) != width {
                                    let _ = list_state.with_uniform_item_height(px(56.));
                                    w.refresh();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_0(),
                    )
                    .child(
                        Scrollbar::vertical(&self.list)
                            .id("transcript-scrollbar")
                            .mode(ScrollbarMode::Always),
                    ),
            );
        }
        d
    }
    fn timer_color(paused: bool, cx: &App) -> Hsla {
        if !paused {
            return rgb(if cx.theme().is_dark() {
                0x62deca
            } else {
                0x087864
            })
            .into();
        }
        rgb(if cx.theme().is_dark() {
            0xffc36a
        } else {
            0x905000
        })
        .into()
    }
    pub(super) fn analysis_status(&self, cx: &Context<Self>) -> Div {
        let operation = self.streams.get("memory");
        let running = operation.is_some();
        // Wrap header actions around the whole group. Keep its slots even between updates.
        let d = row()
            .flex_grow_1()
            .flex_shrink_0()
            .justify_end()
            .gap_1p5()
            .child(div().size(px(13.)).when(running, |slot| {
                slot.child(
                    div().id("analysis-spinner").test_support().child(
                        gpui_kit::component::spinner::Spinner::new()
                            .with_size(px(13.))
                            .color(cx.theme().primary),
                    ),
                )
            }));
        let paused = self.paused && operation.is_none();
        let label = if let Some(reply) = operation {
            let queued = self.session.hint_requested;
            let secs = reply.started.elapsed().as_secs();
            if queued {
                let status = tr("Hint queued", "W kolejce");
                format!("{status} · {secs} s")
            } else if secs > 0 {
                format!("{secs} s")
            } else {
                tr("Working…", "Pracuję…").into()
            }
        } else if paused {
            t("Paused").to_owned()
        } else {
            self.hint_status(cx)
        };
        let id = "hints-timer";
        d.child(
            self.small(label.clone())
                .id(id)
                .aria_label(label)
                .test_support()
                .min_w(px(if self.prefs.polish { 78. } else { 56. }))
                .whitespace_nowrap()
                .when(paused, |d| d.text_color(Self::timer_color(true, cx))),
        )
    }
    fn advice(&self, width: f32, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let count = self.hints.iter().filter(|h| !h.hidden).count();
        let accent = Self::hint_accent(cx);
        let mut header = row()
            .gap_1()
            .flex_shrink_0()
            .flex_wrap()
            .child(heading(
                if count > 0 {
                    format!("{} · {count}", t("Hints"))
                } else {
                    t("Hints").into()
                },
                accent,
            ))
            .child(self.analysis_status(cx));
        if self.session.undone.is_some() {
            header = header.child(self.button(A::UndoHint, t("Undo"), cx));
        }
        header = header.child(
            self.control(A::Modal(Page::History), t("Hint history"), false, true, cx)
                .size(px(24.))
                .p_0()
                .child(icon(Glyph::RotateCcwClock, 16., cx)),
        );
        if count > 0 {
            header = header.child(
                self.button(
                    A::ShowWhy,
                    t(if self.session.why {
                        "Hide context"
                    } else {
                        "Why?"
                    }),
                    cx,
                )
                .px_1()
                .selected(self.session.why)
                .toggled(self.session.why),
            );
        }
        header = header.child(
            self.button(
                A::Hint,
                if !self.hints.iter().any(|h| !h.hidden && !h.pinned) {
                    t("Get hint")
                } else {
                    t("New wording")
                },
                cx,
            )
            .px_1()
            .secondary(),
        );
        let mut items = column()
            .id("hint-list")
            .test_support()
            .overflow_y_scroll()
            .vertical_scrollbar(&self.ui.hint_scroll)
            .track_scroll(&self.ui.hint_scroll)
            .flex_1()
            .on_hover(cx.listener(|v, hover, _, cx| {
                v.hover = *hover;
                cx.notify();
            }));
        if count == 0 {
            items = items.child(self.small(self.hint_placeholder()));
        }
        let mut visible = self
            .hints
            .iter()
            .enumerate()
            .filter(|(_, h)| !h.hidden)
            .collect::<Vec<_>>();
        visible.sort_by_key(|(_, h)| !h.pinned);
        for (i, h) in visible {
            let topic = self.hint_topic(i);
            let record = h
                .record
                .and_then(|id| opportunities::history(&self.topics).get(id));
            let previous = record
                .and_then(|r| r["previous"].as_u64())
                .and_then(|id| opportunities::history(&self.topics).get(id as usize))
                .and_then(|r| r["text"].as_str());
            let color = if matches!(h.kind.as_str(), "revisit" | "challenge") {
                c.warning
            } else {
                accent
            };
            let title = topic
                .map(|n| self.topics.topics[n].title.as_str())
                .unwrap_or(&h.subject);
            let toolbar = row()
                .gap_1()
                .flex_wrap()
                .child(
                    heading(h.label(), color)
                        .rounded_md()
                        .bg(color.opacity(0.13))
                        .px_1()
                        .py_0p5(),
                )
                .child(self.small(title.to_owned()).min_w_0().flex_1().truncate())
                .when(previous.is_some(), |d| {
                    d.child(self.small(t("Updated")).text_color(accent))
                })
                .child(
                    self.button(A::Address(i), t("Addressed"), cx)
                        .text_xs()
                        .px_1(),
                )
                .child(self.button(A::Hide(i), t("Dismiss"), cx).text_xs().px_1());
            let mut words = column().gap_1p5().flex_shrink_0().child(toolbar).child(
                column()
                    .gap_1()
                    .id(("idea", i))
                    .test_support()
                    .cursor_pointer()
                    .child(
                        div()
                            .whitespace_normal()
                            .text_size(px(if width < 330. { 16. } else { 18. }))
                            .line_height(px(24.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(h.text.clone()),
                    )
                    .on_click(cx.listener(move |v, _, w, cx| {
                        if let Some(n) = topic {
                            v.reveal_topic(n, w);
                            v.click(A::Evidence(n), w, cx);
                        } else {
                            v.click(A::ShowWhy, w, cx);
                        }
                    })),
            );
            if h.qa.is_some() {
                words = words.child(
                    row().child(
                        self.button(A::TraceQa(i), t("Based on your private Q&A"), cx)
                            .text_xs()
                            .text_color(accent)
                            .px_0p5(),
                    ),
                );
            }
            if let Some(previous) = previous {
                let expanded = self.session.compared.contains(&h.hint_id);
                words = words.child(
                    row().child(
                        self.button(
                            A::Compare(h.hint_id),
                            t(if expanded {
                                "Hide previous hint"
                            } else {
                                "Compare previous hint"
                            }),
                            cx,
                        )
                        .text_xs()
                        .px_0p5(),
                    ),
                );
                if expanded {
                    words = words.child(
                        self.small(previous.to_owned())
                            .pl_2()
                            .border_l_2()
                            .border_color(accent.opacity(0.5)),
                    );
                }
            }
            if h.lifetime.as_secs() >= 180 {
                words = words.child(self.small(t("High priority")));
            }
            if self.session.why {
                words = words.child(self.small(h.why.clone()));
            }
            let timers_paused = h.pinned || self.paused || self.reading_hints();
            let timer_color = Self::timer_color(timers_paused, cx);
            let label = t(if h.pinned {
                "Resume this hint"
            } else {
                "Pause this hint"
            });
            words = words.child(
                row()
                    .gap_2()
                    .child(
                        div()
                            .id(("hint-track", i))
                            .test_support()
                            .flex_1()
                            .h(px(4.))
                            .rounded_full()
                            .bg(c.secondary)
                            .child(
                                div().h_full().rounded_full().bg(timer_color).w(relative(
                                    (h.remaining.as_secs_f32() / h.lifetime.as_secs_f32().max(1.))
                                        .min(1.),
                                )),
                            ),
                    )
                    .child(
                        self.control(A::Pin(i), label, h.pinned, true, cx)
                            .tooltip(label)
                            .h(px(23.))
                            .px_1()
                            .text_xs()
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
                                            .border_color(timer_color),
                                    )
                                },
                            ))
                            .child(
                                self.small(format!(
                                    "{} s",
                                    h.remaining.as_secs_f32().ceil() as u64
                                ))
                                .text_color(timer_color)
                                .min_w(px(35.))
                                .text_right(),
                            ),
                    ),
            );
            items = items.child(words.py_2p5().border_b_1().border_color(c.border));
        }
        column()
            // Wide and stacked layouts have different parents behind the hints.
            .bg(if cx.theme().is_dark() {
                rgb(0x1e2331).into()
            } else {
                c.background.blend(accent.opacity(0.06))
            })
            .px_3()
            .py_2p5()
            .gap_1p5()
            .child(header)
            .child(items.min_h_0())
            .when(self.ui.modal.is_none(), |d| d.child(self.status(cx)))
    }
    fn lag_color(delay: u64, pending: Option<usize>, cx: &App) -> Hsla {
        let c = cx.theme().colors;
        match pending {
            Some(0) => c.success,
            _ if delay >= 60 => c.danger,
            _ if delay >= 30 => c.warning,
            _ => c.muted_foreground,
        }
    }

    fn lag_strip(&self, cx: &Context<Self>) -> Div {
        let mut pending = 0;
        let mut oldest = None;
        let mut audio = None;
        let mut now = self.ms();
        for (row, line) in self.turns.iter().zip(self.lines.iter()) {
            if row.hidden() || row.private_audio || live::muted_line(line) {
                continue;
            }
            if let Some(span) = row.span {
                now = now.max(span.end);
            }
            let drafts = &self.session.drafts;
            if !drafts.covered.contains(&row.turn_id)
                && !drafts
                    .delta
                    .as_ref()
                    .is_some_and(|d| d.skipped.contains(&row.turn_id))
            {
                pending += 1;
                oldest = oldest.or_else(|| caption_ms(row, line));
            }
            if audio.is_none() && self.audio_pending(row) {
                audio = caption_ms(row, line);
            }
        }
        let seconds = |start: Option<u64>| now.saturating_sub(start.unwrap_or(now)) / 1000;
        let tag = |id: &'static str, delay, turns| {
            let label = resources::lag_label(delay, turns);
            self.small(label.clone())
                .id(id)
                .test_support()
                .aria_label(label)
                .text_color(Self::lag_color(delay, turns, cx))
                .truncate()
                .min_w_0()
        };
        let delay = seconds(oldest);
        // Short batching intervals are normal unless speech is queuing rapidly.
        let pending = if delay < 15 && pending < 8 {
            0
        } else {
            pending
        };
        row()
            .gap_2()
            .min_w_0()
            .child(tag("analysis-lag", delay, Some(pending)))
            .when(seconds(audio) >= 15, |d| {
                d.child(tag("audio-lag", seconds(audio), None))
            })
    }

    fn astra_progress(&self) -> String {
        let name = if self.agent().is_some() {
            "Astra Agent"
        } else {
            "Astra Live"
        };
        let state = if let Some(activity) = self.agent_activity() {
            activity
        } else if let Some(reply) = self.streams.get("memory") {
            let elapsed = reply.started.elapsed().as_secs();
            let updating = tr("Updating note", "Aktualizuję notatkę");
            format!("{updating} · {elapsed} s")
        } else if self.session.failed.contains(&"memory") {
            tr("Update failed", "Błąd aktualizacji").into()
        } else if self.session.retry_analysis_at.is_some() {
            tr("Retrying", "Ponawiam").into()
        } else if self.paused {
            t("Paused").into()
        } else if self.session.note_due.is_some()
            || (self.last_analysis != self.transcript && self.has_meeting_speech())
        {
            tr("Update pending", "Oczekuję na aktualizację").into()
        } else if self.session.drafts.ready.is_none()
            && self.transcript != self.session.initial_text
            && self.has_meeting_speech()
        {
            tr("Draft needs refresh", "Szkic wymaga odświeżenia").into()
        } else {
            tr("Listening", "Słucham").into()
        };
        if let Some(ms) = self.session.drafts.updated_ms {
            let at = clock(ms);
            let updated = tr("Last update", "Ostatnia aktualizacja");
            format!("{name} · {state} · {updated} {at}")
        } else {
            format!("{name} · {state}")
        }
    }

    pub(super) fn live_view(&self, width: f32, h: f32, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let a = self.analysis_enabled() && !self.ui.no_hints;
        let n = !self.ui.no_notes;
        let narrow = width <= 680.;
        let wide = width >= 1200. && a && n && !self.ui.folded;
        let mut head = column()
            .flex_shrink_0()
            .px_2p5()
            .mt_2p5()
            .child(self.deck(width, h, cx));
        let mut header_height = if h <= 700. { 99. } else { 117. };
        let warning = self.audio_status();
        let show_astra = self.session.drafts.listener.is_some() && self.analysis_enabled();
        let show_lag = self.recording
            && self.analysis_enabled()
            && (self.prefs.auto_notes || self.prefs.automatic || show_astra);
        if self.prefs.metrics {
            let inner = width - 20.;
            let mut meters = row().gap_2().h(px(30.)).min_w_0();
            if let Some(message) = warning {
                meters = meters.child(
                    self.small(message.clone())
                        .truncate()
                        .min_w_0()
                        .text_color(c.primary)
                        .id("audio-warning")
                        .test_support()
                        .tooltip(move |w, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(message.clone()).build(w, cx)
                        }),
                );
            }
            for (i, key) in ["Microphone", "Computer"].into_iter().enumerate() {
                if self.devices.active[i].is_none() {
                    continue;
                }
                let silent = !self.paused && self.ms().saturating_sub(self.last_signal[i]) >= 5000;
                meters = meters
                    .child(self.small(t(key)).flex_shrink_0())
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(20.))
                            .h(px(6.))
                            .rounded_full()
                            .bg(c.secondary)
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(c.primary)
                                    .w(relative(self.meter_width[i])),
                            ),
                    )
                    .when(silent, |d| {
                        d.child(self.small(tr("No signal", "Brak sygnału")).truncate())
                    });
            }
            if show_lag && !show_astra {
                meters = meters.child(self.lag_strip(cx));
            }
            // Leave room for both inputs and their no-signal warnings.
            let together = inner >= 1020.;
            let (bill, bill_height) = self.bill(if together { inner - 420. } else { inner }, cx);
            let meters = meters
                .when(together, |d| d.flex_1())
                .id("audio-meters")
                .test_support();
            if together {
                head = head.child(row().gap_3().child(meters).child(bill));
                header_height += bill_height.max(30.);
            } else {
                head = head.child(meters).child(bill);
                header_height += 30. + bill_height;
            }
        } else if !show_astra || warning.is_some() {
            head = head
                .child(
                    row()
                        .gap_2()
                        .h(px(18.))
                        .child(
                            self.small(warning.unwrap_or_default())
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(c.primary),
                        )
                        .when(show_lag && !show_astra, |d| d.child(self.lag_strip(cx))),
                )
                .mb_1();
            header_height += 22.;
        }
        if show_astra {
            let label = self.astra_progress();
            let progress = self
                .small(label.clone())
                .id("astra-live-progress")
                .test_support()
                .aria_label(label)
                .h(px(22.))
                .truncate()
                .text_color(c.primary);
            let mut strip = row()
                .gap_1p5()
                .h(px(22.))
                .child(progress.flex_1().min_w_0())
                .when(show_lag, |d| d.child(self.lag_strip(cx)));
            if let Some(agent) = self.agent().filter(|a| a.running()) {
                let (action, label, short) = if agent.answering() {
                    (A::StopAnswer, t("Stop answer"), t("Stop answer"))
                } else {
                    (A::SkipTurn, t("Skip this update"), t("Skip"))
                };
                strip = strip.child(
                    self.control(action, label, false, true, cx)
                        .h(px(22.))
                        .child(short),
                );
            }
            head = head.child(strip);
            header_height += 22.;
        }
        let mut panes = div()
            .flex()
            .min_h_0()
            .flex_1()
            .border_t_1()
            .border_color(c.border)
            .bg(view::panel_edge(cx))
            .gap(px(2.))
            .when(narrow, |d| d.flex_col())
            .child(self.turns(
                true,
                if wide {
                    width * 0.424
                } else if narrow || !(a || n) {
                    width
                } else {
                    width * 0.5
                },
                cx,
            ));
        if wide {
            panes = panes
                .child(self.advice(width * 0.263, cx).w(relative(0.263)))
                .child(self.live_notes(cx).w(relative(0.313)));
        } else if a || n {
            let mut side = column()
                .bg(c.background)
                .when(narrow, |d| d.h(relative(0.65)))
                .when(!narrow, |d| d.w(relative(0.5)));
            let total = (h - header_height) * if narrow { 0.65 } else { 1. };
            let hints = || self.advice(if narrow { width } else { width / 2. }, cx);
            if a && n && !self.ui.folded {
                side = side.child(self.split(
                    Split::Live,
                    total * self.prefs.hint_share,
                    hints().size_full(),
                    self.live_notes(cx).size_full(),
                    cx,
                ));
            } else {
                if a {
                    side = side.child(hints().flex_1());
                }
                if n {
                    side = side.child(
                        self.live_notes(cx)
                            .when(!a, |d| d.flex_1())
                            .when(a, |d| d.min_h(px(44.)).flex_shrink_0()),
                    );
                }
            }
            panes = panes.child(side);
        }
        column()
            .flex_1()
            .min_h_0()
            .child(head)
            .child(panes)
            .when(!a && self.ui.modal.is_none(), |d| {
                d.child(self.status(cx).mx_2())
            })
    }
    pub(super) fn chosen(&self) -> Div {
        let mut d = column().gap_2p5();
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

    fn has_details(&self, cx: &App) -> bool {
        !self.topics.topics.is_empty()
            || self.action_count() > 0
            || self.topics.memory["spoken_notes"]
                .as_array()
                .is_some_and(|n| !n.is_empty())
            || !self.get("manual", cx).trim().is_empty()
            || self
                .questions
                .iter()
                .any(|q| q.question_in_note || q.in_note && q.answer.is_some())
    }

    pub(super) fn select_saved_notes(&mut self, cx: &App) {
        if self.session.tab == Tab::Brief && self.summary.trim().is_empty() && self.has_details(cx)
        {
            self.session.tab = if self.topics.topics.is_empty() && self.action_count() == 0 {
                Tab::Details
            } else {
                Tab::Topics
            };
        }
    }

    pub(super) fn result_view(&self, width: f32, h: f32, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let compact = width < 530. || h < 700.;
        let mut d = column().flex_1().pb_2p5();
        if self.session.rename {
            let mut edit = row().gap_2().child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(Input::new(&self.fields["title_edit"]).aria_label(t("Meeting title"))),
            );
            if !self.session.suggested.is_empty() || !self.summary.is_empty() {
                edit = edit.child(
                    self.control(A::SuggestTitle, t("Suggest another title"), false, true, cx)
                        .child(icon(Glyph::Sparkles, 17., cx)),
                );
            }
            d = d.child(
                column()
                    .bg(c.popover)
                    .p_3()
                    .rounded_xl()
                    .mt_2p5()
                    .gap_1p5()
                    .child(heading(t("Meeting title"), c.muted_foreground))
                    .child(edit)
                    .child(
                        row()
                            .gap_1p5()
                            .child(div().flex_1().child(self.small(t("Meeting saved"))))
                            .child(self.button(A::CancelTitle, t("Cancel"), cx))
                            .child(self.button(A::Rename, t("Save"), cx).primary()),
                    ),
            );
        } else {
            d = d.child(
                row()
                    .gap_2p5()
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
                        self.control(A::EditTitle, t("Rename meeting"), false, true, cx)
                            .child(icon(Glyph::Pencil, 18., cx)),
                    ),
            );
        }
        d = d
            .child(
                row()
                    .gap_1p5()
                    .child(div().flex_1().child(self.small(clock(self.ms()))))
                    .child(
                        self.control(A::CopyMeetingPath, t("Copy meeting path"), false, true, cx)
                            .child(icon(Glyph::Copy, 16., cx))
                            .when(width >= 530., |b| b.child(t("Copy path"))),
                    )
                    .child(
                        self.control(A::Folder, t("Meeting files"), false, true, cx)
                            .child(icon(Glyph::Folder, 16., cx))
                            .child(t("Meeting files")),
                    )
                    .child(
                        self.control(A::Start, t("Resume"), false, self.idle(), cx)
                            .primary()
                            .with_size(gpui_kit::component::Size::Medium)
                            .px_3()
                            .child(
                                icon(Glyph::Play, 15., cx).text_color(c.button_primary_foreground),
                            )
                            .child(t("Resume")),
                    ),
            )
            .children(self.thread_controls(cx))
            .child(self.bill(width, cx).0);
        use gpui_kit::component::tab::{Tab as PageTab, TabBar};
        let pages = [
            (Tab::Brief, tr("Note", "Notatka")),
            (Tab::Details, tr("Details", "Szczegóły")),
            (Tab::Topics, t("Topics")),
            (Tab::Personal, t("My notes")),
            (Tab::Questions, t("Questions")),
            (Tab::Full, t("Transcript")),
            (Tab::History, t("Hint history")),
            (Tab::Quality, t("Quality")),
        ];
        let enabled = self.session.tab != Tab::Quality || self.progress.is_none();
        let mut tabs = TabBar::new("saved-tabs")
            .folder()
            .when(compact, |bar| bar.small())
            .menu(width < 980.)
            .selected_index(
                pages
                    .iter()
                    .position(|(tab, _)| *tab == self.session.tab)
                    .unwrap_or_default(),
            )
            .on_click(cx.listener(move |v, i: &usize, w, cx| v.click(A::Tab(pages[*i].0), w, cx)));
        for (tab, label) in pages {
            let count = match tab {
                Tab::Questions => self.questions.len(),
                Tab::Topics => self.topics.topics.len(),
                _ => 0,
            };
            let name = if count > 0 {
                format!("{label} · {count}")
            } else {
                label.to_owned()
            };
            tabs = tabs.child(
                PageTab::new()
                    .disabled(!enabled)
                    .aria_label(name.clone())
                    .label(name)
                    .child(
                        div()
                            .id(format!("Tab({tab:?})"))
                            .test_support()
                            .absolute()
                            .inset_0(),
                    ),
            );
        }
        d = d.child(tabs);

        match self.session.tab {
            Tab::Personal => {
                let note = self.get("manual", cx);
                let changed = self
                    .session
                    .saved_manual
                    .as_ref()
                    .is_some_and(|s| s != &note);
                let status = if changed {
                    if self.session.manual_save_failed {
                        tr(
                            "Save failed · Retry or discard your draft",
                            "Błąd zapisu · Ponów lub odrzuć zmiany",
                        )
                    } else {
                        tr("Unsaved changes", "Niezapisane zmiany")
                    }
                } else if self.session.manual_export_changed {
                    tr(
                        "Saved locally · Minuta.md was edited separately",
                        "Zapisano lokalnie · Plik Minuta.md edytowano osobno",
                    )
                } else if note.trim().is_empty() {
                    tr("Saves automatically", "Zapis automatyczny")
                } else {
                    tr("Saved", "Zapisano")
                };
                let bar = row()
                    .gap_2()
                    .flex_wrap()
                    .child(heading(t("My notes"), c.primary))
                    .child(div().flex_1())
                    .child(self.small(status))
                    .when(changed, |r| {
                        r.child(self.button(
                            A::RevertPersonal,
                            if self.session.manual_save_failed {
                                tr("Discard draft", "Odrzuć wersję roboczą")
                            } else {
                                tr("Revert", "Przywróć")
                            },
                            cx,
                        ))
                        .child(self.button(A::SavePersonal, t("Save"), cx).primary())
                    });
                d.child(column().id("saved-manual").test_support().flex_1().min_h_0().p_4().gap_2p5().bg(c.popover).rounded_b_xl()
                    .child(bar)
                    .child(Textarea::new(&self.areas["manual"]).aria_label(t("My notes")).readonly(self.busy.is_some()).flex_1().min_h_0())
                    .child(self.small(tr("Included in Minuta.md. Regenerate the meeting note to use these edits in the summary.","Te notatki trafiają do Minuta.md. Aby uwzględnić zmiany w podsumowaniu, wygeneruj notatkę ponownie."))))
            }
            Tab::Full => d.child(self.turns(false, width, cx)),
            Tab::Questions => d.child(self.qa(cx)),
            Tab::Quality | Tab::History => {
                let (id, content) = if self.session.tab == Tab::Quality {
                    ("quality-tab", self.quality(cx))
                } else {
                    ("history-tab", self.hint_history(cx))
                };
                d.child(
                    column()
                        .id(id)
                        .test_support()
                        .flex_1()
                        .p_4()
                        .bg(c.popover)
                        .rounded_xl()
                        .child(
                            column()
                                .id("tab-body")
                                .flex_1()
                                .child(content)
                                .overflow_y_scrollbar(),
                        ),
                )
            }
            Tab::Brief | Tab::Details | Tab::Topics => {
                let panel = column()
                    .id(match self.session.tab {
                        Tab::Topics => "saved-topics",
                        Tab::Details => "saved-details",
                        _ => "brief",
                    })
                    .test_support()
                    .flex_1()
                    .p_4()
                    .bg(c.popover)
                    .rounded_b_xl();
                let mut body = column().id("note-body").flex_1().gap_3p5();
                if self.session.tab == Tab::Topics {
                    return d.child(
                        panel.child(body.child(self.topic_list(cx)).overflow_y_scrollbar()),
                    );
                }
                if self.session.tab == Tab::Details {
                    let manual = self.get("manual", cx);
                    let has_manual = !manual.trim().is_empty();
                    if has_manual {
                        body = body.child(heading(t("My notes"), c.primary)).child(manual);
                    }
                    let (_, more) = store::note_parts(&self.summary);
                    if !more.is_empty() {
                        body = body.child(TextView::markdown(
                            "saved-summary-details",
                            more.replace(store::DETAIL_MARKER, ""),
                        ));
                    } else if !has_manual
                        && !self
                            .questions
                            .iter()
                            .any(|q| q.question_in_note || q.in_note)
                    {
                        body = body.child(self.small(t("No detailed notes for this meeting.")));
                    }
                    body = body.child(self.chosen());
                    if let Ok(report) =
                        serde_json::from_value::<crate::costs::Report>(self.meter["costs"].clone())
                    {
                        body = body.child(TextView::markdown(
                            "saved-costs",
                            report.markdown(crate::i18n::current()),
                        ));
                    }
                    return d.child(panel.child(body.overflow_y_scrollbar()));
                }
                if !self.summary.is_empty() {
                    let (overview, _) = store::note_parts(&self.summary);
                    let (quick, note) = store::note_layers(overview);
                    let quick = quick
                        .strip_prefix("## 30-second overview")
                        .map_or_else(|| quick.to_owned(), |old| format!("## TL;DR{old}"));
                    if !quick.is_empty() {
                        let summary = TextView::markdown("saved-summary", quick);
                        body = if note.is_empty() {
                            body.child(summary)
                        } else {
                            body.child(
                                column()
                                    .id("takeaway")
                                    .test_support()
                                    .flex_shrink_0()
                                    .bg(c.primary.opacity(0.07))
                                    .border_l_2()
                                    .border_color(c.primary)
                                    .rounded_md()
                                    .px_3()
                                    .py_2()
                                    .child(summary),
                            )
                        };
                    }
                    if !note.is_empty() {
                        body = body.child(TextView::markdown("saved-note-body", note.to_owned()));
                    }
                    let mut controls = row().gap_2().flex_wrap();
                    if self.action_count() > 0 {
                        controls = controls.child(self.button(
                            A::ShowTasks,
                            format!("{} · {}", tr("Actions", "Zadania"), self.action_count()),
                            cx,
                        ));
                    }
                    body = body.child(
                        controls
                            .child(self.button(
                                A::ExportOverview,
                                tr("Export note", "Eksportuj notatkę"),
                                cx,
                            ))
                            .child(self.button(
                                A::Folder,
                                tr("Full export · Minuta.md", "Pełny eksport · Minuta.md"),
                                cx,
                            )),
                    );
                }
                if self.session.finishing || self.streams.contains_key("final") {
                    if !self.output("final").is_empty() {
                        body = body.child(self.small(self.output("final").to_owned()));
                    }
                    return d.child(panel.child(body.overflow_y_scrollbar()));
                }
                body = body.child(self.small(if self.transcript.is_empty() {
                    t("No transcript. Find the recording in the meeting files.")
                } else if self.summary.is_empty() && self.has_details(cx) {
                    tr(
                        "No final note. See Details or Topics.",
                        "Brak notatki końcowej. Zobacz Szczegóły lub Tematy.",
                    )
                } else if self.summary.is_empty() {
                    t("No summary. Open the transcript.")
                } else {
                    t("AI summary · Minuta.md")
                }));
                d.child(panel.child(body.overflow_y_scrollbar()))
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{ActiveTheme, Desktop, caption_ms, store};

    #[gpui_kit::test]
    fn lag_color_tracks_backlog_thresholds(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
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
    #[test]
    fn legacy_voice_positions_use_meeting_elapsed_time() {
        let row = store::TranscriptTurn::new(1, "Later");
        assert_eq!(caption_ms(&row, "[63:10] Ada · Later"), Some(3790000));
        assert_eq!(caption_ms(&row, "[01:03:10] Ada · Later"), Some(3790000));
        assert_eq!(caption_ms(&row, "No timestamp"), None);
    }
}
