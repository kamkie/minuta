use super::{DARK as C, Glyph, caption_row, column, heading, icon, row, time, waveform};
use crate::{
    metrics::Metrics,
    recording::{self, Caption, Command, Event, Session, Source},
    speech::Language,
};
use gpui_kit::{base::TextSelectionHandle, prelude::*, *};
use std::{
    cell::RefCell,
    fs,
    io::Write,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Ready,
    Starting,
    Recording,
    Paused,
    Finishing,
    Finished,
    Failed,
}
impl Phase {
    fn label(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::Starting => "Starting…",
            Self::Recording => "Recording",
            Self::Paused => "Paused",
            Self::Finishing => "Finishing…",
            Self::Finished => "Saved",
            Self::Failed => "Check recording",
        }
    }
}

pub struct Studio {
    session: Option<Session>,
    phase: Phase,
    enabled: [bool; 2],
    devices: Vec<(String, String, bool)>,
    ids: [String; 2],
    picker: Option<usize>,
    switching: bool,
    language: Language,
    settings: Result<PathBuf, String>,
    last_signal: [u64; 2],
    notice: Option<String>,
    local: bool,
    file: bool,
    mono: bool,
    folder: Option<PathBuf>,
    warning: Option<String>,
    warnings: usize,
    elapsed: u64,
    levels: [f32; 2],
    peaks: [f32; 92],
    metrics: Metrics,
    list: ListState,
    selection: TextSelectionHandle,
    lines: Rc<RefCell<Vec<Caption>>>,
}

