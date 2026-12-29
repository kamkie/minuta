use super::view::{column, icon, row};
use super::*;
use crate::audio::{Choices, Device, Inventory, Routes};
use gpui_kit::component::switch::Switch;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Priority {
    pub enabled: bool,
    pub windows_first: bool,
    pub order: Vec<Device>,
}
impl Default for Priority {
    fn default() -> Self {
        Self {
            enabled: true,
            windows_first: true,
            order: vec![],
        }
    }
}
pub(super) type Priorities = [Priority; 2];

impl Priority {
    fn sync(&mut self, available: &[Device], default: Option<&String>) {
        for device in available {
            if let Some(known) = self.order.iter_mut().find(|r| r.id == device.id) {
                known.name.clone_from(&device.name);
            } else {
                self.order.push(device.clone());
            }
        }
        if self.windows_first
            && let Some(i) = self.order.iter().position(|d| Some(&d.id) == default)
        {
            self.order[..=i].rotate_right(1);
        }
    }

    fn move_to(&mut self, source: &str, target: &str) {
        let index = |id: &str| self.order.iter().position(|d| d.id == id);
        if let (Some(from), Some(to)) = (index(source), index(target))
            && from != to
        {
            let item = self.order.remove(from);
            self.order.insert(to, item);
            self.windows_first = false;
        }
    }
}

pub(super) fn choices(priorities: &Priorities, inventory: &Inventory) -> Choices {
    std::array::from_fn(|i| {
        let p = &priorities[i];
        if !p.enabled {
            return vec![];
        }
        let available = &inventory.channels[i];
        let mut ranked: Vec<_> = available.iter().collect();
        ranked.sort_by_key(|d| {
            let default = p.windows_first && inventory.defaults[i].as_ref() == Some(&d.id);
            (
                !default,
                p.order
                    .iter()
                    .position(|old| old.id == d.id)
                    .unwrap_or(usize::MAX),
            )
        });
        ranked.into_iter().map(|d| d.id.clone()).collect()
    })
}

impl Preferences {
    pub(super) fn sync_audio(&mut self, list: &Inventory) {
        // Earlier versions stored aliases and physical IDs together. WASAPI
        // identifiers also tell us which channel an unplugged endpoint used.
        if !self.legacy_ids.is_empty() {
            for channel in &mut self.audio {
                channel.enabled = false;
                channel.windows_first = false;
            }
            for id in self.legacy_ids.drain(..) {
                let group = match id.as_str() {
                    "default-mic" => Some(0),
                    "default-output" => Some(1),
                    _ => list
                        .channels
                        .iter()
                        .position(|devices| devices.iter().any(|d| d.id == id))
                        .or_else(|| {
                            if id.contains("{0.0.1.") {
                                Some(0)
                            } else if id.contains("{0.0.0.") {
                                Some(1)
                            } else {
                                None
                            }
                        }),
                };
                let Some(i) = group else { continue };
                let channel = &mut self.audio[i];
                channel.enabled = true;
                if id == "default-mic" || id == "default-output" {
                    channel.windows_first = true;
                } else if !channel.order.iter().any(|d| d.id == id) {
                    channel.order.push(Device {
                        id,
                        name: String::new(),
                    });
                }
            }
        }
        for (i, p) in self.audio.iter_mut().enumerate() {
            p.sync(&list.channels[i], list.defaults[i].as_ref());
        }
    }
}

#[derive(Default)]
pub(super) struct DeviceWatch {
    pub inventory: Inventory,
    pub active: Routes,
    last: Option<Instant>,
    pending: bool,
    retry: Option<Instant>,
}

impl DeviceWatch {
    pub fn reset_retry(&mut self) {
        self.last = None;
        self.retry = None;
    }
}

impl Desktop {
    pub(super) fn inventory(&mut self, list: Inventory) {
        self.prefs.sync_audio(&list);
        if list != self.devices.inventory {
            self.devices.retry = None;
        }
        self.devices.inventory = list;
    }

    pub(super) fn audio_routes(&self) -> Routes {
        if self.recording {
            return self.devices.active.clone();
        }
        choices(&self.prefs.audio, &self.devices.inventory).map(|ids| ids.into_iter().next())
    }

