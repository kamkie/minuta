//! Status messages are derived from active work so a rejected close never leaves
//! a stale recording warning over a saved meeting.
use super::{
    view::{clock, column, row},
    *,
};
use gpui_kit::component::spinner::Spinner;

const NOTICE_SECS: f32 = 15.;
impl Workspace {
    pub(super) fn confirm(&mut self, text: &'static str) {
        self.command_notice = false;
        self.notice = Some(text);
        self.notice_start = None;
    }
}
impl Desktop {
    pub(super) fn expire_notice(&mut self, now: Instant, cx: &mut Context<Self>) {
        if self.ui.notice.is_some() {
            let at = *self.ui.notice_start.get_or_insert(now);
            if now.saturating_duration_since(at).as_secs_f32() >= NOTICE_SECS {
                self.ui.notice = None;
                self.ui.notice_start = None;
            }
            cx.notify();
        } else {
            self.ui.notice_start = None;
        }
    }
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
        self.busy.is_some()
            || !self.streams.is_empty()
            || self.session.finishing
            || self.session.drafts.refining
            || self.session.handing_off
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
            Some("memory") if self.agent().is_some() => tr(
                "Astra Agent · Updating note…",
                "Astra Agent · Aktualizuję notatkę…",
            ),
            Some("memory") if self.session.drafts.listener.is_some() => tr(
                "Astra Live · Updating note…",
                "Astra Live · Aktualizuję notatkę…",
            ),
            Some("memory") => tr("Analyzing the conversation…", "Analizuję rozmowę…"),
            Some("ask") => t("Preparing an answer…"),
            Some("final") => tr(
                "Preparing full meeting notes…",
                "Przygotowuję pełną notatkę ze spotkania…",
            ),
            _ if self.session.finishing => tr("Finishing the save…", "Kończę zapisywanie…"),
            _ if self.session.handing_off => tr(
                "Note saved. Preparing the Codex thread…",
                "Notatka zapisana. Przygotowuję wątek Codex…",
            ),
            _ if self.session.drafts.refining => tr(
                "Refining transcript speaker labels…",
                "Doprecyzowuję oznaczenia mówców w transkrypcji…",
            ),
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
        let inline = self.ui.command_notice
            && (self.ui.visible(Page::Ask)
                || (!self.recording && self.session.tab == Tab::Questions));
        lines.child(self.notice_view(warning, !inline, cx))
    }

    pub(super) fn notice_view(
        &self,
        warning: Option<&str>,
        include: bool,
        cx: &Context<Self>,
    ) -> Div {
        let c = cx.theme().colors;
        let mut lines = column().w_full().min_w_0().flex_shrink_0();
        if let Some(text) = warning.or(self.ui.notice.filter(|_| include)) {
            let (bg, fg, border) = if warning.is_none() {
                (c.secondary, c.foreground, c.primary)
            } else {
                (
                    c.popover.blend(c.danger.opacity(0.15)),
                    c.foreground,
                    c.danger,
                )
            };
            lines = lines.child(
                row()
                    .id("meeting-notice")
                    .min_w_0()
                    .w_full()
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
                            .min_w_0()
                            .whitespace_normal()
                            .max_h(px(92.))
                            .overflow_y_scroll()
                            .flex_1()
                            .py_2()
                            .child(text.to_owned()),
                    )
                    .child(if warning.is_none() {
                        let elapsed = self
                            .ui
                            .notice_start
                            .map_or(0., |at| at.elapsed().as_secs_f32());
                        self.control(A::Dismiss, tr("Dismiss", "Zamknij"), false, true, cx)
                            .size(px(30.))
                            .flex_shrink_0()
                            .p_0()
                            .child(
                                gpui_kit::component::progress::ProgressCircle::new("notice-time")
                                    .with_size(px(30.))
                                    .color(c.primary)
                                    .value(100. * (1. - elapsed / NOTICE_SECS).max(0.))
                                    .child("×"),
                            )
                    } else {
                        self.button(A::Dismiss, "×", cx).text_color(fg)
                    }),
            );
        }
        lines
    }
}
