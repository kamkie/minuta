//! Shared recording surface. Manual text, topic evidence and generated
//! Markdown keep their existing storage and refresh lifecycles.
use super::view::{column, heading, icon, row};
use super::*;
use gpui_kit::component::text::TextView;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NotesSection {
    Personal,
    Topics,
    Highlights,
    Goal,
}

pub(super) struct NotesView {
    personal_closed: bool,
    topics_closed: bool,
    highlights_closed: bool,
    goal_open: bool,
    scroll: ScrollHandle,
    editor: ScrollAnchor,
    pub selected: ScrollAnchor,
}
impl Default for NotesView {
    fn default() -> Self {
        let scroll = ScrollHandle::default();
        Self {
            personal_closed: false,
            topics_closed: false,
            highlights_closed: false,
            goal_open: false,
            editor: ScrollAnchor::for_handle(scroll.clone()),
            selected: ScrollAnchor::for_handle(scroll.clone()),
            scroll,
        }
    }
}
impl Workspace {
    pub fn start_notes(&mut self) {
        let goal_visible = self.visible(Page::Topics);
        if self.panels.contains(&Page::Topics) {
            self.remove(Page::Topics);
        }
        self.notes = NotesView::default();
        self.folded = false;
        self.notes.goal_open = goal_visible || self.goal || self.references;
        if self.notes.goal_open || self.add_topic {
            self.no_notes = false;
            self.folded = false;
        }
    }
}

fn bullet(line: &str) -> Option<&str> {
    ["- ", "* ", "+ ", "• "]
        .iter()
        .find_map(|p| line.strip_prefix(p))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

// Flat lists can share rows with topics. Retain the original Markdown
// renderer for custom layouts such as tables, nested lists and code.
fn tracked(item: &str, topics: &[store::Topic]) -> bool {
    topics.iter().any(|topic| {
        topic.title.trim() == item
            || topic.detail.trim() == item
            || topic.fields.get("known").and_then(Value::as_str) == Some(item)
            || topic
                .fields
                .get("gaps")
                .and_then(Value::as_array)
                .is_some_and(|g| g.iter().any(|v| v == item))
    })
}

fn highlights<'a>(
    text: &'a str,
    topics: &[store::Topic],
) -> Option<Vec<(usize, Option<&'a str>, &'a str)>> {
    let mut group = None;
    let mut heading_pending = false;
    let mut rows = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let heading = line.trim_start_matches('#');
        let label = if heading.len() < line.len() {
            heading.strip_prefix(' ')
        } else {
            line.strip_prefix("**").and_then(|s| s.strip_suffix("**"))
        };
        if let Some(label) = label {
            if heading_pending || label.trim().is_empty() {
                return None;
            }
            heading_pending = true;
            group = Some(label.trim());
            continue;
        }
        let item = bullet(line)?;
        heading_pending = false;
        if tracked(item, topics) {
            continue;
        }
        rows.push((index, group.take(), item));
    }
    (!heading_pending).then_some(rows)
}

// GPUI runs frame callbacks before drawing. Give a newly opened panel
// one layout pass so the anchor points at the new card or input.
fn reveal_after_layout(w: &Window, anchor: ScrollAnchor) {
    w.on_next_frame(move |w, cx| {
        anchor.scroll_to(w, cx);
        w.on_next_frame(|w, _| w.refresh());
    });
}

impl Desktop {
    pub(super) fn toggle_notes(
        &mut self,
        section: NotesSection,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.ui.notes;
        let toggle = match section {
            NotesSection::Personal => &mut state.personal_closed,
            NotesSection::Topics => {
                if !state.topics_closed {
                    self.ui.add_topic = false;
                }
                &mut state.topics_closed
            }
            NotesSection::Highlights => &mut state.highlights_closed,
            NotesSection::Goal => &mut state.goal_open,
        };
        *toggle = !*toggle;
        if section == NotesSection::Goal {
            self.ui.folded = false;
            state.scroll.set_offset(Default::default());
        }
        if section == NotesSection::Personal && !*toggle {
            self.areas["manual"].update(cx, |v, cx| v.focus(w, cx));
        }
    }
    pub(super) fn reveal_topic(&mut self, i: usize, w: &Window) {
        self.ui.no_notes = false;
        self.ui.folded = false;
        self.ui.notes.topics_closed = false;
        self.session.selected = Some(i);
        if let Some(item) = self.topics.topics.get(i) {
            match item.status {
                store::TopicStatus::Deferred => self.session.expanded[0] = true,
                store::TopicStatus::Covered => self.session.expanded[1] = true,
                _ => {}
            }
        }
        reveal_after_layout(w, self.ui.notes.selected.clone());
    }
    pub(super) fn edit_topic(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.recording {
            self.ui.notes.topics_closed = false;
            reveal_after_layout(w, self.ui.notes.editor.clone());
        }
        self.fields["topic"].update(cx, |e, cx| e.focus(w, cx));
    }
    pub(super) fn track_note(&mut self, action: A, w: &mut Window, cx: &mut Context<Self>) {
        if !self.recording || self.session.stopping {
            return;
        }
        if self.get("topic", cx).trim().is_empty() {
            let draft = match action {
                A::TrackNote => {
                    let editor = self.areas["manual"].read(cx);
                    let text = editor.value().to_string();
                    let mut range = editor.selected_range();
                    if range.is_empty() {
                        let at = editor.cursor();
                        range.start = text[..at].rfind('\n').map_or(0, |p| p + 1);
                        range.end = text[at..].find('\n').map_or(text.len(), |p| at + p);
                    }
                    text[range].split_whitespace().collect::<Vec<_>>().join(" ")
                }
                A::TrackItem(i) => self
                    .topics
                    .highlights
                    .get(i)
                    .map(|h| h.text.clone())
                    .unwrap_or_default(),
                A::TrackHighlight(i) => self
                    .summary
                    .lines()
                    .nth(i)
                    .and_then(bullet)
                    .unwrap_or_default()
                    .into(),
                _ => return,
            };
            self.set("topic", draft, w, cx);
        }
        self.ui.add_topic = true;
        self.edit_topic(w, cx);
    }

