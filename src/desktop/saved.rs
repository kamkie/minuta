//! The two rows above a saved meeting: its header, then the tabs and the cost.
use super::{
    store::CodexThread,
    view::{DECK_BUTTON, icon, row},
    *,
};
use gpui_kit::component::tab::{Tab as PageTab, TabBar};

/// Height of the first row.
const HEADER: f32 = 40.;
/// Space between the rows.
const GAP: f32 = 6.;

/// What fits in the header beside a readable title.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Fit {
    /// Start and length beside the title.
    meta: bool,
    /// "Open in Codex" instead of "Codex".
    codex: bool,
    resume: bool,
    /// Both themes instead of only the one to switch to.
    themes: bool,
    /// Keep the actions beside an open title field.
    actions: bool,
}

impl Fit {
    fn new(width: f32, thread: bool, editing: bool) -> Self {
        Self {
            meta: width >= if thread { 720. } else { 600. },
            codex: width >= 720.,
            resume: width >= 480.,
            themes: width >= 400.,
            actions: !editing || width >= 860.,
        }
    }
}

/// "2026-12-30 19:56 · 6m 59s". The length has units, so it cannot pass for a time.
fn started(id: &str, ms: u64) -> String {
    let length = resources::duration(ms);
    chrono::NaiveDateTime::parse_from_str(id, "%Y%m%d%H%M%S%3f").map_or(length.clone(), |at| {
        format!(
            "{} · {length}",
            at.format(tr("%Y-%m-%d %H:%M", "%d.%m.%Y %H:%M"))
        )
    })
}