    pub(super) fn edit_audio(
        &mut self,
        action: A,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        match action {
            A::MoveDevice(i, from, to) => self.prefs.audio[i].move_to(&from, &to),
            A::WindowsAudio(i) => self.prefs.audio[i].windows_first = true,
            A::AudioEnabled(i) => self.prefs.audio[i].enabled = !self.prefs.audio[i].enabled,
            A::ForgetDevice(i, key) => {
                if !self.devices.inventory.channels[i]
                    .iter()
                    .any(|d| d.id == key)
                {
                    self.prefs.audio[i].order.retain(|d| d.id != key);
                }
            }
            _ => return Ok(()),
        }
        self.prefs.sync_audio(&self.devices.inventory);
        self.persist(cx)?;
        self.devices.reset_retry();
        if self.recording {
            self.check_audio(Instant::now(), w, cx);
        }
        Ok(())
    }

    pub(super) fn check_audio(&mut self, now: Instant, w: &mut Window, cx: &mut Context<Self>) {
        if self.devices.pending
            || self
                .devices
                .last
                .is_some_and(|last| now.saturating_duration_since(last) < Duration::from_secs(2))
        {
            return;
        }
        self.devices.pending = true;
        self.devices.last = Some(now);
        let generation = self.generation;
        self.task(
            w,
            cx,
            |b| async move {
                tokio::task::spawn_blocking(move || {
                    let list = crate::audio::devices();
                    let active = b
                        .recording
                        .lock()
                        .unwrap()
                        .as_ref()
                        .map(|s| (s.recorder.routes(), s.recorder.device_failed()));
                    (list, active)
                })
                .await
                .map_err(|e| e.to_string())
            },
            move |v, r, w, cx| {
                v.devices.pending = false;
                if generation != v.generation || v.busy.is_some() {
                    return;
                }
                let Ok((list, active)) = r else { return };
                v.inventory(list);
                let Some((active, failed)) = active.filter(|_| v.recording) else {
                    return;
                };
                v.devices.active = active;
                let ids = choices(&v.prefs.audio, &v.devices.inventory);
                let desired = ids.each_ref().map(|group| group.first().cloned());
                if (!failed && desired == v.devices.active)
                    || v.devices.retry.is_some_and(|until| now < until)
                {
                    return;
                }
                let Some(id) = v.id.clone() else { return };
                v.devices.pending = true;
                v.task(
                    w,
                    cx,
                    |b| async move { Ok(crate::switch_audio(&b, id, ids).await) },
                    move |v, result, _, _| {
                        v.devices.pending = false;
                        if generation != v.generation || !v.recording || v.session.stopping {
                            return;
                        }
                        match result {
                            Ok(Ok(actual)) => {
                                for (i, key) in actual.iter().enumerate() {
                                    if *key != v.devices.active[i] {
                                        v.last_signal[i] = v.ms();
                                    }
                                }
                                if actual != v.devices.active {
                                    v.log("audio_switched");
                                }
                                v.devices.active = actual;
                            }
                            Ok(Err(message)) => {
                                v.message = message;
                                v.log("audio_switch_failed");
                            }
                            Err(_) => v.log("audio_switch_failed"),
                        }
                        if v.devices.active != desired && v.devices.last.is_some() {
                            v.devices.retry = Some(Instant::now() + Duration::from_secs(15));
                        }
                    },
                );
            },
        );
    }
}
#[derive(Clone)]
struct DragDevice {
    group: usize,
    item: Device,
}
impl Render for DragDevice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        row()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(c.popover)
            .text_color(c.foreground)
            .border_1()
            .border_color(c.primary)
            .child(self.item.name.clone())
    }
}
impl Desktop {
    pub(super) fn audio_status(&self) -> Option<String> {
        if self.prefs.audio.iter().all(|p| !p.enabled) {
            return Some(t("Both audio channels are off").into());
        }
        let unavailable = [
            t("Waiting for a microphone"),
            t("Waiting for computer audio"),
        ]
        .into_iter()
        .enumerate()
        .filter(|(i, _)| self.prefs.audio[*i].enabled && self.devices.active[*i].is_none())
        .map(|(_, msg)| msg)
        .collect::<Vec<_>>();
        (!unavailable.is_empty()).then(|| unavailable.join(" · "))
    }
    pub(super) fn audio(&self, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let routes = self.audio_routes();
        let speech = self.get("speech", cx);
        let openai = speech.starts_with("gpt-");
        let echo_hint = if self.recording
            && self.prefs.echo_suppression
            && routes.iter().any(Option::is_none)
        {
            t("Needs both microphone and computer audio.")
        } else {
            t("Live only; turn off with headphones. Saved audio stays raw.")
        };
        let mut processing = column()
            .gap_1p5()
            .flex_shrink_0()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("Microphone processing")),
            )
            .child(
                column()
                    .gap_0p5()
                    .child(self.toggle(
                        Flag::EchoSuppression,
                        t("Speaker echo suppression"),
                        self.prefs.echo_suppression,
                        cx,
                    ))
                    .child(
                        self.small(echo_hint)
                            .id("echo-status")
                            .test_support()
                            .aria_label(echo_hint),
                    ),
            );
        if openai {
            use crate::live::NoiseReduction;
            let mut modes = row().gap_1().flex_wrap();
            for (mode, label) in [
                (NoiseReduction::Off, t("Off")),
                (NoiseReduction::NearField, t("Near-field")),
                (NoiseReduction::FarField, t("Far-field")),
            ] {
                modes = modes.child(
                    self.control(
                        A::NoiseReduction(mode),
                        label,
                        self.prefs.noise_reduction == mode,
                        self.busy.is_none(),
                        cx,
                    )
                    .label(label),
                );
            }
            processing = processing.child(
                column()
                    .gap_0p5()
                    .child(
                        row()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(t("Noise reduction")),
                            )
                            .child(modes),
                    )
                    .child(self.small(t(
                        "OpenAI mic filter: near-field for headsets, far-field for desk mics.",
                    ))),
            );
        }
        if openai || crate::cohere::local(&speech) {
            processing = processing.child(self.toggle(
                Flag::Adaptive,
                t("Detect quiet speech"),
                self.prefs.adaptive,
                cx,
            ));
        }
        if openai {
            processing = processing.child(
                column()
                    .gap_0p5()
                    .child(self.toggle(
                        Flag::MicBoost,
                        t("Microphone boost (+12 dB)"),
                        self.prefs.mic_boost,
                        cx,
                    ))
                    .child(self.small(t(
                        "Up to 4× for OpenAI. Keep off if speakers bleed into mic.",
                    ))),
            );
        }
        let mut panel = column().gap_3().flex_shrink_0().child(processing).child(
            column()
                .gap_1()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t("Device priority")),
                )
                .child(self.small(t(
                    "Drag to reorder. Minuta uses the first available device in each list.",
                ))),
        );
        for (i, p) in self.prefs.audio.iter().enumerate() {
            let title = if i == 0 {
                t("Microphones · Me")
            } else {
                t("Computer audio · Others")
            };
            let mut section = column().gap_1p5().flex_shrink_0().child(
                row()
                    .gap_2()
                    .child(
                        icon(
                            if i == 0 {
                                Glyph::Mic
                            } else {
                                Glyph::Headphones
                            },
                            16.,
                            cx,
                        )
                        .text_color(c.primary),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        Switch::new(("channel", i))
                            .accessibility_label(title)
                            .checked(p.enabled)
                            .disabled(self.busy.is_some())
                            .on_change(
                                cx.listener(move |v, _, w, cx| v.click(A::AudioEnabled(i), w, cx)),
                            ),
                    ),
            );
            if !p.enabled {
                panel = panel.child(section);
                continue;
            }
            section = section.child(
                row()
                    .justify_between()
                    .h(px(23.))
                    .child(
                        self.small(if p.windows_first {
                            t("Windows default first")
                        } else {
                            t("Custom order")
                        })
                        .text_color(c.muted_foreground),
                    )
                    .when(!p.windows_first, |d| {
                        d.child(
                            self.button(A::WindowsAudio(i), t("Follow Windows"), cx)
                                .px_1()
                                .h(px(22.))
                                .text_color(c.primary),
                        )
                    }),
            );
            if p.order.is_empty() {
                section = section.child(self.small(t("No devices connected")));
            }
            for (rank, d) in p.order.iter().enumerate() {
                let online = self.devices.inventory.channels[i]
                    .iter()
                    .any(|a| a.id == d.id);
                let active = routes[i].as_ref() == Some(&d.id);
                let default = self.devices.inventory.defaults[i].as_ref() == Some(&d.id);
                let title = if d.name.is_empty() {
                    format!(
                        "{} · {}",
                        t("Disconnected device"),
                        d.id.chars()
                            .rev()
                            .filter(char::is_ascii_hexdigit)
                            .take(6)
                            .collect::<String>()
                            .chars()
                            .rev()
                            .collect::<String>()
                    )
                } else {
                    d.name.clone()
                };
                let mut status = if !online {
                    t("Offline")
                } else if active {
                    t("Active")
                } else {
                    t("Standby")
                }
                .to_owned();
                if default && !p.windows_first {
                    status.push_str(" · ");
                    status.push_str(t("Windows default"));
                }
                let target = d.id.clone();
                let label = format!("{}. {} · {}", rank + 1, title, status);
                let item = DragDevice {
                    group: i,
                    item: Device {
                        id: d.id.clone(),
                        name: title.clone(),
                    },
                };
                let mut entry =
                    row()
                        .id((
                            if i == 0 {
                                "input-priority"
                            } else {
                                "output-priority"
                            },
                            rank,
                        ))
                        .aria_label(label.clone())
                        .test_support()
                        .w_full()
                        .flex_shrink_0()
                        .gap_1()
                        .px_1p5()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(if active {
                            c.primary.opacity(0.55)
                        } else {
                            c.border
                        })
                        .bg(if active {
                            c.primary.opacity(0.09)
                        } else {
                            c.background
                        })
                        .child(
                            row()
                                .id((if i == 0 { "drag-mic" } else { "drag-output" }, rank))
                                .test_support()
                                .flex_1()
                                .min_w_0()
                                .gap_1p5()
                                .cursor(CursorStyle::OpenHand)
                                .child(icon(Glyph::GripVertical, 14., cx))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .w(px(14.))
                                        .text_color(if active {
                                            c.primary
                                        } else {
                                            c.muted_foreground
                                        })
                                        .child((rank + 1).to_string()),
                                )
                                .child(
                                    column()
                                        .flex_1()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::MEDIUM)
                                                .line_height(px(18.))
                                                .child(title),
                                        )
                                        .child(
                                            row()
                                                .gap_1p5()
                                                .child(
                                                    div().size(px(6.)).rounded_full().bg(
                                                        if active { c.primary } else { c.border },
                                                    ),
                                                )
                                                .child(self.small(status).flex_1().text_color(
                                                    if active {
                                                        c.primary
                                                    } else {
                                                        c.muted_foreground
                                                    },
                                                )),
                                        ),
                                )
                                .tooltip(move |w, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(label.clone())
                                        .build(w, cx)
                                })
                                .on_drag(item, |item, _, _, cx| cx.new(|_| item.clone())),
                        )
                        .drag_over::<DragDevice>(move |style, drag, _, cx| {
                            if drag.group == i {
                                style.border_color(cx.theme().primary)
                            } else {
                                style
                            }
                        })
                        .on_drop(cx.listener(move |v, item: &DragDevice, w, cx| {
                            if item.group == i {
                                v.click(
                                    A::MoveDevice(i, item.item.id.clone(), target.clone()),
                                    w,
                                    cx,
                                )
                            }
                        }));
                if !online {
                    entry = entry.child(
                        self.control(
                            A::ForgetDevice(i, d.id.clone()),
                            t("Remove offline device"),
                            false,
                            self.busy.is_none(),
                            cx,
                        )
                        .size(px(22.))
                        .p_0()
                        .child(icon(Glyph::X, 13., cx)),
                    );
                }
                if p.order.len() > 1 {
                    let mut move_buttons = column().flex_shrink_0();
                    for (to, glyph, tip) in [
                        (rank.checked_sub(1), Glyph::ChevronUp, t("Move up")),
                        (Some(rank + 1), Glyph::ChevronDown, t("Move down")),
                    ] {
                        let Some(dest) = to.and_then(|index| p.order.get(index)) else {
                            continue;
                        };
                        move_buttons = move_buttons.child(
                            self.control(
                                A::MoveDevice(i, d.id.clone(), dest.id.clone()),
                                tip,
                                false,
                                self.busy.is_none(),
                                cx,
                            )
                            .size(px(22.))
                            .p_0()
                            .child(icon(glyph, 15., cx)),
                        );
                    }
                    entry = entry.child(move_buttons);
                }
                section = section.child(entry);
            }
            panel = panel.child(section);
        }
        panel.when(self.prefs.audio[1].enabled, |p| {
            p.child(self.small(t("All apps playing through this output are recorded.")))
        })
    }
}