impl Studio {
    pub fn new(benchmark: Option<PathBuf>, seconds: Option<u64>, cx: &mut Context<Self>) -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(120.));
        list.set_follow_mode(FollowMode::Tail);
        let settings = recording::home();
        let mut view = Self {
            session: None,
            phase: Phase::Ready,
            enabled: [true, true],
            ids: ["default-mic".into(), "default-output".into()],
            devices: if benchmark.is_some() {
                Vec::new()
            } else {
                crate::audio::devices()
            },
            picker: None,
            switching: false,
            notice: None,
            last_signal: [0; 2],
            language: settings
                .as_ref()
                .ok()
                .and_then(|p| fs::read_to_string(p.join("language.txt")).ok())
                .and_then(|s| Language::parse(&s))
                .unwrap_or(Language::Polish),
            settings,
            local: benchmark.is_some() || crate::whisper::check().is_ok(),
            file: benchmark.is_some(),
            mono: false,
            folder: None,
            warning: None,
            warnings: 0,
            elapsed: 0,
            levels: [0.; 2],
            peaks: [0.; 92],
            metrics: Metrics::default(),
            list,
            selection: TextSelectionHandle::new("", cx),
            lines: Default::default(),
        };
        if let Some(path) = benchmark {
            view.begin(Source::File(path, seconds), cx);
        }
        view
    }

    fn begin(&mut self, source: Source, cx: &mut Context<Self>) {
        if self.session.is_some() {
            return;
        }
        match recording::start(source, self.local, self.language) {
            Ok(session) => self.session = Some(session),
            Err(e) => {
                self.warn(e.to_string());
                cx.notify();
                return;
            }
        }
        self.phase = Phase::Starting;
        self.last_signal = [0; 2];
        self.notice = None;
        self.picker = None;
        self.switching = false;
        self.warning = None;
        self.warnings = 0;
        self.elapsed = 0;
        self.peaks.fill(0.);
        self.metrics = Metrics::default();
        self.metrics.sample(false);
        self.folder = None;
        self.lines = Default::default();
        self.list.reset(0);
        self.list.set_follow_mode(FollowMode::Tail);
        self.selection = TextSelectionHandle::new("", cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if !this.update(cx, |v, cx| v.poll(cx)).unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn warn(&mut self, s: String) {
        if self.warning.as_ref() != Some(&s) {
            self.warnings += 1;
            self.warning = Some(s);
        }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Started(dir, mono) => {
                self.mono = mono;
                if mono {
                    self.enabled = [false, true];
                }
                self.folder = dir;
                if self.phase == Phase::Starting {
                    self.phase = Phase::Recording;
                }
            }
            Event::Selected(result) => {
                self.switching = false;
                match result {
                    Ok(ids) => self.apply_sources(ids),
                    Err(e) => self.notice = Some(e),
                }
            }
            Event::Meter(ms, levels) => {
                for (i, level) in levels.iter().enumerate() {
                    if *level > 0.001 {
                        self.last_signal[i] = ms;
                    }
                }
                self.elapsed = ms;
                self.levels = levels;
                self.peaks.rotate_left(1);
                self.peaks[91] = levels[0].max(levels[1]).sqrt();
            }
            Event::Caption(line, delay) => {
                self.metrics.delays.push(delay);
                self.metrics.turns[line.source] += 1;
                let mut lines = self.lines.borrow_mut();
                let (index, replace) = recording::upsert(&mut lines, line);
                self.list.splice(index..index + usize::from(replace), 1);
            }
            Event::Warning(s) => self.warn(s),
            Event::Draining => {
                self.phase = Phase::Finishing;
                self.metrics.draining.get_or_insert_with(Instant::now);
            }
        }
    }

    fn poll(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(session) = self.session.as_ref() else {
            return false;
        };
        let done = session.worker.is_finished();
        let events: Vec<_> = session.events.try_iter().collect();
        self.metrics.sample(self.phase == Phase::Recording);
        for event in events {
            self.event(event);
        }
        if done {
            let session = self.session.take().unwrap();
            let result = session
                .worker
                .join()
                .unwrap_or_else(|_| Err("Recording worker interrupted.".into()));
            if let Err(e) = result {
                self.warn(e);
            }
            self.metrics.drain_ms = self
                .metrics
                .draining
                .map_or(0, |t| t.elapsed().as_millis() as u64);
            self.levels = [0.; 2];
            self.switching = false;
            self.notice = None;
            if (self.folder.is_some() || self.file)
                && let Err(e) = self.write_report()
            {
                self.warn(e);
            }
            if self.warnings == 0 {
                self.warning = None;
            }
            self.phase = if self.warnings > 0 {
                Phase::Failed
            } else {
                Phase::Finished
            };
            if self.file && self.warnings == 0 {
                cx.quit();
            }
        }
        cx.notify();
        !done
    }

    fn write_report(&self) -> Result<(), String> {
        let path = if let Some(dir) = &self.folder {
            dir.join("performance.json")
        } else {
            let root = recording::home()?.join("Benchmarks");
            fs::create_dir_all(&root).map_err(|e| e.to_string())?;
            root.join(
                chrono::Local::now()
                    .format("%Y%m%d%H%M%S%3f.json")
                    .to_string(),
            )
        };
        let mut report = self
            .metrics
            .report(self.elapsed, self.warnings, self.local, self.file);
        if self.local {
            report["language"] = self.language.code().into();
        }
        fs::File::create_new(path)
            .and_then(|mut f| writeln!(f, "{report:#}"))
            .map_err(|e| e.to_string())
    }

    pub fn request_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.session.is_none() {
            return true;
        }
        if self.warning.is_none() {
            self.notice = Some(
                "Stop recording and wait for the files to finish saving before closing.".into(),
            );
        }
        cx.notify();
        false
    }

    fn sources(&self) -> [Option<String>; 2] {
        std::array::from_fn(|i| self.enabled[i].then(|| self.ids[i].clone()))
    }
    fn apply_sources(&mut self, ids: [Option<String>; 2]) {
        for (i, id) in ids.into_iter().enumerate() {
            self.enabled[i] = id.is_some();
            if let Some(id) = id {
                self.ids[i] = id;
            }
            self.levels[i] = 0.;
            self.last_signal[i] = self.elapsed;
        }
    }
    fn select(&mut self, ids: [Option<String>; 2]) {
        self.picker = None;
        self.notice = None;
        if let Some(s) = &self.session {
            if ids.iter().all(Option::is_none) {
                self.notice = Some("Use Pause to mute both sources.".into());
            } else if !self.switching {
                self.switching = s.commands.send(Command::Select(ids)).is_ok();
            }
        } else {
            self.apply_sources(ids);
        }
    }
    fn can_select(&self) -> bool {
        !self.file && !self.switching && !matches!(self.phase, Phase::Starting | Phase::Finishing)
    }
    fn press(&mut self, id: &str, cx: &mut Context<Self>) {
        match id {
            "start" if self.session.is_none() && !self.file && self.enabled.contains(&true) => {
                let ids = self.sources().into_iter().flatten().collect();
                self.begin(Source::Devices(ids), cx);
            }
            "pause" if matches!(self.phase, Phase::Recording | Phase::Paused) => {
                let pause = self.phase == Phase::Recording;
                if let Some(s) = &self.session
                    && s.commands.send(Command::Pause(pause)).is_ok()
                {
                    self.phase = if pause {
                        Phase::Paused
                    } else {
                        Phase::Recording
                    };
                }
            }
            "stop" if self.phase != Phase::Finishing => {
                if let Some(s) = &self.session {
                    let _ = s.commands.send(Command::Stop);
                    self.metrics.draining = Some(Instant::now());
                    self.phase = Phase::Finishing;
                }
            }
            "mic" | "output" if self.can_select() => {
                let i = usize::from(id == "output");
                let mut ids = self.sources();
                ids[i] = (!self.enabled[i]).then(|| self.ids[i].clone());
                self.select(ids);
            }
            "pick-mic" | "pick-output" if self.can_select() => {
                let i = usize::from(id == "pick-output");
                if self.picker == Some(i) {
                    self.picker = None;
                } else {
                    self.devices = crate::audio::devices();
                    self.picker = Some(i);
                }
            }
            "pl" | "en" | "auto" if !self.file && self.session.is_none() => {
                self.language = Language::parse(id).unwrap();
                self.local = true;
                self.notice = None;
                if let Err(e) = self.settings.clone().and_then(|p| {
                    fs::create_dir_all(&p)
                        .and_then(|_| fs::write(p.join("language.txt"), id))
                        .map_err(|e| e.to_string())
                }) {
                    self.notice = Some(e);
                }
            }
            "speech" if !self.file && self.session.is_none() => self.local = false,
            "follow" => self.list.set_follow_mode(FollowMode::Tail),
            "folder" => {
                let path = self
                    .folder
                    .clone()
                    .map(Ok)
                    .unwrap_or_else(|| recording::home().map(|p| p.join("Meetings")));
                if let Err(error) = path.and_then(|path| {
                    fs::create_dir_all(&path)
                        .and_then(|_| std::process::Command::new("explorer.exe").arg(path).spawn())
                        .map_err(|e| e.to_string())
                }) {
                    self.notice = Some(error);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn button(
        &self,
        id: &'static str,
        label: &'static str,
        enabled: bool,
        cx: &Context<Self>,
    ) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement {
        row()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .test_support()
            .justify_center()
            .rounded(px(9.))
            .gap(px(7.))
            .h(px(34.))
            .px(px(12.))
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .bg(rgb(C.soft))
            .text_color(rgb(C.accent))
            .when(!enabled, |d| d.opacity(0.55))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|d| d.opacity(0.82))
                    .on_click(cx.listener(move |v, _, _, cx| v.press(id, cx)))
            })
            .child(label)
    }

    fn deck(&self, cx: &Context<Self>) -> Div {
        let seconds = self.elapsed as usize / 1000;
        let running = self.phase == Phase::Recording;
        let mut bar = row()
            .h(px(64.))
            .px(px(16.))
            .gap(px(14.))
            .rounded(px(15.))
            .text_color(rgb(0xffffff))
            .border_1()
            .border_color(rgb(0x245482))
            .bg(linear_gradient(
                110.,
                linear_color_stop(rgb(0x0b2551), 0.),
                linear_color_stop(rgb(0x0e4877), 1.),
            ))
            .child(div().size(px(8.)).rounded_full().bg(rgb(if running {
                0xff61ba
            } else {
                C.other
            })))
            .child(self.phase.label())
            .child(
                div()
                    .font_family("Consolas")
                    .text_size(px(21.))
                    .child(format!("{:02}:{}", seconds / 3600, time(seconds % 3600))),
            )
            .child(waveform(self.peaks.iter().copied()));
        if self.session.is_some() {
            bar = bar
                .child(
                    self.button(
                        "pause",
                        if self.phase == Phase::Paused {
                            "Resume"
                        } else {
                            "Pause"
                        },
                        running || self.phase == Phase::Paused,
                        cx,
                    )
                    .rounded_full(),
                )
                .child(
                    self.button("stop", "Stop", self.phase != Phase::Finishing, cx)
                        .bg(rgb(0xff61ba))
                        .text_color(rgb(0x320020))
                        .rounded_full(),
                );
        } else {
            bar = bar.child(
                self.button(
                    "start",
                    if self.folder.is_some() {
                        "Record again"
                    } else {
                        "Start recording"
                    },
                    !self.file && self.enabled.contains(&true),
                    cx,
                )
                .bg(rgb(C.accent))
                .text_color(rgb(C.bg))
                .rounded_full(),
            );
        }
        bar
    }

    fn panel(&self, cx: &Context<Self>) -> Div {
        let editable = self.can_select();
        let mut sources = column()
            .p(px(14.))
            .gap(px(8.))
            .bg(rgb(C.hint))
            .child(heading("AUDIO SOURCES", C.other));
        for (i, (id, name, glyph, pick)) in [
            ("mic", "Microphone", Glyph::Mic, "pick-mic"),
            ("output", "System audio", Glyph::Volume2, "pick-output"),
        ]
        .into_iter()
        .enumerate()
        {
            let silent = self.phase == Phase::Recording
                && self.enabled[i]
                && self.elapsed.saturating_sub(self.last_signal[i]) >= 5000;
            let mut line = row()
                .gap(px(7.))
                .child(icon(glyph, 16.))
                .child(div().flex_1().child(name));
            if silent {
                line = line.child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(0xffc48a))
                        .child("No signal"),
                );
            }
            if !self.file {
                line = line.child(
                    self.button(id, if self.enabled[i] { "On" } else { "Off" }, editable, cx)
                        .aria_label(if i == 0 {
                            "Toggle microphone"
                        } else {
                            "Toggle system audio"
                        })
                        .h(px(24.))
                        .when(!self.enabled[i], |d| d.text_color(rgb(C.muted))),
                );
            }
            sources = sources.child(line);
            if !self.file {
                let label = self
                    .devices
                    .iter()
                    .find(|(key, _, _)| *key == self.ids[i])
                    .map_or("Device disconnected", |(_, name, _)| name);
                sources = sources.child(
                    self.button(pick, "", editable, cx)
                        .aria_label(if i == 0 {
                            "Choose microphone"
                        } else {
                            "Choose output device"
                        })
                        .px(px(7.))
                        .h(px(29.))
                        .child(div().flex_1().truncate().child(label.to_owned()))
                        .child(icon(Glyph::ChevronDown, 14.)),
                );
                if self.picker == Some(i) {
                    let mut choices = column()
                        .id("devices")
                        .max_h(px(165.))
                        .overflow_y_scroll()
                        .bg(rgb(C.rail))
                        .rounded(px(7.));
                    for (n, (key, name, _)) in self
                        .devices
                        .iter()
                        .enumerate()
                        .filter(|(_, (_, _, mic))| *mic == (i == 0))
                    {
                        let key = key.clone();
                        choices = choices.child(
                            div()
                                .id(("device", n))
                                .role(Role::Button)
                                .aria_label(name.clone())
                                .test_support()
                                .cursor_pointer()
                                .flex_shrink_0()
                                .p(px(8.))
                                .text_size(px(13.))
                                .when(key == self.ids[i], |d| d.text_color(rgb(C.accent)))
                                .hover(|d| d.bg(rgb(C.soft)))
                                .child(name.clone())
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    if v.can_select() {
                                        let mut ids = v.sources();
                                        ids[i] = Some(key.clone());
                                        v.select(ids);
                                        cx.notify();
                                    }
                                })),
                        );
                    }
                    sources = sources.child(choices);
                }
            }
            sources = sources.child(
                div().h(px(5.)).rounded_full().bg(rgb(C.line)).child(
                    div()
                        .rounded_full()
                        .h_full()
                        .bg(rgb(C.other))
                        .w(relative(self.levels[i].sqrt())),
                ),
            );
        }
        sources = sources.child(div().text_size(px(12.)).text_color(rgb(C.muted)).child(
            if self.file {
                if self.mono {
                    "Archived mono WAV · real time"
                } else {
                    "Archived stereo WAV · real time"
                }
            } else if self.switching {
                "Switching audio sources…"
            } else {
                "System audio includes all apps on this output."
            },
        ));
        let m = &self.metrics;
        let mut metrics = column()
            .p(px(14.))
            .gap(px(9.))
            .child(heading("PERFORMANCE", C.muted));
        for (label, value) in [
            (
                "Recorder CPU",
                if m.memory == 0 {
                    "—".into()
                } else {
                    format!("{:.1}%", m.cpu)
                },
            ),
            (
                "Private memory",
                if m.memory == 0 {
                    "—".into()
                } else {
                    format!("{:.0} MiB", m.memory as f64 / 1048576.)
                },
            ),
            (
                "Caption delay",
                m.delays
                    .last()
                    .map(|n| format!("{:.1} s", *n as f64 / 1000.))
                    .unwrap_or_else(|| "—".into()),
            ),
            (
                "UI interval",
                m.gaps
                    .last()
                    .map(|n| format!("{n} ms"))
                    .unwrap_or_else(|| "—".into()),
            ),
        ] {
            metrics = metrics.child(
                row().justify_between().child(label).child(
                    div()
                        .text_color(rgb(C.accent))
                        .font_family("Consolas")
                        .child(value),
                ),
            );
        }
        metrics = metrics.child(
            div()
                .text_color(rgb(C.muted))
                .text_size(px(12.))
                .child("CPU is averaged over one core. Memory and CPU exclude Whisper processes."),
        );
        column().w(px(314.)).flex_shrink_0().bg(rgb(C.panel)).child(
            column()
                .id("session-panel")
                .overflow_y_scroll()
                .flex_1()
                .child(sources.flex_shrink_0())
                .child(metrics.flex_shrink_0()),
        )
    }
}