/// Remove structural note-layer markers from a candidate title string.
pub(super) fn strip_note_markers(text: &str) -> String {
    text.replace(store::NOTE_MARKER, " ")
        .replace(store::DETAIL_MARKER, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Lines of the note that could serve as a title. The layer markers are not text.
pub(super) fn title_ideas(summary: &str) -> Vec<String> {
    summary
        .replace(store::NOTE_MARKER, "\n")
        .replace(store::DETAIL_MARKER, "\n")
        .lines()
        .map(|l| l.trim_matches([' ', '-', '*', '_', '.']))
        .filter(|s| !s.starts_with('#') && (8..=90).contains(&s.chars().count()))
        .take(4)
        .map(str::to_owned)
        .collect()
}

fn split_actions(open: Button, copy: Button, cx: &Context<Desktop>) -> Div {
    let border = cx.theme().colors.border;
    row()
        .h(px(DECK_BUTTON))
        .flex_shrink_0()
        .rounded_md()
        .border_1()
        .border_color(border)
        .overflow_hidden()
        .child(open.rounded_none().h_full())
        .child(div().w(px(1.)).h_full().bg(border))
        .child(copy.rounded_none().h_full())
}

impl Desktop {
    pub(super) fn saved_header(
        &self,
        width: f32,
        sidebar: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let editing = self.session.rename;
        let thread = self.saved_thread();
        let fit = Fit::new(width, thread.is_some(), editing);
        let bar = row()
            .id("saved-header")
            .test_support()
            .h(px(HEADER))
            .flex_shrink_0()
            .gap(px(if width < 720. { 3. } else { 8. }))
            .child(self.sidebar_button(sidebar, cx));
        let bar = if editing {
            bar.child(self.title_editor(width, cx))
        } else {
            bar.child(self.saved_title(width, fit, cx))
        };
        let copy = self.copy_path(cx);
        let bar = if fit.actions {
            let folder = self
                .control(A::Folder, t("Meeting files"), false, true, cx)
                .px_1p5()
                .child(icon(Glyph::Folder, 16., cx));
            bar.child(
                split_actions(folder, copy, cx)
                    .id("meeting-files")
                    .test_support(),
            )
            .children(thread.map(|t| self.thread_controls(t, fit.codex, cx)))
            .child(self.resume_button(fit.resume, cx))
        } else {
            // The compact title editor keeps only the path shortcut.
            bar.child(copy)
        };
        bar.child(self.theme_switch(fit.themes, cx))
    }

    fn saved_title(&self, width: f32, fit: Fit, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let title = self.meeting_heading(cx);
        let meta = started(self.id.as_deref().unwrap_or_default(), self.ms());
        let help = format!("{title}\n{meta}\n{}", t("Rename meeting"));
        row()
            .flex_1()
            .min_w_0()
            .gap_1p5()
            .child(
                self.control(A::EditTitle, title.clone(), false, self.idle(), cx)
                    .tooltip(help)
                    .flex_shrink(1.)
                    .min_w_0()
                    .h(px(DECK_BUTTON))
                    .px_1p5()
                    .rounded_md()
                    .child(
                        row()
                            .min_w_0()
                            .gap_1p5()
                            .child(
                                div()
                                    .id("toolbar-title")
                                    .test_support()
                                    .aria_label(title.clone())
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(if width <= 680. { 15. } else { 18. }))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c.foreground)
                                    .child(title),
                            )
                            .when(width >= 480., |d| {
                                d.child(icon(Glyph::Pencil, 12., cx).opacity(0.7))
                            }),
                    ),
            )
            .when(fit.meta, |d| {
                d.child(
                    div()
                        .id("meeting-meta")
                        .test_support()
                        .aria_label(meta.clone())
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(c.muted_foreground)
                        .child(meta),
                )
            })
    }

    fn title_editor(&self, width: f32, cx: &Context<Self>) -> impl IntoElement + use<> {
        row()
            .id("title-editor")
            .test_support()
            .flex_1()
            .min_w_0()
            .gap_1p5()
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.fields["title_edit"])
                        .id("title_edit")
                        .h(px(DECK_BUTTON))
                        .aria_label(t("Meeting title")),
                ),
            )
            .when(
                !self.session.suggested.is_empty() || !self.summary.is_empty(),
                |d| {
                    d.child(
                        self.control(A::SuggestTitle, t("Suggest another title"), false, true, cx)
                            .rounded_md()
                            .h(px(DECK_BUTTON))
                            .px_1p5()
                            .child(icon(Glyph::Sparkles, 16., cx)),
                    )
                },
            )
            .child(
                self.button(A::Rename, t("Save"), cx)
                    .disabled(!self.idle())
                    .primary()
                    .rounded_md()
                    .h(px(DECK_BUTTON)),
            )
            .child(
                self.control(A::CancelTitle, t("Cancel"), false, true, cx)
                    .rounded_md()
                    .h(px(DECK_BUTTON))
                    // A narrow header leaves the space to the title.
                    .map(|b| {
                        if width < 480. {
                            b.px_1p5().child(icon(Glyph::X, 16., cx))
                        } else {
                            b.child(t("Cancel"))
                        }
                    }),
            )
    }

    fn resume_button(&self, label: bool, cx: &Context<Self>) -> Button {
        let c = cx.theme().colors;
        self.control(A::Start, t("Resume"), false, self.idle(), cx)
            .primary()
            .rounded_md()
            .h(px(DECK_BUTTON))
            .px(px(if label { 10. } else { 7. }))
            .child(icon(Glyph::Play, 14., cx).text_color(c.button_primary_foreground))
            .when(label, |b| b.child(t("Resume")))
    }

    /// The Codex thread to offer. A private meeting stays out of Codex.
    pub(super) fn saved_thread(&self) -> Option<&CodexThread> {
        self.session
            .codex_thread
            .as_ref()
            .filter(|_| !self.private_meeting())
    }

    /// Continue the saved meeting in Codex Desktop.
    fn thread_controls(
        &self,
        CodexThread { id, .. }: &CodexThread,
        full: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let ready = !self.session.handing_off;
        let thread = format!("{} · {id}", t("Codex thread"));
        let half = |id: A, label: &'static str, enabled| {
            self.control(id, t(label), false, enabled, cx)
                .tooltip(format!("{}\n{thread}", t(label)))
        };
        split_actions(
            half(A::OpenThread, "Open in Codex", ready)
                .px_2()
                .child(if full { t("Open in Codex") } else { "Codex" }),
            half(A::CopyThread, "Copy thread ID", true)
                .px_1p5()
                .child(icon(Glyph::Copy, 14., cx)),
            cx,
        )
        .id("codex-thread")
        .test_support()
        .aria_label(thread)
    }

    /// The total, with the four cost buckets on hover and the full costs on click.
    fn cost_pill(&self, width: f32, height: f32, cx: &Context<Self>) -> Option<Button> {
        let costs = &self.meter["costs"];
        if !costs.is_object() {
            return None;
        }
        let c = cx.theme().colors;
        let (total, hit) = super::billing::totals(costs);
        let details = super::billing::meeting_metrics(costs, self.ms())
            .iter()
            .map(|(name, value)| format!("{name}  {value}"))
            .collect::<Vec<_>>()
            .join("\n");
        let label = format!(
            "{} · {}",
            t("Costs and response times"),
            super::billing::summary(costs)
        );
        let shown = self.ui.visible(Page::Costs) && self.ui.bill;
        Some(
            self.control(A::Bill, label, shown, true, cx)
                .tooltip(details)
                .rounded_md()
                .h(px(height))
                .px_2()
                .mx_1()
                .border_1()
                .border_color(c.border)
                .when(!shown, |b| b.bg(c.popover))
                .text_xs()
                .child(
                    row()
                        .gap_1()
                        .font_family("Consolas")
                        .child(
                            div()
                                .id("bill-total")
                                .test_support()
                                .aria_label(total.clone())
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(total),
                        )
                        .when_some(hit.filter(|_| width >= 600.), |d, hit| {
                            d.child(div().text_color(c.muted_foreground).child("·"))
                                .child(
                                    div()
                                        .id("bill-cache")
                                        .test_support()
                                        .aria_label(hit.clone())
                                        .text_color(c.success)
                                        .child(hit),
                                )
                        })
                        .child(icon(Glyph::ChevronDown, 12., cx)),
                ),
        )
    }

    pub(super) fn saved_tabs(
        &self,
        width: f32,
        compact: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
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
        let pill = self.cost_pill(width, if compact { 20. } else { 26. }, cx);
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
        // The suffix stays pinned to the right edge while the tabs scroll.
        div()
            .id("saved-tab-row")
            .test_support()
            .flex_shrink_0()
            .w_full()
            .mt(px(GAP))
            .child(tabs.when_some(pill, |bar, pill| bar.suffix(pill)))
    }
}

#[cfg(test)]
mod tests;
