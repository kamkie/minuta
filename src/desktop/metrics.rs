//! Live gauges: the mirrored energy graph in the recording bar and the
//! METRICS panel with analysis lanes and costs.
use super::view::{clock, column, heading, icon, left_row, row};
use super::*;
use gpui_kit::component::tooltip::Tooltip;

pub(super) const BARS: usize = 92;
/// Newest level last. Channel 0 is the microphone, 1 is computer audio.
pub(super) type Peaks = [[f32; BARS]; 2];

const PAD: f32 = 12.;
const GAP: f32 = 6.;
const HEADER: f32 = 24.;
const LINE: f32 = 22.;
const TILE: f32 = 44.;
const CLOCK: f32 = 60.;
/// Shorter waits are normal batching.
const SETTLED: u64 = 15;

/// One background session and the oldest speech it still owes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Lane {
    pub id: &'static str,
    pub name: &'static str,
    /// Seconds since the oldest waiting caption started. Zero when caught up.
    pub delay: u64,
    /// Waiting captions. None for lanes that only report time.
    pub turns: Option<usize>,
    /// Seconds a lane may wait on its own schedule before it counts as late.
    pub grace: u64,
}

impl Lane {
    fn late(&self) -> u64 {
        self.delay.saturating_sub(self.grace - SETTLED)
    }
    fn worst(lanes: &[Self]) -> Option<Self> {
        // max_by_key keeps the last of equal items. Prefer the main lane.
        lanes
            .iter()
            .rev()
            .max_by_key(|l| (l.late(), l.delay))
            .copied()
    }
    pub fn label(&self) -> String {
        resources::lane_label(self.name, self.delay, self.turns)
    }
    /// Room for the longest usual label, so rows keep their place as lag grows.
    fn width(&self) -> f32 {
        let widest = resources::lane_label(self.name, 754, self.turns.map(|_| 12));
        widest.chars().count() as f32 * 5.2 + 14.
    }
}

#[derive(Default)]
struct Queue {
    turns: usize,
    oldest: Option<u64>,
}
impl Queue {
    fn add(&mut self, start: Option<u64>) {
        self.turns += 1;
        self.oldest = self.oldest.or(start);
    }
    fn delay(&self, now: u64) -> u64 {
        self.oldest.map_or(0, |at| now.saturating_sub(at) / 1000)
    }
}

/// Offset, width and height of each bar. A tight graph drops the oldest levels.
fn bars(peaks: &[f32; BARS], width: f32, height: f32) -> Vec<(f32, f32, f32)> {
    let count = ((width / 3.) as usize).min(BARS);
    let pitch = width / count.max(1) as f32;
    peaks[BARS - count..]
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let thick = (pitch * 0.62).max(1.5);
            let tall = (height * p.clamp(0., 1.) * 0.94).max(1.);
            (i as f32 * pitch, thick, tall)
        })
        .collect()
}

/// A calm wave for the home screen.
fn decoration() -> Peaks {
    std::array::from_fn(|channel| {
        let phase = channel as f32 * 1.9;
        std::array::from_fn(|i| {
            let x = i as f32;
            let env = (x * std::f32::consts::PI / BARS as f32).sin();
            env * (0.12 + 0.88 * (x * 0.133 + 0.7 + phase).sin().powi(4))
                * (0.34 + 0.64 * (x * 1.7 + phase).cos().abs())
        })
    })
}

fn wave(peaks: [f32; BARS], up: bool, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |area, _, w, _| {
            let (width, height) = (f32::from(area.size.width), f32::from(area.size.height));
            for (x, thick, tall) in bars(&peaks, width, height) {
                let top = if up { height - tall } else { 0. };
                let bar = Bounds::new(
                    point(area.left() + px(x), area.top() + px(top)),
                    size(px(thick), px(tall)),
                );
                w.paint_quad(fill(bar, color).corner_radii(px(thick / 2.)));
            }
        },
    )
    .size_full()
}

