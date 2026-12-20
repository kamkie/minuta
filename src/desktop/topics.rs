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
            .when(
                self.recording || self.id.is_none() || self.session.tab != Tab::Details,
                |panel| panel.child(self.topic_list(cx)),
            )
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
        let manual = self.get("manual", cx);
        if let Some(notes) = self.topics.memory["spoken_notes"]
            .as_array()
            .filter(|n| !n.is_empty())
        {
            d = d.child(heading(t("Spoken notes").to_owned(), c.muted_foreground));
            for note in notes {
                if let Some(text) = note["text"].as_str() {
                    d = d.child(self.small(text.to_owned()));
                }
            }
        }
        let sources = self
            .turns
            .iter()
            .zip(self.lines.iter())
            .map(|(turn, line)| {
                let (time, speaker, _) = actions::split_line(line);
                (turn.turn_id, (time, speaker))
            })
            .collect::<BTreeMap<_, _>>();
        for group in [Open, Deferred, Covered] {
            let mut rows = self
                .topics
                .topics
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    matches!(
                        (&group, &t.status),
                        (Open, Open) | (Deferred, Deferred) | (Covered, Covered)
                    )
                })
                .collect::<Vec<_>>();
            // Change display order only. Action targets keep their storage indices.
            rows.sort_by_key(|(_, t)| !board::local(t) && t.fields.contains_key("evidence"));
            if rows.is_empty() {
                continue;
            }
            if matches!(group, Covered) {
                d = d.child(heading(
                    format!("{} · {}", t("Covered"), rows.len()),
                    c.muted_foreground,
                ));
            } else if matches!(group, Deferred) || !self.recording {
                let label = if matches!(group, Deferred) {
                    t("Later")
                } else {
                    t("Open")
                };
                d = d.child(heading(
                    format!("{label} · {}", rows.len()),
                    c.muted_foreground,
                ));
            }
            for (n, item) in rows {
                let selected = self.session.selected == Some(n);
                if matches!(group, Covered) {
                    let expanded = self.session.expanded_covered.as_ref()
                        == Some(&super::board::topic_key(item));
                    d = d.child(
                        self.control(A::ToggleCovered(n), item.title.clone(), expanded, true, cx)
                            .w_full()
                            .justify_start()
                            .child(self.small(if expanded { "▾" } else { "▸" }))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .child(item.title.clone()),
                            ),
                    );
                    if !expanded {
                        continue;
                    }
                }
                let kind = item
                    .fields
                    .get("kind")
                    .and_then(|v| serde_json::from_value(v.clone()).ok());
                let header = left_row()
                    .id(("topic-header", n))
                    .items_start()
                    .when(selected && self.recording, |header| {
                        header.anchor_scroll(Some(self.ui.notes.selected.clone()))
                    })
                    .when_some(kind, |r, k| r.child(Self::badge(k, cx)))
                    .child(
                        div()
                            .id(("topic-title", n))
                            .test_support()
                            .min_w_0()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .whitespace_normal()
                            .line_height(px(19.))
                            .child(item.title.clone()),
                    )
                    .when(item.related.len() > 1, |r| {
                        r.child(self.small(format!("· {}", item.related.len())))
                    });
                let mut card = column()
                    .id(("topic-card", n))
                    .test_support()
                    .w_full()
                    .flex_shrink_0()
                    .gap_1()
                    .px_2()
                    .py_1p5()
                    .rounded_lg()
                    .bg(c.muted)
                    .when(!matches!(group, Covered), |d| d.child(header))
                    .when(
                        selected && self.recording && matches!(group, Covered),
                        |d| d.anchor_scroll(Some(self.ui.notes.selected.clone())),
                    );
                let source_line = |id: u64, time: &str, who: &str, quote: &str, scope: String| {
                    let speaker = crate::i18n::current().speaker(who);
                    let body = [speaker, quote]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · ");
                    row()
                        .items_start()
                        .gap_1()
                        .child(
                            self.control_in(
                                &scope,
                                A::TurnEvidence(id),
                                format!("{} {time}", t("Show in transcript")),
                                false,
                                true,
                                cx,
                            )
                            .label(time.to_owned())
                            .text_xs()
                            .text_color(c.primary)
                            .h(px(19.))
                            .px_0p5(),
                        )
                        .child(self.small(body).flex_1().min_w_0().whitespace_normal())
                };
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
                    .gap_1()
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
                for (i, fact) in item.related.iter().enumerate() {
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
                    if let Some(&(time, who)) = sources.get(&fact.turn_id)
                        && !item.fields.get("evidence").is_some_and(|e| {
                            e["turn_id"] == fact.turn_id && e["quote"] == fact.quote
                        })
                    {
                        details = details.child(source_line(
                            fact.turn_id,
                            time,
                            who,
                            &fact.quote,
                            format!("topic-{n}/fact-{i}/"),
                        ));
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
                        if let Some(id) = row["turn_id"].as_u64()
                            && let Some(&(time, who)) = sources.get(&id)
                        {
                            card = card.child(source_line(
                                id,
                                time,
                                who,
                                quote,
                                format!("topic-{n}/proof-{}/", shown.len()),
                            ));
                            continue;
                        }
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
                if !item.quote.is_empty() && !quoted {
                    card = card.child(self.small(item.quote.clone()));
                }
                let action = |id, label: &str, help: &str| {
                    self.control(id, label, false, true, cx)
                        .label(label.to_owned())
                        .tooltip(help.to_owned())
                        .secondary()
                        .text_xs()
                        .h(px(24.))
                        .px_1p5()
                };
                let mut controls = row()
                    .id(("topic-actions", n))
                    .test_support()
                    .w_full()
                    .flex_wrap()
                    .gap_1()
                    .mt_0p5();
                if !matches!(group, Covered) {
                    controls = controls.child(action(
                        A::Cover(n),
                        t("Mark covered"),
                        tr("Move this topic to Covered", "Przenieś temat do omówionych"),
                    ));
                }
                if matches!(group, Open) {
                    controls = controls.child(action(
                        A::Later(n),
                        t("Defer"),
                        tr(
                            "Move this topic to Later",
                            "Przenieś temat do sekcji Na później",
                        ),
                    ));
                    if self.recording && self.prefs.analysis {
                        controls = controls.child(action(
                            A::Bring(n),
                            t("Get hint"),
                            tr(
                                "Suggest how to return to this topic",
                                "Podpowiedz, jak wrócić do tego tematu",
                            ),
                        ));
                    }
                } else {
                    controls = controls.child(action(
                        A::Reopen(n),
                        t("Reopen"),
                        tr(
                            "Move this topic back to Open",
                            "Przenieś temat z powrotem do otwartych",
                        ),
                    ));
                }
                controls = controls.child(action(
                    A::DeleteTopic(n),
                    t("Remove topic"),
                    tr(
                        "Remove this topic and its related notes",
                        "Usuń temat i powiązane z nim notatki",
                    ),
                ));
                card = card.child(controls);
                d = d.child(card);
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
