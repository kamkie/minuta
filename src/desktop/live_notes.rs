//! Shared recording surface. Manual text, topic evidence and generated
//! Markdown keep their existing storage and refresh lifecycles.
use super::view::{column, disclosure, heading, row};
use super::*;
use gpui_kit::component::text::TextView;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NotesSection {
    Personal,
    Topics,
    Goal,
    References,
    Working,
    Details,
}

pub(super) struct NotesView {
    personal_closed: bool,
    topics_closed: bool,
    pub(super) goal_open: bool,
    working_open: bool,
    details_open: bool,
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
            goal_open: false,
            working_open: false,
            details_open: false,
            editor: ScrollAnchor::for_handle(scroll.clone()),
            selected: ScrollAnchor::for_handle(scroll.clone()),
            scroll,
        }
    }
}
impl Workspace {
    pub(super) fn show_actions(&mut self) {
        self.no_notes = false;
        self.folded = false;
        self.notes.topics_closed = false;
    }
    pub fn start_notes(&mut self) {
        let goal_visible = self.visible(Page::Topics);
        self.remove(Page::Topics);
        self.notes = NotesView::default();
        self.folded = false;
        self.notes.goal_open = goal_visible || self.goal;
        if self.notes.goal_open || self.references || self.add_topic {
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

// The overview and details of a live draft. A layer without anything below its
// headings counts as missing.
fn working_layers(
    text: &str,
    has_topic_evidence: impl FnOnce() -> bool,
) -> (Option<String>, Option<String>) {
    let (intro, details) = text
        .trim_start()
        .strip_prefix(store::DETAIL_MARKER)
        .map_or_else(|| store::note_parts(text), |details| ("", details));
    let layer = |text: &str| {
        let text = text
            .replace(store::NOTE_MARKER, "")
            .replace(store::DETAIL_MARKER, "");
        text.lines()
            .any(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
            .then_some(text)
    };
    if details.is_empty() {
        return (layer(intro), None);
    }
    // note_parts can move later sections of a long draft into Details.
    // Only the explicit marker separates evidence from the working note.
    let full = text
        .split_once(store::DETAIL_MARKER)
        .map_or(text, |(note, _)| note)
        .trim();
    let overview = layer(full);
    if overview.is_some() && has_topic_evidence() {
        return (overview, None);
    }
    let overview = if full == intro {
        overview
    } else {
        layer(intro)
    };
    (overview, layer(details))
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
        if section == NotesSection::Topics && !self.ui.notes.topics_closed && self.ui.add_topic {
            self.cancel_topic(w, cx);
        }
        let state = &mut self.ui.notes;
        let toggle = match section {
            NotesSection::Personal => &mut state.personal_closed,
            NotesSection::Topics => &mut state.topics_closed,
            NotesSection::Goal => &mut state.goal_open,
            NotesSection::References => &mut self.ui.references,
            NotesSection::Working => &mut state.working_open,
            NotesSection::Details => &mut state.details_open,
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
        self.session.topic_filter = 0;
        if let Some(item) = self.topics.topics.get(i) {
            self.session.collapsed.remove(&board::topic_key(item));
        }
        if self
            .topics
            .topics
            .get(i)
            .is_some_and(|item| matches!(item.status, store::TopicStatus::Covered))
        {
            self.session.expanded_covered = Some(super::board::topic_key(&self.topics.topics[i]));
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
                    let range = editor.selected_range();
                    if range.is_empty() {
                        return;
                    }
                    text[range].split_whitespace().collect::<Vec<_>>().join(" ")
                }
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

    pub(super) fn disclosure_button(
        &self,
        action: A,
        label: impl Into<String>,
        expanded: bool,
        cx: &Context<Self>,
    ) -> Button {
        let label = label.into();
        let size = if matches!(action, A::ToggleNotes(_)) {
            15.
        } else {
            13.
        };
        self.control(action, label.clone(), false, true, cx)
            .toggled(expanded)
            .aria_expanded(expanded)
            .px_0()
            .min_h(px(24.))
            .child(disclosure(expanded, cx))
            .child(div().text_size(px(size)).child(label))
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
                self.disclosure_button(A::ToggleNotes(id), title, !closed, cx)
                    .when(id == NotesSection::Topics, |button| {
                        let hint = if closed {
                            tr("Expand Topics section", "Rozwiń sekcję Tematy")
                        } else {
                            tr("Collapse Topics section", "Zwiń sekcję Tematy")
                        };
                        button
                            .tooltip(hint)
                            .accessibility_label(format!("{hint} · {}", self.topics.topics.len()))
                    })
                    .font_weight(FontWeight::SEMIBOLD),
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
            Issue => tr("Issue", "Problem"),
            Proposal => tr("Proposal", "Propozycja"),
        };
        let c = cx.theme().colors;
        let color = match kind {
            Decision => c.success,
            Issue => c.danger,
            Question | Deferred => c.warning,
            Proposal => Self::hint_accent(cx),
            _ => c.primary,
        };
        Self::tag(label, color)
    }
    pub(super) fn tag(label: &'static str, color: Hsla) -> Div {
        div()
            .flex_shrink_0()
            .bg(color.opacity(0.13))
            .text_color(color)
            .rounded_md()
            .px_1p5()
            .py_0p5()
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(label)
    }

    fn legacy_notes(&self, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let mut d = column().gap_1().flex_shrink_0();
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
        let ai = self.analysis_enabled();
        let header = row()
            .gap_1p5()
            .flex_shrink_0()
            .flex_wrap()
            .child(
                self.control(
                    A::Fold,
                    t("Live notes"),
                    false,
                    self.ui.can_toggle_pane(&A::Fold, ai),
                    cx,
                )
                .tooltip(t(if self.ui.folded { "Expand" } else { "Collapse" }))
                .px_0()
                .h(px(26.))
                .toggled(!self.ui.folded)
                .aria_expanded(!self.ui.folded)
                .child(disclosure(!self.ui.folded, cx))
                .child(heading(t("Live notes"), c.primary)),
            )
            .child(div().flex_1())
            .when(ai && self.ui.no_hints, |h| {
                h.child(self.analysis_status(cx))
                    .children(self.header_stop(cx))
            });
        let panel = column()
            .px_3()
            .py_2p5()
            .gap_1()
            .bg(if cx.theme().is_dark() {
                rgb(0x10151e).into()
            } else {
                c.popover
            })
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
        body = body.child(self.note_section(
            NotesSection::Goal,
            if self.get("goal", cx).is_empty() && self.goal_suggestion().is_some() {
                tr("Meeting goal · Suggested", "Cel spotkania · Propozycja").into()
            } else {
                t("Meeting goal").into()
            },
            !state.goal_open,
            cx,
        ));
        if state.goal_open {
            body = body.child(self.goal_view(cx));
        }
        body = body.child(self.note_section(
            NotesSection::References,
            format!("{} · {}", t("Reference files"), self.session.files.len()),
            !self.ui.references,
            cx,
        ));
        if self.ui.references {
            body = body.child(self.references_view(cx));
        }
        let personal = self
            .note_section(
                NotesSection::Personal,
                t("My notes").into(),
                state.personal_closed,
                cx,
            )
            .when(
                self.analysis_enabled() && !self.paused && !state.personal_closed,
                |h| h.child(self.talk_button(talk::Destination::Note, cx)),
            )
            .when(
                !state.personal_closed
                    && !self.ui.add_topic
                    && !self.areas["manual"].read(cx).selected_range().is_empty(),
                |h| {
                    h.child(
                        self.control(
                            A::TrackNote,
                            tr("Use selection as topic", "Użyj zaznaczenia jako tematu"),
                            false,
                            true,
                            cx,
                        )
                        .px_1()
                        .text_xs()
                        .child(tr("Use selection as topic", "Użyj zaznaczenia jako tematu")),
                    )
                },
            );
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
        let count = self.topics.topics.len();
        let mut topics = self
            .note_section(
                NotesSection::Topics,
                format!("{} · {count}", t("Topics")),
                state.topics_closed,
                cx,
            )
            .when(!self.ui.add_topic, |d| {
                d.child(self.button(A::AddToggle, t("＋ Add topic"), cx).secondary())
            });
        if ai {
            topics = topics.child(self.button(A::Summary, t("Refresh"), cx).secondary());
        }
        body = body.child(topics);
        if !state.topics_closed {
            let mut contents = column()
                .flex_shrink_0()
                .gap_1p5()
                .ml_2()
                .border_l_1()
                .border_color(c.border)
                .pl_2p5()
                .child(
                    self.topic_editor(cx)
                        .id("topic-editor")
                        .test_support()
                        .anchor_scroll(Some(state.editor.clone())),
                )
                .child(self.topic_list(cx));
            if ai && !self.summary.is_empty() {
                contents = contents.child(self.legacy_notes(cx));
            }
            body = body.child(contents);
        }
        if ai && self.live_drafts(cx) {
            let writing = self
                .session
                .drafts
                .writing
                .then(|| self.small(tr("Updating Astra draft…", "Aktualizuję szkic Astry…")));
            let (overview, details) =
                working_layers(&self.session.drafts.working().unwrap_or_default(), || {
                    self.has_topic_evidence()
                });
            if let Some(text) = overview {
                body = body.child(
                    self.note_section(
                        NotesSection::Working,
                        t("Working note").into(),
                        !state.working_open,
                        cx,
                    )
                    .children(writing),
                );
                if state.working_open {
                    body = body.child(
                        column()
                            .id("working-note")
                            .test_support()
                            .flex_shrink_0()
                            .child(TextView::markdown("astra-draft", text)),
                    );
                }
            } else {
                body = body.children(writing);
            }
            if let Some(text) = details {
                body = body.child(self.note_section(
                    NotesSection::Details,
                    t("Details").into(),
                    !state.details_open,
                    cx,
                ));
                if state.details_open {
                    body = body.child(
                        column()
                            .id("working-details")
                            .test_support()
                            .flex_shrink_0()
                            .child(TextView::markdown("astra-draft-details", text)),
                    );
                }
            }
            if self.session.drafts.unavailable() {
                body = body.child(self.small(tr(
                    "Live drafts stopped. The final note will use the latest available text.",
                    "Szkice zatrzymane. Notatka końcowa uwzględni najnowszy tekst.",
                )));
            }
        }
        panel.child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{highlights, json, store, working_layers};
    #[test]
    fn working_layers_leave_out_an_empty_overview() {
        let details = "### Order\n\n- 00:05 Ada orders rice.";
        let (note, more) = (store::NOTE_MARKER, store::DETAIL_MARKER);
        for text in [
            format!("{more}\n\n{details}"),
            format!("{note}\n\n{more}\n\n{details}"),
            format!("# Party plan\n\n{note}\n\n{more}\n\n{details}"),
            format!("## TL;DR\n\n{note}\n\n  ### Menu\n\n{more}\n\n{details}"),
        ] {
            let (overview, evidence) = working_layers(&text, || unreachable!());
            assert_eq!(overview, None, "{text}");
            assert_eq!(evidence.unwrap().trim(), details);
        }
        assert_eq!(working_layers("", || unreachable!()), (None, None));
        assert_eq!(
            working_layers("Rice is ordered.", || unreachable!()),
            (Some("Rice is ordered.".into()), None)
        );
    }

    #[test]
    fn topic_evidence_keeps_all_working_sections_before_explicit_details() {
        let intro = "We reviewed the lunch order. ".repeat(22);
        let sections = "### Decisions\nRice is ordered.\n\n### Next steps\nAda will collect it.";
        let note = format!("{}\n\n{sections}", intro.trim());
        let evidence = "- 00:05 Ada confirms the order.";
        let mixed = format!("{note}\n\n{}\n\n{evidence}", store::DETAIL_MARKER);
        for draft in [&note, &mixed] {
            assert_eq!(working_layers(draft, || true), (Some(note.clone()), None));
            let (summary, fallback) = working_layers(draft, || false);
            assert_eq!(summary.as_deref(), Some(intro.trim()));
            let fallback = fallback.unwrap();
            assert!(fallback.starts_with(sections));
            assert_eq!(fallback.contains(evidence), draft == &mixed);
        }
    }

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