    fn note_section(
        &self,
        id: NotesSection,
        title: String,
        closed: bool,
        cx: &Context<Self>,
    ) -> Div {
        let c = cx.theme().colors;
        row()
            .gap_1()
            .flex_shrink_0()
            .flex_wrap()
            .child(
                self.control(A::ToggleNotes(id), title.clone(), false, true, cx)
                    .px_0()
                    .child(
                        row()
                            .gap_1p5()
                            .child(icon(
                                if closed {
                                    Glyph::ChevronDown
                                } else {
                                    Glyph::ChevronUp
                                },
                                14.,
                                cx,
                            ))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(title)),
                    ),
            )
            .child(div().flex_1().h(px(1.)).bg(c.border))
    }

    pub(super) fn badge(kind: store::Kind, cx: &App) -> Div {
        use store::Kind::*;
        let label = match kind {
            Decision => tr("Decision", "Decyzja"),
            Action => tr("Action", "Zadanie"),
            Question => tr("Question", "Pytanie"),
            Deferred => tr("Deferred", "Odłożone"),
            Observation => tr("Observation", "Obserwacja"),
        };
        let c = cx.theme().colors;
        div()
            .flex_shrink_0()
            .bg(c.secondary)
            .text_color(c.primary)
            .rounded_md()
            .px_1p5()
            .py_0p5()
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(label)
    }

    pub(super) fn board_items(&self, cx: &Context<Self>) -> Div {
        let mut d = column().gap_1p5().flex_shrink_0();
        let notes = self.get("manual", cx);
        for (i, h) in self.topics.highlights.iter().enumerate() {
            if conversation::duplicates_note(&h.text, &notes)
                || tracked(&h.text, &self.topics.topics)
            {
                continue;
            }
            let mut line = row()
                .items_start()
                .gap_1()
                .child(Self::badge(h.kind, cx))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .whitespace_normal()
                        .child(h.text.clone()),
                );
            if self.recording {
                line = line.child(
                    self.control(
                        A::TrackItem(i),
                        tr("Track as topic", "Dodaj jako temat"),
                        false,
                        true,
                        cx,
                    )
                    .size(px(24.))
                    .p_0()
                    .child("＋"),
                );
            }
            let details = [&h.owner, &h.deadline]
                .into_iter()
                .map(String::as_str)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            d = d.child(
                column()
                    .id(("board-item", i))
                    .test_support()
                    .flex_shrink_0()
                    .child(line)
                    .when(!details.is_empty(), |el| el.child(self.small(details))),
            );
        }
        d
    }

    fn highlights_view(&self, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let mut d = column().gap_1().flex_shrink_0();
        if !self.topics.highlights.is_empty() {
            return self.board_items(cx);
        }
        let text = self.summary.as_str();
        if text.is_empty() {
            return d.child(self.small(t("Decisions, tasks and open questions will appear here.")));
        }
        let Some(items) = highlights(text, &self.topics.topics) else {
            return d.child(TextView::markdown("notes", text.to_owned()));
        };
        if items.is_empty() {
            return d.child(self.small(tr(
                "Already tracked in topics.",
                "Te punkty są już w tematach.",
            )));
        }
        let manual = self.get("manual", cx);
        for (i, label, item) in items {
            if conversation::duplicates_note(item, &manual) {
                continue;
            }
            if let Some(label) = label {
                d = d.child(heading(label, c.muted_foreground).mt_1());
            }
            d = d.child(
                row()
                    .gap_1()
                    .items_start()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(TextView::markdown(("highlight", i), item.to_owned())),
                    )
                    .child(
                        self.control(
                            A::TrackHighlight(i),
                            tr("Track as topic", "Dodaj jako temat"),
                            false,
                            true,
                            cx,
                        )
                        .size(px(24.))
                        .p_0()
                        .child("＋"),
                    ),
            );
        }
        d
    }
    pub(super) fn live_notes(&self, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let state = &self.ui.notes;
        let ai = self.prefs.analysis;
        let header = row()
            .gap_1p5()
            .flex_shrink_0()
            .flex_wrap()
            .child(heading(t("Live notes"), c.primary))
            .when(ai, |h| h.child(self.stats("memory", cx)))
            .when(!ai, |h| h.child(div().flex_1()))
            .child(
                self.control(
                    A::ToggleNotes(NotesSection::Goal),
                    tr("Goal and reference files", "Cel i pliki źródłowe"),
                    state.goal_open,
                    true,
                    cx,
                )
                .p_0()
                .size(px(26.))
                .child(icon(Glyph::ClipboardCheck, 16., cx)),
            )
            .child(
                self.control(
                    A::Fold,
                    t(if self.ui.folded { "Expand" } else { "Collapse" }),
                    false,
                    true,
                    cx,
                )
                .p_0()
                .size(px(26.))
                .child(icon(
                    if self.ui.folded {
                        Glyph::ChevronDown
                    } else {
                        Glyph::ChevronUp
                    },
                    16.,
                    cx,
                )),
            );
        let panel = column()
            .px_3()
            .py_2p5()
            .gap_1()
            .bg(c.popover)
            .child(header.id("live-notes").test_support());
        if self.ui.folded || self.session.stopping {
            return panel;
        }
        let mut body = column()
            .id("notes-body")
            .test_support()
            .flex_1()
            .gap_1p5()
            .pr_1()
            .overflow_y_scroll()
            .vertical_scrollbar(&state.scroll)
            .track_scroll(&state.scroll);
        if state.goal_open {
            body = body
                .child(self.goal_view(cx))
                .child(self.references_view(cx));
        }
        let personal = self
            .note_section(
                NotesSection::Personal,
                t("My notes").into(),
                state.personal_closed,
                cx,
            )
            .when(!state.personal_closed, |h| {
                h.child(
                    self.control(
                        A::TrackNote,
                        tr(
                            "Make a topic from the selection or current line",
                            "Utwórz temat z zaznaczenia lub bieżącego wiersza",
                        ),
                        false,
                        true,
                        cx,
                    )
                    .p_0()
                    .size(px(24.))
                    .child(icon(Glyph::ListChecks, 16., cx)),
                )
            });
        body = body.child(personal);
        if !state.personal_closed {
            body = body.child(
                column()
                    .id("manual-editor")
                    .test_support()
                    .flex_shrink_0()
                    .child(
                        Textarea::new(&self.areas["manual"])
                            .aria_label(t("My notes"))
                            .h(px(84.)),
                    )
                    .child(self.chosen()),
            );
        }
        let count = self
            .topics
            .topics
            .iter()
            .filter(|v| conversation::open(v))
            .count();
        let topics = self
            .note_section(
                NotesSection::Topics,
                format!("{} · {count}", t("Topics")),
                state.topics_closed,
                cx,
            )
            .child(
                self.button(
                    A::AddToggle,
                    if self.ui.add_topic {
                        t("Collapse")
                    } else {
                        t("＋ Add topic")
                    },
                    cx,
                )
                .secondary(),
            );
        body = body.child(topics);
        if !state.topics_closed {
            body = body
                .child(
                    self.topic_editor(cx)
                        .id("topic-editor")
                        .test_support()
                        .anchor_scroll(Some(state.editor.clone())),
                )
                .child(self.topic_list(cx));
        }
        if ai {
            let highlights = self
                .note_section(
                    NotesSection::Highlights,
                    tr("Highlights", "Ustalenia").into(),
                    state.highlights_closed,
                    cx,
                )
                .child(self.button(A::Summary, t("Refresh"), cx).secondary());
            body = body.child(highlights);
            if !state.highlights_closed {
                body = body.child(self.highlights_view(cx));
            }
        }
        panel.child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{highlights, json, store};
    #[test]
    fn highlights_share_only_exact_matches_and_preserve_custom_markdown() {
        let topic: store::Topic = serde_json::from_value(json!({
            "title":"Budget","status":"open","known":"Limit of 100 PLN",
            "gaps":["Who approves it?"]
        }))
        .unwrap();
        let text = "## Decisions\n- Limit of 100 PLN\n**Questions**\n- Who approves it?\n- Who approves it tomorrow?\n\n## Tasks\n- Budget\n- Send the estimate.";
        assert_eq!(
            highlights(text, &[topic]).unwrap(),
            vec![
                (4, Some("Questions"), "Who approves it tomorrow?"),
                (8, Some("Tasks"), "Send the estimate.")
            ]
        );
        for raw in [
            "### Plan\nDetails here",
            "- item\n  - nested",
            "## Plan\n## Section\n- A",
            "## Title",
            "| Task | Owner |",
        ] {
            assert!(highlights(raw, &[]).is_none());
        }
    }
}
