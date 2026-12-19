use super::settings::norm;
use super::view::{clock, column, heading, left_row, row};
use super::*;
impl Desktop {
    pub(super) fn topics_view(&self, cx: &Context<Self>) -> Div {
        column()
            .gap_2()
            .flex_shrink_0()
            .child(self.button(A::AddToggle, t("＋ Add topic"), cx))
            .child(self.topic_editor(cx))
            .child(self.goal_view(cx))
            .child(self.topic_list(cx))
            .child(self.references_view(cx))
    }

    pub(super) fn topic_editor(&self, cx: &Context<Self>) -> Div {
        let mut d = column().gap_1().flex_shrink_0();
        if self.ui.add_topic {
            d = d.child(
                row()
                    .gap_1()
                    .child(self.field("topic", "").flex_1().min_w_0())
                    .child(self.button(A::Topic, t("Add"), cx).primary()),
            );
        }
        if let Some(e) = &self.topic_error {
            d = d.child(self.small(e.clone()));
        }
        d
    }
    pub(super) fn goal_view(&self, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let mut d = column().gap_1p5().flex_shrink_0();
        d = d.child(
            row()
                .justify_between()
                .child(heading(
                    t(
                        if !self.ui.goal
                            && self.get("goal", cx).is_empty()
                            && self.topics.memory["purpose"]
                                .as_str()
                                .is_some_and(|p| !p.is_empty())
                        {
                            "Inferred goal"
                        } else {
                            "Meeting goal"
                        },
                    ),
                    c.muted_foreground,
                ))
                .child(self.button(A::Goal, t(if self.ui.goal { "Done" } else { "Change" }), cx)),
        );
        let goal = self.get("goal", cx);
        if self.ui.goal {
            d = d.child(self.field("goal", ""));
        } else if goal.is_empty() {
            d = d.child(
                self.small(
                    self.topics.memory["purpose"]
                        .as_str()
                        .filter(|v| !v.is_empty())
                        .unwrap_or(t("Follow the conversation"))
                        .to_owned(),
                ),
            );
        } else {
            d = d.child(goal);
        }
        for (key, label) in [("role", "Role"), ("focus", "Focus")] {
            if let Some(value) = self.topics.memory[key].as_str().filter(|v| !v.is_empty()) {
                d = d.child(self.small(format!("{} · {value}", t(label))));
            }
        }
        d
    }
    pub(super) fn topic_list(&self, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let mut d = column().gap_1p5().flex_shrink_0();
        use store::TopicStatus::*;
        for (group, label) in ["Open", "Later", "Covered"].into_iter().enumerate() {
            let mut rows = self
                .topics
                .topics
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    matches!((group, &t.status), (0, Open) | (1, Deferred) | (2, Covered))
                })
                .collect::<Vec<_>>();
            // Change display order only. Action targets keep their storage indices.
            rows.sort_by_key(|(_, t)| !board::local(t) && t.fields.contains_key("evidence"));
            if group == 0 && !self.recording {
                d = d.child(heading(
                    format!("{} · {}", t(label), rows.len()),
                    c.muted_foreground,
                ));
            } else if group != 0 && !rows.is_empty() {
                d = d.child(self.button(
                    A::Group(group - 1),
                    format!("{} · {}", t(label), rows.len()),
                    cx,
                ));
                if !self.session.expanded[group - 1] {
                    continue;
                }
            }
            for (n, item) in rows {
                let selected = self.session.selected == Some(n);
                let kind = item
                    .fields
                    .get("kind")
                    .and_then(|v| serde_json::from_value(v.clone()).ok());
                let header = self
                    .control(A::ExpandTopic(n), item.title.clone(), selected, true, cx)
                    .h_auto()
                    .py_0p5()
                    .flex_1()
                    .min_w_0()
                    .flex_shrink_1()
                    .child(
                        left_row()
                            .min_w_0()
                            .child(if selected { "⌄" } else { "›" })
                            .when_some(kind, |r, k| r.child(Self::badge(k, cx)))
                            .child(
                                div()
                                    .id(("topic-title", n))
                                    .test_support()
                                    .min_w_0()
                                    .flex_1()
                                    .when(selected, |d| d.whitespace_normal())
                                    .when(!selected, |d| d.truncate())
                                    .line_height(px(19.))
                                    .child(item.title.clone()),
                            ),
                    );
                let mut bar = row().w_full().min_w_0().gap_0p5().child(header);
                if item.related.len() > 1 {
                    bar = bar.child(self.small(format!("· {}", item.related.len())).px_1());
                }
                if group == 0 {
                    for (key, label, glyph) in [("cover", "Covered", "✓"), ("later", "Later", "◷")]
                    {
                        bar = bar.child(
                            self.control(
                                if key == "cover" {
                                    A::Cover(n)
                                } else {
                                    A::Later(n)
                                },
                                t(label),
                                false,
                                true,
                                cx,
                            )
                            .p_0()
                            .size(px(24.))
                            .child(glyph),
                        );
                    }
                }
                let mut card = column()
                    .w_full()
                    .flex_shrink_0()
                    .gap_1p5()
                    .rounded_lg()
                    .bg(c.muted)
                    .child(bar);
                if selected {
                    let gaps: Vec<_> = item
                        .fields
                        .get("gaps")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    let gap_summary = gaps.join(" · ");
                    let mut details = column()
                        .id(("topic-detail", n))
                        .test_support()
                        .px_2()
                        .gap_1p5()
                        .flex_shrink_0();
                    let mut shown = Vec::new();
                    for value in ["intent", "known"]
                        .iter()
                        .filter_map(|field| item.fields.get(*field).and_then(Value::as_str))
                        .chain([item.detail.as_str()])
                    {
                        if !value.is_empty()
                            && !shown.contains(&value)
                            && value != gap_summary
                            && !gaps.contains(&value)
                        {
                            details = details.child(self.small(value.to_owned()));
                            shown.push(value);
                        }
                    }
                    for gap in gaps {
                        details = details.child(self.small(format!("• {gap}")));
                    }
                    let manual = self.get("manual", cx);
                    for (j, fact) in item.related.iter().enumerate() {
                        if conversation::duplicates_note(&fact.text, &manual) {
                            continue;
                        }
                        let metadata = [fact.owner.as_str(), fact.deadline.as_str()]
                            .into_iter()
                            .filter(|v| !v.is_empty())
                            .collect::<Vec<_>>()
                            .join(" · ");
                        if fact.text != item.title && !shown.contains(&fact.text.as_str()) {
                            details = details.child(
                                row()
                                    .gap_1()
                                    .items_start()
                                    .child(Self::badge(fact.kind, cx))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .whitespace_normal()
                                            .child(fact.text.clone()),
                                    ),
                            );
                        }
                        if !metadata.is_empty() {
                            details = details.child(self.small(metadata));
                        }
                        if fact.quote != item.quote
                            && let Some(i) =
                                self.turns.iter().position(|v| v.turn_id == fact.turn_id)
                            && let Some(line) = self.lines.get(i)
                        {
                            let (time, who, _) = actions::split_line(line);
                            details = details.child(
                                row()
                                    .gap_1()
                                    .items_start()
                                    .child(
                                        self.control_in(
                                            &format!("quote-{n}-{j}/"),
                                            A::TurnEvidence(fact.turn_id),
                                            tr("Evidence", "Dowody"),
                                            false,
                                            true,
                                            cx,
                                        )
                                        .label(time.to_string())
                                        .text_xs()
                                        .px_0p5(),
                                    )
                                    .child(div().min_w_0().flex_1().child(self.small(format!(
                                        "{} · {}",
                                        crate::i18n::current().speaker(who),
                                        fact.quote
                                    )))),
                            );
                        }
                    }
                    card = card.child(details);
                    let mut quoted = false;
                    let mut shown = vec![];
                    for row in ["question", "asked", "evidence"]
                        .into_iter()
                        .filter_map(|key| item.fields.get(key))
                        .flat_map(|v| {
                            v.as_array()
                                .map(Vec::as_slice)
                                .unwrap_or_else(|| std::slice::from_ref(v))
                        })
                    {
                        if shown.contains(&row) {
                            continue;
                        }
                        shown.push(row);
                        let quote = row["text"]
                            .as_str()
                            .or_else(|| row["quote"].as_str())
                            .unwrap_or_default();
                        if !quote.is_empty() {
                            quoted |= quote == item.quote;
                            let speaker = crate::i18n::current()
                                .speaker(row["speaker"].as_str().unwrap_or_default());
                            let parts = [row["time"].as_str().unwrap_or_default(), speaker, quote];
                            card = card.child(
                                self.small(
                                    parts
                                        .into_iter()
                                        .filter(|s| !s.is_empty())
                                        .collect::<Vec<_>>()
                                        .join(" · "),
                                ),
                            );
                        }
                    }
                    let mut controls = row().flex_wrap();
                    if !item.quote.is_empty() {
                        if !quoted {
                            card = card.child(item.quote.clone());
                        }
                        controls = controls.child(self.button(
                            A::Evidence(n),
                            tr("Evidence", "Dowody"),
                            cx,
                        ));
                    }
                    if group > 0 {
                        controls = controls.child(self.button(A::Reopen(n), t("Reopen"), cx));
                    } else if self.recording && self.prefs.analysis {
                        controls = controls.child(self.button(A::Bring(n), t("Bring back"), cx));
                    }
                    card =
                        card.child(controls.child(self.button(A::DeleteTopic(n), t("Remove"), cx)));
                }
                d = d.child(
                    card.id(("topic-card", n))
                        .test_support()
                        .when(selected && self.recording, |card| {
                            card.anchor_scroll(Some(self.ui.notes.selected.clone()))
                        }),
                );
            }
        }
        if self.session.undo_topic.is_some() {
            d = d.child(self.button(A::UndoTopic, t("Undo"), cx));
        }
        d
    }

    pub(super) fn references_view(&self, cx: &Context<Self>) -> Div {
        let mut d = column().gap_2().flex_shrink_0();
        d = d.child(self.button(
            A::Refs,
            format!("{} · {}", t("Reference files"), self.session.files.len()),
            cx,
        ));
        if self.ui.references {
            d=d.child(self.small(t("Choose UTF-8 TXT, MD or CSV files. Minuta searches them locally and sends relevant excerpts to the hint and question models during this meeting.")))
            .child(self.button(A::FilesRef,t("＋ Add files"),cx));
            for (i, (name, _)) in self.session.files.iter().enumerate() {
                d = d.child(
                    row()
                        .child(div().flex_1().child(name.clone()))
                        .child(self.button(A::DeleteRef(i), t("Detach"), cx)),
                );
            }
        }
        d
    }

    pub(super) fn hint_history(&self, cx: &Context<Self>) -> Div {
        let mut d = column()
            .gap_2p5()
            .flex_shrink_0()
            .child(self.field("hint_filter", t("Search hints")));
        let query = norm(&self.get("hint_filter", cx));
        let mut found = false;
        for item in self.topics.memory["history"]
            .as_array()
            .into_iter()
            .flatten()
            .rev()
        {
            let Some(h) = assistant::hint_from(item) else {
                continue;
            };
            if !norm(&format!("{} {}", h.text, h.why)).contains(query.trim()) {
                continue;
            }
            found = true;
            let kind = h.label();
            let meta = item["at"]
                .as_u64()
                .map(|t| format!("{} · {kind}", clock(t)))
                .unwrap_or_else(|| kind.into());
            d = d
                .child(self.small(meta))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(h.text));
            if !h.why.is_empty() {
                d = d.child(self.small(h.why));
            }
        }
        if !found {
            d = d.child(self.small(t(if query.trim().is_empty() {
                "No hints yet."
            } else {
                "No matching hints."
            })));
        }
        d
    }
}