impl Render for Studio {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut header = row()
            .h(px(56.))
            .gap(px(10.))
            .child(
                div()
                    .text_color(rgb(C.accent))
                    .child(icon(Glyph::Activity, 21.)),
            )
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(19.))
                    .child(if self.file {
                        "Meeting benchmark"
                    } else {
                        "Minuta"
                    }),
            );
        if !self.file {
            header = header.child(
                self.button(
                    "folder",
                    if self.folder.is_some() {
                        "Open folder"
                    } else {
                        "Recordings"
                    },
                    true,
                    cx,
                )
                .child(icon(Glyph::Folder, 15.)),
            );
        }
        if self.session.is_none() && !self.file {
            header = header.child(heading("SPEECH", C.muted));
            for (id, label) in [
                ("pl", "Polski"),
                ("en", "English"),
                ("auto", "Auto"),
                ("speech", "Audio only"),
            ] {
                let active = if self.local {
                    id == self.language.code()
                } else {
                    id == "speech"
                };
                header = header.child(
                    self.button(id, label, true, cx)
                        .px(px(9.))
                        .when(active, |d| d.bg(rgb(C.accent)).text_color(rgb(C.bg))),
                );
            }
        } else {
            let mode = if self.local {
                format!("Whisper · {}", self.language.code().to_uppercase())
            } else {
                "Audio only".to_owned()
            };
            header = header.child(div().text_color(rgb(C.other)).child(mode));
        }
        let mut transcript = column().flex_1().p(px(16.)).gap(px(12.)).bg(rgb(C.panel));
        let mut title = row()
            .h(px(24.))
            .justify_between()
            .child(heading("LIVE TRANSCRIPT", C.muted))
            .child(
                div()
                    .text_color(rgb(C.other))
                    .text_size(px(12.))
                    .child(format!("{} captions", self.list.item_count())),
            );
        if !self.list.is_following_tail() {
            title = title.child(self.button("follow", "Follow ↓", true, cx));
        }
        transcript = transcript.child(title);
        if self.lines.borrow().is_empty() {
            let status = match self.phase {
                Phase::Ready if !self.enabled.contains(&true) => {
                    "Turn on at least one audio source."
                }
                Phase::Ready if !self.local => "Audio only. Choose a speech language for captions.",
                Phase::Ready => "Choose your devices and speech language, then start recording.",
                Phase::Finished | Phase::Failed => "No captions were saved.",
                _ if !self.local => "Recording audio only.",
                _ => "Listening for a complete phrase…",
            };
            transcript = transcript.child(
                column()
                    .flex_1()
                    .justify_center()
                    .items_center()
                    .text_color(rgb(C.muted))
                    .gap(px(13.))
                    .child(icon(Glyph::Mic, 28.))
                    .child(div().text_center().child(status)),
            );
        } else {
            let selection = self.selection.clone();
            let lines = self.lines.clone();
            let mono = self.mono;
            transcript = transcript.child(
                list(self.list.clone(), move |i, _, _| {
                    let lines = lines.borrow();
                    let line = &lines[i];
                    caption_row(
                        i,
                        &time(line.ms as usize / 1000),
                        if mono {
                            "Meeting"
                        } else {
                            ["Me", "Others"][line.source]
                        },
                        &line.text,
                        false,
                        &selection,
                        C,
                    )
                })
                .flex_1()
                .min_h_0()
                .w_full(),
            );
        }
        let mut screen = column()
            .size_full()
            .px(px(14.))
            .pb(px(14.))
            .bg(rgb(C.bg))
            .font_family("Segoe UI")
            .text_size(px(14.))
            .text_color(rgb(C.text))
            .child(header)
            .child(self.deck(cx));
        if let Some(error) = self.warning.as_ref().or(self.notice.as_ref()) {
            screen = screen.child(
                div()
                    .mt(px(8.))
                    .text_color(rgb(0xffbda2))
                    .child(error.clone()),
            );
        }
        let footer = if let Some(dir) = &self.folder {
            dir.display().to_string()
        } else if self.file {
            "Read-only replay · Performance report only".into()
        } else {
            "Local recording · Short captions update as more speech arrives.".into()
        };
        screen
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .mt(px(14.))
                    .gap(px(1.))
                    .bg(rgb(C.line))
                    .rounded(px(12.))
                    .overflow_hidden()
                    .child(transcript)
                    .child(self.panel(cx)),
            )
            .child(
                div()
                    .mt(px(10.))
                    .text_color(rgb(C.muted))
                    .text_size(px(12.))
                    .truncate()
                    .child(footer),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Caption, Event, Language, Studio};
    use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};

    #[gpui_kit::test]
    fn idle_controls_and_out_of_order_captions(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let mut view = None;
        let window = cx.open_window(size(px(760.), px(600.)), |window, cx| {
            let studio = cx.new(|cx| Studio::new(None, None, cx));
            view = Some(studio.clone());
            Root::new(studio, window, cx)
        });
        let studio = view.unwrap();
        let settings = tempfile::tempdir().unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            studio.update(cx, |v, _| v.settings = Ok(settings.path().into()));
            window.render_frame(cx);
            window.click("speech", cx);
            assert!(!studio.read(cx).local);
            for (id, lang) in [
                ("en", Language::English),
                ("auto", Language::Auto),
                ("pl", Language::Polish),
            ] {
                window.click(id, cx);
                assert!(studio.read(cx).local);
                assert_eq!(studio.read(cx).language, lang);
                assert_eq!(
                    std::fs::read_to_string(settings.path().join("language.txt")).unwrap(),
                    id
                );
            }
            window.click("pick-mic", cx);
            assert_eq!(studio.read(cx).picker, Some(0));
            window.click("pick-mic", cx);
            window.click("pick-output", cx);
            assert_eq!(studio.read(cx).picker, Some(1));
            window.click("pick-output", cx);
            window.click("mic", cx);
            window.click("output", cx);
            assert_eq!(studio.read(cx).enabled, [false, false]);
            window.click("start", cx);
            assert!(studio.read(cx).session.is_none());
            studio.update(cx, |v, cx| {
                for (ms, source) in [(5000, 1), (2000, 0), (2000, 0)] {
                    v.event(Event::Caption(
                        Caption {
                            ms,
                            source,
                            text: "Test".into(),
                        },
                        300,
                    ));
                }
                cx.notify();
            });
            window.render_frame(cx);
            let v = studio.read(cx);
            assert_eq!(v.list.item_count(), 2);
            assert_eq!(v.lines.borrow()[0].ms, 2000);
            assert_eq!(v.metrics.turns, [2, 1]);
        })
        .unwrap();
    }
}
