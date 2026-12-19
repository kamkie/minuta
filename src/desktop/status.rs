//! Status messages are derived from active work so a rejected close never leaves
//! a stale recording warning over a saved meeting.
use super::{
    view::{clock, column, row},
    *,
};
use gpui_kit::component::spinner::Spinner;

impl Desktop {
    pub(super) fn waiting_for_mic(&self) -> bool {
        self.recording
            && !self.paused
            && self.busy.is_none()
            && self.devices.active[0].is_some()
            && self.meter["mic_signal"] == false
    }

    pub(super) fn idle(&self) -> bool {
        !self.recording && !self.working()
    }
    pub(super) fn working(&self) -> bool {
        self.busy.is_some() || !self.streams.is_empty() || self.session.finishing
    }
    pub(super) fn phase(&self) -> Option<&'static str> {
        if self.session.stopping {
            return Some(tr(
                "Stopping recording and saving audio…",
                "Kończę nagrywanie i zapisuję dźwięk…",
            ));
        }
        if let Some(busy) = self.busy {
            return Some(busy);
        }
        Some(match self.streams.keys().next().copied() {
            Some("memory") => tr("Analyzing the conversation…", "Analizuję rozmowę…"),
            Some("hint") if self.session.finishing => {
                tr("Checking open topics…", "Sprawdzam otwarte tematy…")
            }
            Some("hint") => tr("Preparing hints…", "Przygotowuję podpowiedzi…"),
            Some("ask") => t("Preparing an answer…"),
            Some("final") => tr(
                "Preparing full meeting notes…",
                "Przygotowuję pełną notatkę ze spotkania…",
            ),
            _ if self.session.finishing => tr("Finishing the save…", "Kończę zapisywanie…"),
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
        if self.recording && !self.session.stopping {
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
        let c = cx.theme().colors;
        let mut lines = column().flex_shrink_0().gap_1p5();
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
                    .gap_2p5()
                    .mt_2()
                    .px_3()
                    .py_2()
                    .bg(c.secondary)
                    .rounded_lg()
                    .text_color(c.primary)
                    .child(Spinner::new().with_size(px(15.)).color(c.primary))
                    .child(div().flex_1().child(stage))
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_xs()
                            .child(format!("{progress}{time}")),
                    ),
            );
        }
        if self.waiting_for_mic() {
            lines = lines.child(
                row()
                    .id("waiting-for-mic")
                    .test_support()
                    .mt_2()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .bg(c.danger.opacity(0.15))
                    .child(Spinner::new().with_size(px(16.)).color(c.danger))
                    .child(div().flex_1().child(t(
                        "No microphone signal yet. Check that your microphone is on.",
                    ))),
            );
        }
        let warning = self
            .close_warning()
            .or_else(|| (!self.message.is_empty()).then_some(self.message.as_str()))
            .or_else(|| {
                self.meter["error"].as_str().filter(|e| {
                    self.recording
                        && !e.is_empty()
                        && Some(*e) != self.session.dismissed_meter_error.as_deref()
                })
            });
        if let Some(text) = warning.or(self.ui.notice) {
            let (bg, fg, border) = if warning.is_none() {
                (c.secondary, c.foreground, c.primary)
            } else {
                (c.danger.opacity(0.15), c.foreground, c.danger)
            };
            lines = lines.child(
                row()
                    .id("meeting-notice")
                    .test_support()
                    .mt_1p5()
                    .pl_3()
                    .pr_1()
                    .gap_1p5()
                    .rounded_lg()
                    .border_l_2()
                    .border_color(border)
                    .bg(bg)
                    .text_color(fg)
                    .child(
                        div()
                            .id("notice-text")
                            .max_h(px(92.))
                            .overflow_y_scroll()
                            .flex_1()
                            .py_2()
                            .child(text.to_owned()),
                    )
                    .child(self.button(A::Dismiss, "×", cx).text_color(fg)),
            );
        }
        lines
    }
}