impl Desktop {
    pub(super) fn sample_levels(&mut self) {
        for i in 0..2 {
            let level = self.level(i);
            self.meter_width[i] = super::meeting::meter_width(level, self.meter_width[i]);
            if level > 0.001 {
                self.last_signal[i] = self.ms();
            }
            self.peaks[i].rotate_left(1);
            self.peaks[i][BARS - 1] = level.sqrt();
        }
    }
    pub(super) fn reset_levels(&mut self) {
        self.peaks = [[0.; BARS]; 2];
        self.meter_width = [0.; 2];
    }

    fn silent(&self, channel: usize) -> bool {
        self.recording
            && !self.paused
            && self.devices.active[channel].is_some()
            && (channel == 0 && self.waiting_for_mic()
                || self.ms().saturating_sub(self.last_signal[channel]) >= 5000)
    }

    /// Microphone up, computer down, around one axis.
    pub(super) fn energy_graph(
        &self,
        height: f32,
        legend: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + Styled + use<> {
        let c = cx.theme().colors;
        let live = self.recording;
        let peaks = if live { self.peaks } else { decoration() };
        let colors = [c.success, c.primary];
        let mut halves = column().flex_1().h_full();
        let mut levels = column().w(px(4.)).h_full().flex_shrink_0();
        let axis = || div().h(px(1.)).w_full().flex_shrink_0().bg(c.border);
        for i in 0..2 {
            if i == 1 {
                halves = halves.child(axis());
                levels = levels.child(axis());
            }
            let off = live && self.devices.active[i].is_none();
            halves = halves.child(
                div()
                    .id(("energy", i))
                    .test_support()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(off, |d| d.opacity(0.35))
                    .child(wave(peaks[i], i == 0, colors[i]))
                    .when(i == 0 && self.silent(0), |d| {
                        d.child(
                            div()
                                .id("mic-silent")
                                .test_support()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .w_full()
                                .h(px(2.))
                                .bg(c.danger.opacity(0.45)),
                        )
                    }),
            );
            levels = levels.child(
                column()
                    .flex_1()
                    .w_full()
                    .bg(c.secondary)
                    .when(i == 0, |d| d.justify_end())
                    .child(
                        div()
                            .w_full()
                            .bg(colors[i])
                            .h(relative(self.meter_width[i])),
                    ),
            );
        }
        row()
            .id("energy-graph")
            .test_support()
            .items_stretch()
            .w_full()
            .min_w_0()
            .h(px(height))
            .overflow_hidden()
            .rounded_lg()
            .border_1()
            .border_color(c.border)
            .bg(c.background.opacity(0.45))
            .px_1p5()
            .gap_1p5()
            .when(live && legend, |d| d.child(self.energy_legend(cx)))
            .when(live && !legend && self.waiting_for_mic(), |d| {
                d.child(
                    self.mic_warning(cx)
                        .self_center()
                        .child(icon(Glyph::Mic, 13., cx).text_color(c.danger)),
                )
            })
            .child(halves)
            .when(live, |d| d.child(levels))
    }

    fn mic_warning(&self, cx: &App) -> impl IntoElement + Styled + ParentElement + use<> {
        let text = t("No microphone signal yet. Check that your microphone is on.");
        div()
            .id("waiting-for-mic")
            .test_support()
            .aria_label(text)
            .flex_shrink_0()
            .text_color(cx.theme().colors.danger)
            .tooltip(move |w, cx| Tooltip::new(text).build(w, cx))
    }

    fn energy_legend(&self, cx: &App) -> Div {
        let c = cx.theme().colors;
        // One width for both states keeps the bars still when a voice pauses.
        let mut d = column()
            .w(px(if self.prefs.polish { 92. } else { 102. }))
            .h_full()
            .flex_shrink_0()
            .text_size(px(10.5))
            .line_height(px(13.));
        let rows = [
            (
                tr("↑ Mic", "↑ Mik"),
                tr("↑ Mic · No signal", "↑ Mik · brak"),
                c.success,
                c.danger,
            ),
            (
                tr("↓ Remote", "↓ Rozmówca"),
                tr("↓ Remote · No signal", "↓ Rozmówca · brak"),
                c.primary,
                c.muted_foreground,
            ),
        ];
        for (i, (name, quiet, color, warning)) in rows.into_iter().enumerate() {
            let slot = row().flex_1().min_h_0();
            if self.devices.active[i].is_none() {
                d = d.child(slot);
                continue;
            }
            let silent = self.silent(i);
            let label = if silent { quiet } else { name };
            let text = div()
                .truncate()
                .text_color(if silent { warning } else { color })
                .child(label);
            d = d.child(if i == 0 && self.waiting_for_mic() {
                slot.child(self.mic_warning(cx).child(text))
            } else {
                slot.child(
                    text.id(("energy-label", i))
                        .test_support()
                        .aria_label(label),
                )
            });
        }
        d
    }

    /// Every session that follows the conversation, main lane first.
    pub(super) fn lanes(&self, cx: &App) -> Vec<Lane> {
        if !self.recording {
            return vec![];
        }
        let drafts = &self.session.drafts;
        let astra = drafts.listener.is_some();
        let analysis = self.analysis_enabled();
        let board = analysis && (self.prefs.auto_notes || self.prefs.automatic || astra);
        let notes = board && self.prefs.auto_notes && !astra;
        let draft = !astra && self.live_drafts(cx) && !drafts.unavailable();
        let editor = analysis && self.audio_lane();
        let [mut main, mut noted, mut drafted, mut heard] = [(); 4].map(|_| Queue::default());
        let mut now = self.ms();
        for (row, line) in self.turns.iter().zip(self.lines.iter()) {
            if row.hidden() || row.private_audio || live::muted_line(line) {
                continue;
            }
            if let Some(span) = row.span {
                now = now.max(span.end);
            }
            let start = super::meeting::caption_ms(row, line);
            let skipped = drafts
                .delta
                .as_ref()
                .is_some_and(|d| d.skipped.contains(&row.turn_id));
            for (queue, waiting) in [
                (
                    &mut main,
                    board && !skipped && !drafts.covered.contains(&row.turn_id),
                ),
                (&mut noted, notes && !drafts.noted.contains(&row.turn_id)),
                (
                    &mut drafted,
                    draft && !drafts.drafted.contains(&row.turn_id),
                ),
                (&mut heard, editor && self.audio_pending(row)),
            ] {
                if waiting {
                    queue.add(start);
                }
            }
        }
        let text = |id, name, queue: &Queue, grace| {
            let delay = queue.delay(now);
            // Rapid speech can queue up before the first caption is old.
            let settled = delay < SETTLED && queue.turns < 8;
            Lane {
                id,
                name,
                delay: if settled { 0 } else { delay },
                turns: Some(if settled { 0 } else { queue.turns }),
                grace,
            }
        };
        let audio = |id, name, start: Option<u64>, grace| {
            let delay = start.map_or(0, |at| now.saturating_sub(at) / 1000);
            Lane {
                id,
                name,
                delay: if delay < SETTLED { 0 } else { delay },
                turns: None,
                grace,
            }
        };
        let mut lanes = vec![];
        if board {
            let name = if self.agent().is_some() {
                "Agent"
            } else if astra {
                "Astra Live"
            } else {
                t("Topics")
            };
            lanes.push(text("analysis-lag", name, &main, SETTLED));
        }
        if notes {
            let name = tr("Notes", "Notatki");
            lanes.push(text("notes-lag", name, &noted, SETTLED));
        }
        if draft {
            // Drafts run every four minutes and leave out the last 30 seconds.
            let name = tr("Draft", "Szkic");
            lanes.push(text("draft-lag", name, &drafted, 285));
        }
        if editor {
            lanes.push(audio("audio-lag", "Audio", heard.oldest, SETTLED));
        } else if let Some(lane) = self.meter["audio_lane"].as_object() {
            // A pass every 20 seconds reads speech settled for six.
            let start = lane.get("from").and_then(Value::as_u64);
            lanes.push(audio("audio-lag", "Audio", start, 30));
        }
        if analysis
            && self.auto_audio_repair()
            && self.get("speech", cx).starts_with("gpt-")
            && !self.prefs.account.is_empty()
        {
            let name = tr("Repair", "Naprawa");
            lanes.push(audio(
                "repair-lag",
                name,
                self.session.verification_from,
                SETTLED,
            ));
        }
        lanes
    }

    pub(super) fn lag_color(delay: u64, pending: Option<usize>, cx: &App) -> Hsla {
        let c = cx.theme().colors;
        match pending {
            Some(0) => c.success,
            _ if delay >= 60 => c.danger,
            _ if delay >= 30 => c.warning,
            _ => c.muted_foreground,
        }
    }

    fn lane_pill(&self, lane: Lane, cx: &App) -> impl IntoElement + Styled + use<> {
        let behind = lane.delay > 0 || lane.turns.is_some_and(|n| n > 0);
        let turns = if behind { lane.turns } else { Some(0) };
        let color = Self::lag_color(lane.late(), turns, cx);
        let label = lane.label();
        let tip = format!(
            "{} · {}",
            lane.name,
            resources::lag_label(lane.delay, turns)
        );
        div()
            .id(lane.id)
            .test_support()
            .aria_label(label.clone())
            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
            .max_w(relative(1.))
            .min_w_0()
            .truncate()
            .h(px(20.))
            .px_1p5()
            .rounded_md()
            .bg(color.opacity(0.13))
            .text_color(color)
            .text_size(px(11.))
            .line_height(px(20.))
            .child(label)
    }

    /// What Astra does now, without the time of its last update.
    fn astra_state(&self, cx: &App) -> (String, Hsla) {
        let c = cx.theme().colors;
        if let Some(activity) = self.agent_activity() {
            (activity, c.primary)
        } else if let Some(reply) = self.streams.get("memory") {
            let elapsed = reply.started.elapsed().as_secs();
            let updating = tr("Updating note", "Aktualizuję notatkę");
            (format!("{updating} · {elapsed} s"), c.primary)
        } else if self.session.failed.contains(&"memory") {
            (tr("Update failed", "Błąd aktualizacji").into(), c.danger)
        } else if self.session.retry_analysis_at.is_some() {
            (tr("Retrying", "Ponawiam").into(), c.warning)
        } else if self.paused {
            (t("Paused").into(), c.muted_foreground)
        } else if self.session.note_due.is_some()
            || (self.last_analysis != self.transcript && self.has_meeting_speech())
        {
            let pending = tr("Update pending", "Oczekuję na aktualizację");
            (pending.into(), c.warning)
        } else if self.session.drafts.ready.is_none()
            && self.transcript != self.session.initial_text
            && self.has_meeting_speech()
        {
            let stale = tr("Draft needs refresh", "Szkic wymaga odświeżenia");
            (stale.into(), c.warning)
        } else {
            (tr("Listening", "Słucham").into(), c.success)
        }
    }

    fn astra_line(&self, cx: &Context<Self>) -> Div {
        let name = if self.agent().is_some() {
            "Astra Agent"
        } else {
            "Astra Live"
        };
        let (state, color) = self.astra_state(cx);
        let shown = format!("{name} · {state}");
        let label = if let Some(ms) = self.session.drafts.updated_ms {
            let updated = tr("Last update", "Ostatnia aktualizacja");
            format!("{shown} · {updated} {}", clock(ms))
        } else {
            shown.clone()
        };
        row()
            .h(px(LINE))
            .flex_shrink_0()
            .gap_1p5()
            .child(
                row()
                    .id("astra-live-progress")
                    .test_support()
                    .aria_label(label)
                    .flex_1()
                    .min_w_0()
                    .gap_1p5()
                    .child(div().flex_none().size(px(7.)).rounded_full().bg(color))
                    .child(div().min_w_0().truncate().text_xs().child(shown)),
            )
            .children(self.agent_stop(cx))
    }

    /// Skip or stop the running agent turn. Shown in one place at a time.
    pub(super) fn agent_stop(&self, cx: &Context<Self>) -> Option<Button> {
        let agent = self.agent().filter(|a| a.running())?;
        let (action, label, short) = if agent.answering() {
            (A::StopAnswer, t("Stop answer"), t("Stop answer"))
        } else {
            (A::SkipTurn, t("Skip this update"), t("Skip"))
        };
        Some(
            self.control(action, label, false, true, cx)
                .h(px(LINE))
                .px_1p5()
                .text_xs()
                .flex_shrink_0()
                .child(short),
        )
    }

    /// The agent control for a pane header while the panel is hidden.
    pub(super) fn header_stop(&self, cx: &Context<Self>) -> Option<Button> {
        (self.recording && !self.prefs.metrics)
            .then(|| self.agent_stop(cx))
            .flatten()
    }

    /// The panel and its exact height, so the panes below can share the rest.
    pub(super) fn metrics_panel(
        &self,
        width: f32,
        cx: &Context<Self>,
    ) -> Option<(impl IntoElement + use<>, f32)> {
        if !self.prefs.metrics {
            return None;
        }
        let c = cx.theme().colors;
        let inner = (width - 2. * PAD).max(1.);
        let lanes = self.lanes(cx);
        let open = !self.ui.metrics_collapsed;
        let title = format!("{} {}", if open { "▾" } else { "▸" }, t("Metrics"));
        let mut name = left_row().gap_2().child(
            heading(title.clone(), c.muted_foreground)
                .id("metrics-title")
                .test_support()
                .aria_label(title.to_uppercase()),
        );
        if !open {
            let summary = super::billing::summary(&self.meter["costs"]);
            name = name.child(
                div()
                    .id("metrics-summary")
                    .test_support()
                    .aria_label(summary.clone())
                    .min_w_0()
                    .truncate()
                    .font_family("Consolas")
                    .text_size(px(12.))
                    .child(summary),
            );
        }
        let mut header = row().h(px(HEADER)).flex_shrink_0().gap_1p5().child(
            self.control(A::FoldMetrics, t("Metrics"), false, true, cx)
                .toggled(open)
                .flex_1()
                .min_w_0()
                .h(px(HEADER))
                .px_0()
                .child(name),
        );
        let mut height = 16. + HEADER;
        let mut d = column().px(px(PAD)).py_2().gap(px(GAP)).bg(c.popover);
        if open {
            let shown = self.ui.visible(Page::Costs) && self.ui.bill;
            let details = t("Costs and response times");
            header = header.child(
                self.control_in("metrics/", A::Bill, details, shown, true, cx)
                    .h(px(LINE))
                    .px_1p5()
                    .text_xs()
                    .flex_shrink_0()
                    .child(t("Details"))
                    .child(icon(Glyph::ChevronDown, 13., cx)),
            );
            d = d.child(header);
            if self.session.drafts.listener.is_some() && self.analysis_enabled() {
                d = d.child(self.astra_line(cx));
                height += GAP + LINE;
            }
            if !lanes.is_empty() {
                let (pills, tall) = self.lane_rows(&lanes, inner, cx);
                d = d.child(pills);
                height += GAP + tall;
            }
            let (grid, tall) = self.kpi_grid(inner, cx);
            d = d.child(grid);
            height += GAP + tall;
        } else {
            header = header
                .children(Lane::worst(&lanes).map(|l| self.lane_pill(l, cx).flex_shrink_0()))
                .children(self.agent_stop(cx));
            d = d.child(header);
        }
        let panel = d
            .id("metrics-panel")
            .test_support()
            .h(px(height))
            .w_full()
            .flex_shrink_0()
            .overflow_hidden();
        Some((panel, height))
    }

    // Rows are planned instead of wrapped, so the height is known up front.
    fn lane_rows(&self, lanes: &[Lane], width: f32, cx: &App) -> (Div, f32) {
        let updated = self
            .session
            .drafts
            .updated_ms
            .filter(|_| self.session.drafts.listener.is_some());
        let mut rows: Vec<Vec<Lane>> = vec![vec![]];
        // The clock keeps its slot before the first update.
        let mut free = if self.session.drafts.listener.is_some() {
            width - CLOCK
        } else {
            width
        };
        for lane in lanes {
            let need = lane.width() + GAP;
            if need > free + GAP && !rows.last().is_some_and(Vec::is_empty) {
                rows.push(vec![]);
                free = width;
            }
            free -= need;
            rows.last_mut().unwrap().push(*lane);
        }
        let count = rows.len() as f32;
        let mut d = column().flex_shrink_0().gap(px(4.));
        for (i, lanes) in rows.into_iter().enumerate() {
            let mut line = row().h(px(20.)).flex_shrink_0().gap(px(GAP));
            for lane in lanes {
                line = line.child(self.lane_pill(lane, cx));
            }
            if let Some(ms) = updated.filter(|_| i == 0) {
                let tip = format!(
                    "{} {}",
                    tr("Last update", "Ostatnia aktualizacja"),
                    clock(ms)
                );
                line = line.child(div().flex_1()).child(
                    div()
                        .id("last-update")
                        .test_support()
                        .aria_label(tip.clone())
                        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                        .flex_shrink_0()
                        .font_family("Consolas")
                        .text_size(px(11.))
                        .text_color(cx.theme().colors.muted_foreground)
                        .child(clock(ms)),
                );
            }
            d = d.child(line);
        }
        (d, count * 24. - 4.)
    }

    fn kpi_grid(&self, width: f32, cx: &Context<Self>) -> (Button, f32) {
        let c = cx.theme().colors;
        let data = &self.meter["costs"];
        let metrics = super::billing::meeting_metrics(data, self.ms());
        let hit = super::billing::cache_share(data);
        // Only the available space chooses the layout, never the values.
        let columns = if width >= 516. { 4 } else { 2 };
        let rows = metrics.len() / columns;
        let height = rows as f32 * (TILE + GAP) - GAP;
        let mut grid = column().w_full().gap(px(GAP));
        for (r, group) in metrics.chunks(columns).enumerate() {
            let mut line = row().w_full().gap(px(GAP));
            for (j, (name, value)) in group.iter().enumerate() {
                let i = r * columns + j;
                line = line.child(
                    column()
                        .id(("bill-metric", i))
                        .test_support()
                        .flex_1()
                        .h(px(TILE))
                        .px_1p5()
                        .py(px(4.))
                        .rounded_md()
                        .bg(c.secondary.opacity(0.55))
                        .child(
                            div()
                                .text_size(px(11.))
                                .line_height(px(14.))
                                .truncate()
                                .font_weight(FontWeight::NORMAL)
                                .text_color(c.muted_foreground)
                                .child(*name),
                        )
                        .child(
                            div()
                                .id(("bill-value", i))
                                .test_support()
                                .aria_label(value.clone())
                                .w_full()
                                .truncate()
                                .font_family("Consolas")
                                .text_size(px(13.))
                                .line_height(px(18.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c.foreground)
                                .child(value.clone()),
                        )
                        .when_some(hit.filter(|_| i == 2), |d, share| {
                            d.child(
                                div()
                                    .id("cache-bar")
                                    .test_support()
                                    .w_full()
                                    .h(px(3.))
                                    .rounded_full()
                                    .bg(c.secondary)
                                    .child(
                                        div()
                                            .id("cache-fill")
                                            .test_support()
                                            .h_full()
                                            .rounded_full()
                                            .bg(c.success)
                                            .w(relative(share)),
                                    ),
                            )
                        }),
                );
            }
            grid = grid.child(line);
        }
        let details = t("Costs and response times");
        let shown = self.ui.visible(Page::Costs) && self.ui.bill;
        let button = self
            .control(A::Bill, details, false, true, cx)
            .toggled(shown)
            .w_full()
            .h(px(height))
            .p_0()
            .child(grid);
        (button, height)
    }

    /// A missing or replaced device. Mere silence is shown in the graph.
    pub(super) fn audio_warning(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let message = self.audio_status()?;
        let tip = message.clone();
        Some(
            div()
                .id("audio-warning")
                .test_support()
                .aria_label(message.clone())
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .mt_1()
                .px_2()
                .h(px(18.))
                .line_height(px(18.))
                .text_xs()
                .truncate()
                .text_color(cx.theme().colors.warning)
                .child(message),
        )
    }
}

#[cfg(test)]
mod tests;
