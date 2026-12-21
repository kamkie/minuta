use super::view::{column, heading, row};
use super::*;

pub(super) fn name(p: Page) -> &'static str {
    if p == Page::Speaker {
        return tr("Transcript actions", "Akcje wypowiedzi");
    }
    if p == Page::Merge {
        return tr("Merge topics", "Połącz tematy");
    }
    t(match p {
        Page::Ask => "Questions",
        Page::Topics => "Topics",
        Page::Models => "Models and account",
        Page::Audio => "Audio",
        Page::Prompts => "Prompts",
        Page::Costs => "Costs and response times",
        Page::Keys => "Accounts",
        Page::Language => "Languages and vocabulary",
        Page::History => "Hint history",

        Page::Locale => "Interface language",
        Page::Update => "Updates",
        Page::Tools => "Test Teams",
        _ => "Minuta",
    })
}
pub(super) fn profile(id: &str) -> &'static str {
    t(match id {
        "personal" => "Personal",
        "work" => "Work",
        _ => "Choose an account",
    })
}
impl Desktop {
    fn teams_panel(&self, cx: &Context<Self>) -> Div {
        let mut d=column().gap_2p5().flex_shrink_0().child(t("Local · USD 0")).child(self.small(t("Open the transcript in Teams and keep the meeting window visible. Compare these entries with the ones in Teams.")));
        if let Some(info) = &self.probe {
            d = d.child(self.small(match info["muted"].as_bool() {
                Some(true) => tr("Teams muted", "Teams wyciszone"),
                Some(false) => tr("Teams live", "Teams · Mikrofon włączony"),
                None => tr("Teams mic unavailable", "Brak stanu mikrofonu Teams"),
            }));
            let (status, note) = match info["status"].as_str().unwrap_or_default() {
                "starting" => (t("Checking Teams…"), t("")),
                "no_window" => (
                    t("No visible Teams window"),
                    t("Open Teams for desktop and restore the meeting window."),
                ),
                "no_call" => (
                    t("Teams is visible, but no meeting was found"),
                    t("Check that the meeting window and Leave button are visible."),
                ),
                "no_panel" => (
                    t("Transcript panel not found"),
                    t("Choose “Show transcript” in the meeting window."),
                ),
                "empty" => (
                    t("Panel visible · no speech"),
                    t("Wait for the first words to appear in the panel."),
                ),
                "unrecognized" => (
                    t("Panel visible · no match"),
                    t(
                        "Could not identify a name and a turn. Check that both are visible in Teams.",
                    ),
                ),
                "active" => (t("Panel visible · latest speaker"), t("")),
                "stale" => (
                    t("Panel visible · no new speech"),
                    t("Latest entries below. Waiting for new data."),
                ),
                "ambiguous" => (
                    t("Multiple panels open"),
                    t("Leave the transcript visible in just one meeting."),
                ),
                _ => (
                    t("UI Automation read error"),
                    t("Check whether Teams is responding."),
                ),
            };
            let rows = info["rows"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            d = d
                .child(div().font_weight(FontWeight::BOLD).child(status))
                .child(self.small(format!(
                    "{}{}",
                    t("Visible windows · "),
                    info["windows"].as_u64().unwrap_or_default()
                )));
            if info["status"] == "active" {
                if let Some(last) = rows.last() {
                    d = d.child(last["name"].as_str().unwrap_or_default().to_owned());
                }
            } else {
                d = d.child(note)
            }
            let age = if rows.is_empty() {
                String::new()
            } else {
                format!(
                    "{}{}{}",
                    t("Last change "),
                    info["age_ms"].as_u64().unwrap_or_default() / 1000,
                    t(" s ago · ")
                )
            };
            d = d
                .child(self.small(format!(
                    "{age}{}{}{}",
                    t("Read "),
                    info["read_ms"].as_u64().unwrap_or_default() / 1000,
                    t(" s ago")
                )))
                .child(heading(t("Recent entries"), cx.theme().muted_foreground));
            if rows.is_empty() {
                d = d.child(self.small(t("Waiting for Teams data.")));
            }
            for r in rows.iter().rev() {
                d = d
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                        "{}  {}",
                        r["name"].as_str().unwrap_or_default(),
                        r["time"].as_str().unwrap_or_default()
                    )))
                    .child(r["text"].as_str().unwrap_or_default().to_owned());
            }
            d = d.child(self.field("phrase", t("Check speaker match")));
            if !self.get("phrase", cx).trim().is_empty() {
                d = d.child(
                    info["matched"]
                        .as_str()
                        .map(|name| format!("{}{name}", t("Match · ")))
                        .unwrap_or_else(|| t("No reliable match · Others").into()),
                );
            }
        }
        d.child(self.button(A::Close, t("End test"), cx).primary())
    }
    fn body(&self, p: Page, cx: &Context<Self>) -> Div {
        let mut d = column().gap_2p5().flex_shrink_0();
        match p {
            Page::Merge => self.merge_dialog(cx),
            Page::Audio => self.audio(cx),
            Page::Language => self.terms(cx),
            Page::Models => self.models_panel(cx),
            Page::Prompts => self.prompts(cx),
            Page::Costs => self.costs(cx),
            Page::Topics => self.topics_view(cx),
            Page::Keys => self.keys(cx),
            Page::Speaker
                if self
                    .speaker_target
                    .as_ref()
                    .is_some_and(|(_, line)| live::local(actions::split_line(line).1)) =>
            {
                let lang = crate::i18n::current();
                let mut panel = d.child(self.small(tr(
                    "Change attribution only. No command will run.",
                    "Zmień oznaczenie wypowiedzi. Polecenie nie zostanie wykonane.",
                )));
                for label in ["Ja", live::MUTED, live::COMMAND] {
                    panel = panel.child(self.button(A::MicLabel(label), lang.speaker(label), cx));
                }
                panel
                    .child(self.turn_actions(cx))
                    .child(self.button(A::Close, t("Cancel"), cx))
            }
            Page::Speaker => d
                .child(
                    self.speaker_target
                        .as_ref()
                        .map(|(_, s)| crate::i18n::current().transcript(s))
                        .unwrap_or_default(),
                )
                .child(self.field("speaker", t("Speaker")))
                .child(self.turn_actions(cx))
                .child(
                    row()
                        .justify_end()
                        .gap_1p5()
                        .child(self.button(A::Unknown, t("Others"), cx))
                        .child(self.button(A::Close, t("Cancel"), cx))
                        .child(self.button(A::Speaker, t("Save"), cx).primary()),
                )
                .child(
                    self.button(
                        A::Channel,
                        t("Apply to all computer audio (1:1), keeping manual edits"),
                        cx,
                    )
                    .h_auto()
                    .py_2(),
                ),
            Page::Locale => d
                .child(self.small(tr(
                    "Your transcription languages will stay the same.",
                    "Języki transkrypcji pozostaną bez zmian.",
                )))
                .child(
                    row()
                        .gap_2()
                        .child(
                            self.button(A::Locale(false), "English", cx)
                                .when(!self.prefs.polish, |b| b.primary()),
                        )
                        .child(
                            self.button(A::Locale(true), "Polski", cx)
                                .when(self.prefs.polish, |b| b.primary()),
                        ),
                ),
            Page::History => self.hint_history(cx),
            Page::Tools => self.teams_panel(cx),
            Page::Update => {
                d = d.child(crate::WINDOW_TITLE);
                if let Some(version) = self.update["available"].as_str() {
                    d = d.child(format!("{}{}", t("Available "), version)).child(
                        self.button(A::Install, t("Update and restart"), cx)
                            .primary(),
                    );
                } else if let Some(error) = self.update["error"].as_str() {
                    d = d.child(error.to_string());
                } else {
                    d = d.child(t(
                        "You’re up to date. Minuta checks GitHub at startup and every 6 hours.",
                    ));
                }
                d.child(
                    row()
                        .gap_2p5()
                        .child(self.button(A::Check, t("Check again"), cx))
                        .child(self.button(A::Releases, t("GitHub releases"), cx)),
                )
            }
            _ => d,
        }
    }
    pub(super) fn open_modal(&mut self, p: Page, w: &mut Window, cx: &mut Context<Self>) {
        self.ui.modal = Some(p);
        let view = cx.entity();
        w.open_dialog(cx, move |dialog, w, cx| {
            view.update(cx, |v, cx| {
                let locked = p == Page::Update && v.busy.is_some();
                let width = if matches!(p, Page::History | Page::Tools) {
                    625.
                } else {
                    460.
                };
                dialog
                    .title(name(p))
                    .centered()
                    .w(px(width).min(w.viewport_size().width - px(40.)))
                    .overlay_closable(false)
                    .keyboard(!locked)
                    .close_button(!locked)
                    .on_close(cx.listener(|v, _, w, cx| {
                        v.modal_closed(w, cx);
                        cx.notify()
                    }))
                    .child(v.status(cx))
                    .child(
                        column()
                            .id("dialog-body")
                            .max_h(w.viewport_size().height - px(160.))
                            .capture_key_down(cx.listener(|v, e: &KeyDownEvent, w, cx| {
                                if e.keystroke.key == "enter" {
                                    v.hotkey(e, w, cx)
                                }
                            }))
                            .child(v.body(p, cx))
                            .overflow_y_scrollbar(),
                    )
            })
        });
        self.navigate(p, w, cx);
    }

    pub(super) fn dock(&self, height: f32, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let mut dock = column().w_full().h_full().flex_shrink_0().bg(c.popover);
        let panels = self
            .ui
            .panels
            .iter()
            .copied()
            .filter(|p| self.ui.visible(*p))
            .collect::<Vec<_>>();
        let mut sections = vec![];
        for p in panels.iter().copied() {
            let mut header = row()
                .flex_shrink_0()
                .h(px(44.))
                .border_b_1()
                .border_color(c.border)
                .mb_2p5()
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name(p)),
                );
            if p == Page::Prompts {
                let cadence = |field| match self.get(field, cx).parse::<u64>().unwrap_or_default() {
                    0 => tr("manual", "ręcznie").to_string(),
                    n if n.is_multiple_of(60) => format!("{} min", n / 60),
                    n => format!("{n} s"),
                };
                header = header.child(self.small(cadence("hint_seconds")));
            }
            if p == Page::Ask && self.ui.panels.len() == 2 {
                header = header.child(self.button(
                    A::Zoom,
                    if self.ui.zoom {
                        t("Show second panel")
                    } else {
                        t("Questions only")
                    },
                    cx,
                ));
            }
            header = header.child(
                self.button(A::ClosePanel(p), "×", cx)
                    .text_size(px(17.))
                    .text_color(c.muted_foreground),
            );
            let mut section = column().px_3p5().pb_2p5().child(header);
            if p == Page::Ask {
                section = section.child(self.qa(cx));
            } else {
                section = section.child(
                    column()
                        .id(SharedString::from(format!("body-{p:?}")))
                        .flex_1()
                        .child(self.body(p, cx))
                        .overflow_y_scrollbar(),
                );
            }
            sections.push(section.w_full().h_full());
        }
        if let Some(last) = sections.pop() {
            dock = if let Some(first) = sections.pop() {
                dock.child(self.split(
                    Split::Tools,
                    164. + (height - 328.) * self.ui.tool_share,
                    first,
                    last,
                    cx,
                ))
            } else {
                dock.child(last)
            };
        }
        dock
    }
}
