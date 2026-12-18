//! Status messages are derived from active work so a rejected close never leaves
//! a stale recording warning over a saved meeting.
use super::{
    view::{clock, column, row},
    *,
};
use gpui_kit::component::spinner::Spinner;

impl Desktop {
    pub(super) fn working(&self) -> bool {
        self.busy.is_some() || self.processing.is_some() || self.ui.finishing
    }
    pub(super) fn phase(&self) -> Option<&'static str> {
        if self.ui.stopping {
            return Some(tr(
                "Stopping recording and saving audio…",
                "Kończę nagrywanie i zapisuję dźwięk…",
            ));
        }
        if let Some(busy) = self.busy {
            return Some(busy);
        }
        Some(match self.processing {
            Some("memory") => tr("Analyzing the conversation…", "Analizuję rozmowę…"),
            Some("hint") if self.ui.finishing => {
                tr("Checking open topics…", "Sprawdzam otwarte tematy…")
            }
            Some("hint") => tr("Preparing hints…", "Przygotowuję podpowiedzi…"),
            Some("ask") => t("Preparing an answer…"),
            Some("summary") => tr("Updating live notes…", "Aktualizuję notatkę na żywo…"),
            Some("final") => tr(
                "Preparing full meeting notes…",
                "Przygotowuję pełną notatkę ze spotkania…",
            ),
            _ if self.ui.finishing => tr("Finishing the save…", "Kończę zapisywanie…"),
            _ => return None,
        })
    }
    pub(super) fn update_activity(&mut self, now: Instant, cx: &mut Context<Self>) {
        if self.working() {
            let elapsed = now
                .saturating_duration_since(*self.ui.work_started.get_or_insert(now))
                .as_secs();
            if elapsed != self.ui.work_seconds {
                self.ui.work_seconds = elapsed;
                cx.notify();
            }
        } else {
            self.ui.work_started = None;
            self.ui.work_seconds = 0;
            if !self.recording && self.ui.blocked_close {
                self.ui.blocked_close = false;
                cx.notify();
            }
        }
    }
    pub(super) fn close_warning(&self) -> Option<&'static str> {
        if !self.ui.blocked_close {
            return None;
        }
        if self.recording && !self.ui.stopping {
            Some(tr(
                "Stop recording before closing Minuta.",
                "Zatrzymaj nagrywanie przed zamknięciem Minuty.",
            ))
        } else if self.working() {
            Some(tr(
                "Wait for processing to finish before closing Minuta.",
                "Poczekaj na zakończenie przetwarzania przed zamknięciem Minuty.",
            ))
        } else {
            None
        }
    }
    pub(super) fn status(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut lines = column().flex_shrink_0().gap(px(5.));
        if let Some(stage) = self
            .phase()
            .filter(|_| !self.recording || self.busy.is_some() || self.ui.blocked_close)
        {
            let time = clock(self.ui.work_seconds * 1000);
            let progress = self
                .ui
                .progress_count
                .map(|(i, n)| format!("{i} / {n}   "))
                .unwrap_or_default();
            lines = lines.child(
                row()
                    .id("processing-status")
                    .test_support()
                    .gap(px(9.))
                    .mt(px(7.))
                    .px(px(11.))
                    .py(px(8.))
                    .bg(rgb(c.soft))
                    .rounded(px(8.))
                    .text_color(rgb(c.accent))
                    .child(
                        Spinner::new()
                            .with_size(px(15.))
                            .color(rgb(c.accent).into()),
                    )
                    .child(div().flex_1().child(stage))
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(12.))
                            .child(format!("{progress}{time}")),
                    ),
            );
        }
        let warning = self
            .close_warning()
            .or_else(|| (!self.message.is_empty()).then_some(self.message.as_str()))
            .or_else(|| {
                self.meter["error"].as_str().filter(|e| {
                    self.recording
                        && !e.is_empty()
                        && Some(*e) != self.ui.dismissed_meter_error.as_deref()
                })
            });
        if let Some(text) = warning.or(self.ui.notice) {
            let (bg, fg, border) = if warning.is_none() {
                (c.soft, c.text, c.accent)
            } else if self.prefs.light {
                (0xffe6e8, 0x85182a, 0xd63149)
            } else {
                (0x481e2d, 0xffdce2, 0xff657c)
            };
            lines = lines.child(
                row()
                    .id("meeting-notice")
                    .test_support()
                    .mt(px(6.))
                    .pl(px(11.))
                    .pr(px(3.))
                    .gap(px(6.))
                    .rounded(px(8.))
                    .border_l_2()
                    .border_color(rgb(border))
                    .bg(rgb(bg))
                    .text_color(rgb(fg))
                    .child(
                        div()
                            .id("notice-text")
                            .max_h(px(92.))
                            .overflow_y_scroll()
                            .flex_1()
                            .py(px(7.))
                            .child(text.to_owned()),
                    )
                    .child(self.button("dismiss", "×", false, cx).text_color(rgb(fg))),
            );
        }
        lines
    }
}
