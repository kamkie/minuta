//! Live gauges: the mirrored energy graph in the recording bar and the
//! METRICS panel with analysis lanes and costs.
use super::view::{clock, column, disclosure, heading, icon, left_row, row};
use super::*;
use gpui_kit::component::tooltip::Tooltip;

pub(super) const SAMPLES: usize = 92;
/// Newest level last. Channel 0 is the microphone, 1 is computer audio.
pub(super) type Peaks = [[f32; SAMPLES]; 2];

const PAD: f32 = 12.;
const GAP: f32 = 6.;
const HEADER: f32 = 24.;
const LINE: f32 = 22.;
const TILE: f32 = 44.;
const CLOCK: f32 = 60.;
/// Shorter waits are normal batching.
const SETTLED: u64 = 15;

pub(super) enum TileLocation {
    Live(f32),
    Details,
}

/// One background session and the oldest speech it still owes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Lane {
    /// Physical index of the first pending caption, before KPI grace periods.
    pub frontier: Option<(usize, u64, Option<usize>)>,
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
        lanes.iter().rev().max_by_key(|l| l.delay).copied()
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
    first: Option<usize>,
    turns: usize,
    oldest: Option<u64>,
}
impl Queue {
    fn add(&mut self, index: usize, start: Option<u64>) {
        self.first.get_or_insert(index);
        self.turns += 1;
        self.oldest = self.oldest.or(start);
    }
    fn delay(&self, now: u64) -> u64 {
        self.oldest.map_or(0, |at| now.saturating_sub(at) / 1000)
    }
}

/// Keep the newest samples on a narrow deck, with the latest at the right edge.
fn wave_points(peaks: &[f32; SAMPLES], area: Bounds<Pixels>, up: bool) -> Vec<Point<Pixels>> {
    if area.size.width <= px(0.) || area.size.height <= px(0.) {
        return Vec::new();
    }
    let count = ((f32::from(area.size.width) / 3.) as usize).clamp(2, SAMPLES);
    let samples = &peaks[SAMPLES - count..];
    if samples.iter().all(|p| *p < 0.005) {
        return Vec::new();
    }
    samples
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let x = area.left() + area.size.width * (i as f32 / (count - 1) as f32);
            let amplitude = area.size.height * p.clamp(0., 1.);
            point(
                x,
                if up {
                    area.bottom() - amplitude
                } else {
                    area.top() + amplitude
                },
            )
        })
        .collect()
}

/// Only the available space chooses the layout, never the values.
const FOUR_TILES: f32 = 516.;
fn kpi_columns(width: f32) -> usize {
    if width >= FOUR_TILES { 4 } else { 2 }
}
fn kpi_height(width: f32) -> f32 {
    (4 / kpi_columns(width)) as f32 * (TILE + GAP) - GAP
}

/// A calm wave for the home screen.
fn decoration() -> Peaks {
    std::array::from_fn(|channel| {
        let phase = channel as f32 * 1.9;
        std::array::from_fn(|i| {
            let x = i as f32;
            let env = (x * std::f32::consts::PI / SAMPLES as f32).sin();
            env * (0.12 + 0.88 * (x * 0.133 + 0.7 + phase).sin().powi(4))
                * (0.34 + 0.64 * (x * 1.7 + phase).cos().abs())
        })
    })
}

fn wave_paths(
    peaks: &[f32; SAMPLES],
    area: Bounds<Pixels>,
    up: bool,
    color: Hsla,
) -> Option<[(gpui_kit::Path, Hsla); 2]> {
    let points = wave_points(peaks, area, up);
    let first = *points.first()?;
    let last = *points.last()?;
    let axis = if up { area.bottom() } else { area.top() };
    let mut fill = PathBuilder::fill();
    let mut stroke = PathBuilder::stroke(px(1.5));
    // Adjacent quadratics meet with the same tangent. Their control points
    // are the bounded samples, so even a sudden peak stays in its own half.
    for path in [&mut fill, &mut stroke] {
        path.move_to(first);
        for pair in points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            path.curve_to(point((a.x + b.x) * 0.5, (a.y + b.y) * 0.5), a);
        }
        path.curve_to(last, last);
    }
    fill.line_to(point(last.x, axis));
    fill.line_to(point(first.x, axis));
    fill.close();
    Some([
        (fill.build().ok()?, color.opacity(0.3)),
        (stroke.build().ok()?, color),
    ])
}

fn wave(peaks: [f32; SAMPLES], up: bool, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |area, _, w, _| {
            if let Some(paths) = wave_paths(&peaks, area, up, color) {
                for (path, ink) in paths {
                    w.paint_path(path, ink);
                }
            }
        },
    )
    .size_full()
}

/// Room the recording bar leaves for the gauges, measured with the window.
#[derive(Clone, Copy, Default)]
struct Room {
    clock: Option<Bounds<Pixels>>,
    graph: Option<Bounds<Pixels>>,
    narrow: bool,
    /// The window draws the gauges in place.
    inline: bool,
}

#[derive(Clone, Default)]
pub(super) struct Slots(std::rc::Rc<std::cell::Cell<Room>>);

impl Slots {
    pub fn clear(&self, inline: bool) {
        self.0.set(Room {
            inline,
            ..Default::default()
        });
    }
    /// Whether a new level has to draw the whole window.
    pub fn inline(&self) -> bool {
        self.0.get().inline
    }
    fn measure(&self, set: impl Fn(&mut Room, Bounds<Pixels>) + 'static) -> impl IntoElement {
        let slots = self.0.clone();
        canvas(
            move |area, _, _| {
                let mut room = slots.get();
                set(&mut room, area);
                slots.set(room);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

/// The clock and the energy graph of a running recording. They refresh eight
/// times a second on their own, over the space the window left for them.
pub(super) struct Gauges {
    desktop: WeakEntity<Desktop>,
    slots: Slots,
    #[cfg(test)]
    drawn: usize,
}

impl Gauges {
    pub fn new(slots: &Slots, cx: &mut Context<Desktop>) -> Entity<Self> {
        let (desktop, slots) = (cx.entity().downgrade(), slots.clone());
        cx.new(|_| Self {
            desktop,
            slots,
            #[cfg(test)]
            drawn: 0,
        })
    }
}

impl Render for Gauges {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.drawn += 1;
        }
        let (desktop, slots) = (self.desktop.clone(), self.slots.0.clone());
        canvas(
            // The window comes first, so its bar has been measured by now or
            // is where it was in the last frame.
            move |_, w, cx| {
                let room = slots.get();
                let Some(desktop) = desktop.upgrade().filter(|_| !room.inline) else {
                    return vec![];
                };
                let v = desktop.read(cx);
                let clock = room
                    .clock
                    .map(|area| (area, v.clock_face(room.narrow).into_any_element()));
                let graph = room.graph.map(|area| {
                    let height = f32::from(area.size.height);
                    let graph = v.energy_graph(height, room.narrow, cx);
                    (area, graph.into_any_element())
                });
                let ink = cx.theme().colors.foreground;
                clock
                    .into_iter()
                    .chain(graph)
                    .map(|(area, gauge)| {
                        let mut gauge = div()
                            .size_full()
                            .text_color(ink)
                            .text_sm()
                            .font_family("Segoe UI")
                            .child(gauge)
                            .into_any_element();
                        gauge.layout_as_root(area.size.into(), w, cx);
                        gauge.prepaint_at(area.origin, w, cx);
                        gauge
                    })
                    .collect()
            },
            |_, gauges, w, cx| {
                for mut gauge in gauges {
                    gauge.paint(w, cx);
                }
            },
        )
        .absolute()
        .inset_0()
    }
}

impl Desktop {
    pub(super) fn clock_face(&self, narrow: bool) -> Div {
        Self::clock_text(narrow, clock(self.ms()))
    }
    fn clock_text(narrow: bool, text: String) -> Div {
        div()
            .text_size(px(if narrow { 17. } else { 22. }))
            .font_family("Consolas")
            .font_weight(FontWeight::MEDIUM)
            .child(text)
    }
    /// The clock of a recording, or the space for it.
    pub(super) fn live_clock(&self, narrow: bool) -> Div {
        if self.slots.inline() {
            return self.clock_face(narrow);
        }
        // Every digit has the same width.
        div()
            .relative()
            .flex_shrink_0()
            .child(Self::clock_text(narrow, clock(0)).invisible())
            .child(self.slots.measure(move |room, area| {
                room.clock = Some(area);
                room.narrow = narrow;
            }))
    }
    /// The graph of a recording, or the space for it.
    pub(super) fn live_graph(&self, height: f32, narrow: bool, cx: &App) -> AnyElement {
        if self.slots.inline() {
            let graph = self.energy_graph(height, narrow, cx);
            return graph.flex_1().into_any_element();
        }
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(height))
            .child(self.slots.measure(move |room, area| {
                room.graph = Some(area);
                room.narrow = narrow;
            }))
            .into_any_element()
    }
    pub(super) fn sample_levels(&mut self) {
        for i in 0..2 {
            let level = self.level(i);
            self.meter_width[i] = super::meeting::meter_width(level, self.meter_width[i]);
            if level > 0.001 {
                self.last_signal[i] = self.ms();
            }
            self.peaks[i].rotate_left(1);
            self.peaks[i][SAMPLES - 1] = if level <= 0.001 {
                0.
            } else {
                super::meeting::meter_width(level, 0.)
            };
        }
    }
    pub(super) fn reset_levels(&mut self) {
        self.peaks = [[0.; SAMPLES]; 2];
        self.meter_width = [0.; 2];
    }

    /// A new device starts with an empty graph. Tells if any route changed.
    pub(super) fn routes_changed(&mut self, active: [Option<String>; 2]) -> bool {
        let mut changed = false;
        for (i, key) in active.iter().enumerate() {
            if *key != self.devices.active[i] {
                changed = true;
                self.peaks[i] = [0.; SAMPLES];
                self.meter_width[i] = 0.;
                self.last_signal[i] = self.ms();
            }
        }
        self.devices.active = active;
        changed
    }

    fn silent(&self, channel: usize) -> bool {
        self.recording
            && !self.paused
            && self.devices.active[channel].is_some()
            && (channel == 0 && self.waiting_for_mic()
                || self.ms().saturating_sub(self.last_signal[channel]) >= 5000)
    }

    /// Microphone up, computer down, in the colors of their transcript names.
    pub(super) fn energy_graph(
        &self,
        height: f32,
        narrow: bool,
        cx: &App,
    ) -> impl IntoElement + Styled + use<> {
        let c = cx.theme().colors;
        let live = self.recording;
        let peaks = if live { self.peaks } else { decoration() };
        let mut halves = column().flex_1().min_w_0().h_full();
        let mut levels = column().w(px(4.)).h_full().flex_shrink_0();
        let axis = || div().h(px(1.)).w_full().flex_shrink_0().bg(c.border);
        for i in 0..2 {
            if i == 1 {
                halves = halves.child(axis());
                levels = levels.child(axis());
            }
            let color = super::meeting::voice_color(i == 0, cx);
            let off = live && self.devices.active[i].is_none();
            halves = halves.child(
                div()
                    .id(("energy", i))
                    .test_support()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .when(off, |d| d.opacity(0.35))
                    .child(wave(peaks[i], i == 0, color))
                    .when(self.silent(i), |d| {
                        d.when(i == 0, |d| {
                            d.child(
                                div()
                                    .id("mic-silent")
                                    .test_support()
                                    .absolute()
                                    .bottom(px(2.))
                                    .left_0()
                                    .w_full()
                                    .h(px(1.))
                                    .bg(c.danger.opacity(0.3)),
                            )
                        })
                        .child(self.silence(i, narrow, cx))
                    }),
            );
            levels = levels.child(
                column()
                    .flex_1()
                    .w_full()
                    .bg(c.secondary)
                    .when(i == 0, |d| d.justify_end())
                    .child(div().w_full().bg(color).h(relative(self.meter_width[i]))),
            );
        }
        let tip = tr(
            "Top: Microphone (Me) · Bottom: Computer (Remote)",
            "Góra: mikrofon (Ja) · Dół: komputer (Rozmówcy)",
        );
        row()
            .id("energy-graph")
            .test_support()
            .aria_label(tip)
            .items_stretch()
            .w_full()
            .min_w_0()
            .h(px(height))
            .overflow_hidden()
            .gap(px(10.))
            .child(halves)
            .when(live, |d| {
                d.tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                    .child(levels)
            })
    }

    /// Five silent seconds leave the newest end of this half empty, so the
    /// notice sits there and never moves the bars.
    fn silence(&self, channel: usize, narrow: bool, cx: &App) -> impl IntoElement + use<> {
        let c = cx.theme().colors;
        let (label, color, glyph) = if channel == 0 {
            let label = tr("Mic · No signal", "Mik · brak");
            (label, c.danger, Glyph::MicOff)
        } else {
            let label = tr("Remote · No signal", "Rozmówcy · brak");
            (label, c.muted_foreground, Glyph::VolumeX)
        };
        let waiting = channel == 0 && self.waiting_for_mic();
        let help = if waiting {
            t("No microphone signal yet. Check that your microphone is on.")
        } else {
            label
        };
        let notice = if waiting {
            div().id("waiting-for-mic")
        } else {
            div().id(("no-signal", channel))
        };
        row()
            .absolute()
            .inset_0()
            .justify_end()
            // Clear of the silent baseline.
            .when(channel == 0, |d| d.pb(px(3.)))
            .child(
                notice
                    .test_support()
                    .aria_label(help)
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .line_height(px(13.))
                    .text_color(color)
                    .tooltip(move |w, cx| Tooltip::new(help).build(w, cx))
                    .map(|d| {
                        if narrow {
                            d.child(icon(glyph, 13., cx).text_color(color))
                        } else {
                            d.child(label)
                        }
                    }),
            )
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
        for (i, (row, line)) in self.turns.iter().zip(self.lines.iter()).enumerate() {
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
                    queue.add(i, start);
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
                // A just-arrived caption has no measurable lag yet. In a short
                // pane even two "0s behind" rows can displace the speaker menu.
                frontier: queue
                    .first
                    .filter(|_| delay > 0)
                    .map(|i| (i, delay, Some(queue.turns))),
                delay: if settled { 0 } else { delay },
                turns: Some(if settled { 0 } else { queue.turns }),
                grace,
            }
        };
        let audio = |id, name, start: Option<u64>, grace| {
            let delay = start.map_or(0, |at| now.saturating_sub(at) / 1000);
            let first = if editor && id == "audio-lag" {
                heard.first
            } else {
                start.and_then(|from| {
                    self.turns.iter().zip(self.lines.iter()).position(|(r, l)| {
                        !r.hidden()
                            && !r.private_audio
                            && !live::muted_line(l)
                            && r.span.map_or_else(
                                || super::meeting::caption_ms(r, l).is_some_and(|at| at >= from),
                                |s| s.end > from,
                            )
                    })
                })
            };
            Lane {
                id,
                name,
                frontier: first.filter(|_| delay > 0).map(|i| (i, delay, None)),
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
            // A batch collects up to 30 seconds of recording.
            lanes.push(audio("audio-lag", "Audio", heard.oldest, 45));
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

    pub(super) fn refresh_lanes(&mut self, cx: &App) {
        let lanes = self.lanes(cx);
        let slots = |lanes: &[Lane]| {
            lanes
                .iter()
                .filter_map(|l| l.frontier.map(|f| f.0))
                .collect::<Vec<_>>()
        };
        let old = slots(&self.session.lanes);
        let new = slots(&lanes);
        if old != new {
            for i in old.into_iter().chain(new).filter(|i| *i < self.lines.len()) {
                self.list.remeasure_items(i..i + 1);
            }
        }
        self.session.lanes = lanes;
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
        } else if !self.paused && self.agent().is_some_and(crate::quality::Agent::delayed) {
            (
                tr("Live updates delayed", "Opóźnione aktualizacje na żywo").into(),
                c.warning,
            )
        } else if self.session.retry_analysis_at.is_some() {
            (tr("Retrying", "Ponawiam").into(), c.warning)
        } else if self.paused {
            (t("Paused").into(), c.muted_foreground)
        } else if self.session.note_due.is_some()
            || self
                .session
                .drafts
                .delta
                .as_ref()
                .is_some_and(|delta| delta.review_at.is_some())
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
    /// An open panel gives up its tiles, then its labels, to fit into `room`.
    pub(super) fn metrics_panel(
        &self,
        width: f32,
        room: f32,
        cx: &Context<Self>,
    ) -> Option<(impl IntoElement + use<>, f32)> {
        if !self.prefs.metrics {
            return None;
        }
        let c = cx.theme().colors;
        let inner = (width - 2. * PAD).max(1.);
        let lanes = self.session.lanes.as_slice();
        let astra = self.session.drafts.listener.is_some() && self.analysis_enabled();
        let base = 16. + HEADER;
        let pills = (!lanes.is_empty()).then(|| self.lane_rows(lanes, inner, cx));
        let short = base + pills.as_ref().map_or(0., |(_, tall)| GAP + tall);
        let line = if astra { GAP + LINE } else { 0. };
        let full = short + line + GAP + kpi_height(inner);
        let open = !self.ui.metrics_collapsed && short <= room;
        let tiles = open && full <= room;
        let title = t("Metrics");
        let mut name = left_row().gap_1().child(disclosure(open, cx)).child(
            heading(title, c.muted_foreground)
                .id("metrics-title")
                .test_support()
                .aria_label(title.to_uppercase()),
        );
        if !tiles {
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
            self.control(A::FoldMetrics, title, false, true, cx)
                .toggled(open)
                .aria_expanded(open)
                .flex_1()
                .min_w_0()
                .h(px(HEADER))
                .px_0()
                .child(name),
        );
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
            if !tiles {
                header = header.children(self.agent_stop(cx));
            }
            d = d.child(header);
            if tiles && astra {
                d = d.child(self.astra_line(cx));
            }
            d = d.children(pills.map(|(pills, _)| pills));
            if tiles {
                d = d.child(self.kpi_grid(inner, cx));
            }
        } else {
            header = header
                .children(Lane::worst(lanes).map(|l| self.lane_pill(l, cx).flex_shrink_0()))
                .children(self.agent_stop(cx));
            d = d.child(header);
        }
        let height = if tiles {
            full
        } else if open {
            short
        } else {
            base
        };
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

    pub(super) fn cost_tiles(
        &self,
        location: TileLocation,
        metrics: [(&'static str, String); 4],
        cx: &App,
    ) -> Div {
        let (columns, metric, number, bar, fill) = match location {
            TileLocation::Live(width) => (
                kpi_columns(width),
                "bill-metric",
                "bill-value",
                "cache-bar",
                "cache-fill",
            ),
            TileLocation::Details => (
                2,
                "cost-metric",
                "cost-value",
                "cost-cache-bar",
                "cost-cache-fill",
            ),
        };
        let c = cx.theme().colors;
        let hit = super::billing::cache_share(&self.meter["costs"]);
        // The dock can be dragged independently of its initial width. Wrap whole
        // pairs there, while the live panel needs a known height before layout.
        let docked = matches!(location, TileLocation::Details);
        let mut grid = if docked { row().flex_wrap() } else { column() }
            .w_full()
            .flex_shrink_0()
            .gap(px(GAP));
        for (r, group) in metrics.chunks(columns).enumerate() {
            let mut line = row().min_w_0().gap(px(GAP)).map(|d| {
                if docked {
                    d.flex_grow_1()
                        .flex_basis(px((FOUR_TILES - GAP) / 2.))
                        .items_stretch()
                } else {
                    d.w_full()
                }
            });
            for (j, (name, value)) in group.iter().enumerate() {
                let i = r * columns + j;
                line = line.child(
                    column()
                        .id((metric, i))
                        .test_support()
                        .aria_label(format!("{name} · {value}"))
                        .flex_1()
                        .min_h(px(TILE))
                        .when(!docked, |d| d.h(px(TILE)))
                        .px_1p5()
                        .py(px(4.))
                        .rounded_md()
                        .bg(c.secondary.opacity(0.55))
                        .child(
                            div()
                                .text_size(px(11.))
                                .line_height(px(14.))
                                .when(!docked, |d| d.truncate())
                                .font_weight(FontWeight::NORMAL)
                                .text_color(c.muted_foreground)
                                .child(*name),
                        )
                        .child(
                            div()
                                .id((number, i))
                                .test_support()
                                .aria_label(value.clone())
                                .w_full()
                                .when(!docked, |d| d.truncate())
                                .font_family("Consolas")
                                .text_size(px(if docked && value.chars().count() > 13 {
                                    12.
                                } else {
                                    13.
                                }))
                                .line_height(px(18.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c.foreground)
                                .child(value.clone()),
                        )
                        .when_some(hit.filter(|_| i == 2), |d, share| {
                            d.child(
                                div()
                                    .id(bar)
                                    .test_support()
                                    .w_full()
                                    .h(px(3.))
                                    .rounded_full()
                                    .bg(c.secondary)
                                    .child(
                                        div()
                                            .id(fill)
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
        grid
    }

    fn kpi_grid(&self, width: f32, cx: &Context<Self>) -> Button {
        let details = t("Costs and response times");
        let shown = self.ui.visible(Page::Costs) && self.ui.bill;
        self.control(A::Bill, details, false, true, cx)
            .toggled(shown)
            .w_full()
            .h(px(kpi_height(width)))
            .p_0()
            .child(self.cost_tiles(
                TileLocation::Live(width),
                super::billing::meeting_metrics(&self.meter["costs"], self.ms()),
                cx,
            ))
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
