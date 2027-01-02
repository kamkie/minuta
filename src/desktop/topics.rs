use super::settings::norm;
use super::view::{clock, column, disclosure, heading, left_row, row};
use super::*;

fn jump(row: &store::TranscriptTurn, span: Option<store::TurnSpan>) -> A {
    match span {
        Some(s) if row.resegment.is_some() => A::TimedEvidence(row.turn_id, s),
        _ => A::TurnEvidence(row.turn_id),
    }
}

#[derive(Default)]
struct Proof<'a> {
    scope: String,
    quotes: Vec<&'a str>,
    earlier: Vec<Earlier<'a>>,
    facts: Vec<&'a str>,
}

/// A reading that later evidence replaced, with the words it came from.
#[derive(PartialEq)]
struct Earlier<'a> {
    text: String,
    quote: &'a str,
}

impl<'a> Earlier<'a> {
    fn new(h: &'a store::Highlight) -> Self {
        Self {
            text: [&h.text, &h.owner, &h.deadline]
                .into_iter()
                .filter(|s| !s.is_empty())
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" · "),
            quote: &h.quote,
        }
    }

    fn label(&self, reveal: bool) -> String {
        let label = format!("{} · {}", t("Earlier version"), self.text);
        if reveal && !self.quote.is_empty() {
            format!("{label}\n“{}”", self.quote)
        } else {
            label
        }
    }
}

// Keep the original indices for transcript jump controls, even when some
// records don't contain a quotation.
fn history_sources(item: &store::Topic) -> impl Iterator<Item = (usize, &Value, &str)> {
    ["question", "asked", "evidence", "timeline"]
        .iter()
        .filter_map(|k| item.fields.get(*k))
        .flat_map(|v| {
            v.as_array()
                .map(Vec::as_slice)
                .unwrap_or_else(|| std::slice::from_ref(v))
        })
        .chain(
            item.questions
                .iter()
                .flat_map(|q| q.sources.iter().chain(q.answer.iter())),
        )
        .enumerate()
        .filter_map(|(i, r)| {
            let quote = r["quote"].as_str().or_else(|| r["text"].as_str())?;
            Some((i, r, quote))
        })
}

impl Desktop {
    pub(super) fn has_topic_evidence(&self) -> bool {
        // A quotation always appears, even if its link went stale. Only a
        // blank quote needs a visible turn to contribute to the timeline.
        let usable = |quote: &str, id: Option<u64>| {
            !quote.trim().is_empty()
                || id
                    .and_then(|id| store::TranscriptTurn::presentation_index(&self.turns, id))
                    .is_some_and(|i| i < self.lines.len())
        };
        self.topics.topics.iter().any(|item| {
            !item.quote.trim().is_empty()
                || item
                    .related
                    .iter()
                    .any(|f| usable(&f.quote, Some(f.turn_id)))
                || history_sources(item).any(|(_, r, quote)| usable(quote, r["turn_id"].as_u64()))
        })
    }

    pub(super) fn topics_view(&self, cx: &Context<Self>) -> Div {
        column()
            .gap_2()
            .flex_shrink_0()
            .when(!self.ui.add_topic, |d| {
                d.child(self.button(A::AddToggle, t("＋ Add topic"), cx))
            })
            .child(self.topic_editor(cx))
            .child(self.goal_view(cx))
            .when(
                self.recording || self.id.is_none() || self.session.tab != Tab::Topics,
                |panel| panel.child(self.topic_list(cx)),
            )
            .child(self.references_view(cx))
    }

    pub(super) fn topic_editor(&self, cx: &Context<Self>) -> Div {
        let mut d = column().gap_1().flex_shrink_0();
        if self.ui.add_topic {
            let key = hint_key(&self.get("topic", cx));
            let matching = self
                .topics
                .topics
                .iter()
                .find(|t| hint_key(&t.title) == key);
            let duplicate = matching.is_some_and(conversation::open);
            let submit = if matching.is_some() && !duplicate {
                t("Reopen")
            } else {
                t("Add")
            };
            let c = cx.theme().colors;
            d = d
                .p_2()
                .bg(c.secondary)
                .rounded_lg()
                .child(
                    row()
                        .justify_between()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr("New topic", "Nowy temat")),
                        )
                        .child(
                            self.control_in(
                                "x/",
                                A::CancelTopic,
                                tr("Close topic editor", "Zamknij edytor tematu"),
                                false,
                                true,
                                cx,
                            )
                            .p_0()
                            .size(px(26.))
                            .child(view::icon(Glyph::X, 15., cx)),
                        ),
                )
                .child(self.field("topic", ""))
                .when(duplicate, |d| {
                    d.child(
                        self.small(tr(
                            "This topic is already on the board.",
                            "Ten temat już jest na tablicy.",
                        ))
                        .text_color(c.warning),
                    )
                })
                .child(
                    row()
                        .justify_end()
                        .flex_wrap()
                        .gap_1()
                        .child(self.button(A::CancelTopic, tr("Cancel · Esc", "Anuluj · Esc"), cx))
                        .child(
                            self.control(
                                A::Topic,
                                submit,
                                false,
                                !key.is_empty() && !duplicate,
                                cx,
                            )
                            .primary()
                            .label(submit),
                        ),
                );
        } else if !self.ui.topic_draft.trim().is_empty() {
            d = d.child(
                row()
                    .flex_wrap()
                    .child(self.small(tr("No topic added.", "Nie dodano tematu.")))
                    .child(
                        self.button(A::RestoreTopic, tr("Restore draft", "Przywróć szkic"), cx)
                            .text_xs(),
                    ),
            );
        }
        if let Some(e) = &self.topic_error {
            d = d.child(self.small(e.clone()));
        }
        d
    }
    pub(super) fn adopt_goal(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let old = self.get("goal", cx);
        if self.ui.goal
            || self.ui.preview_goal.is_some()
            || (!old.trim().is_empty()
                && (self.ui.notes.goal_open || self.topics.memory["auto_goal"] != old))
            || self.topics.memory["goal_cleared"] == true
        {
            return Ok(());
        }
        let Some(value) = self.goal_suggestion().map(str::to_owned) else {
            return Ok(());
        };
        // Keep the header stable while each new batch can still steer hints.
        if !old.trim().is_empty()
            && self
                .session
                .last_auto_goal_ms
                .is_some_and(|at| self.ms().saturating_sub(at) < 60_000)
        {
            return Ok(());
        }
        let mut next = self.topics.clone();
        next.memory["auto_goal"] = json!(value);
        self.set("goal", &value, w, cx);
        if let Err(e) = self.commit_topics(next, cx) {
            self.set("goal", old, w, cx);
            return Err(e);
        }
        self.session.last_auto_goal_ms = Some(self.ms());
        for (_, run) in &mut self.session.held_hints {
            run.goal.clone_from(&value);
        }
        Ok(())
    }
    pub(super) fn goal_suggestion(&self) -> Option<&str> {
        let memory = &self.topics.memory;
        memory["suggested_goal"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && !conversation::goal_dismissed(memory, s))
    }
    pub(super) fn goal_view(&self, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let mut d = column().gap_1p5().flex_shrink_0();
        let goal = self.get("goal", cx);
        if !self.recording {
            d = d.child(heading(t("Meeting goal"), c.muted_foreground));
        }
        if !self.ui.goal && self.ui.preview_goal.is_none() {
            let automatic = self.topics.memory["auto_goal"]
                .as_str()
                .filter(|v| *v == goal);
            if let Some(value) = automatic.or_else(|| {
                goal.trim()
                    .is_empty()
                    .then(|| self.goal_suggestion())
                    .flatten()
            }) {
                return d
                    .child(
                        self.small(if automatic.is_some() {
                            tr("Applied automatically", "Zastosowano automatycznie")
                        } else {
                            tr("Suggested goal", "Proponowany cel")
                        })
                        .text_color(c.primary),
                    )
                    .child(value.to_owned())
                    .child(
                        row()
                            .flex_wrap()
                            .gap_1()
                            .child(
                                self.button(A::UseGoal, tr("Accept", "Akceptuj"), cx)
                                    .primary(),
                            )
                            .child(self.button(A::EditGoal, tr("Edit", "Edytuj"), cx))
                            .child(self.button(A::DismissGoal, tr("Dismiss", "Odrzuć"), cx)),
                    );
            }
        }
        if self.ui.preview_goal.is_some() {
            return d
                .child(
                    self.small(tr("Suggested goal", "Proponowany cel"))
                        .text_color(c.primary),
                )
                .child(self.field("goal_suggestion", ""))
                .child(
                    row()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            self.control(
                                A::UseGoal,
                                tr("Use goal", "Użyj celu"),
                                false,
                                !self.get("goal_suggestion", cx).trim().is_empty(),
                                cx,
                            )
                            .primary()
                            .label(tr("Use goal", "Użyj celu")),
                        )
                        .child(self.button(A::DismissGoal, tr("Dismiss", "Odrzuć"), cx)),
                );
        }
        let label = if self.ui.goal {
            t("Done")
        } else if goal.trim().is_empty() {
            tr("Set manually", "Ustaw ręcznie")
        } else {
            t("Change")
        };
        let mut tools = row().flex_wrap().gap_1();
        if self.ui.goal {
            d = d.child(self.field("goal", ""));
        } else if !goal.trim().is_empty() {
            d = d.child(goal);
        } else if self.analysis_enabled() && self.has_meeting_speech() {
            let label = tr("Suggest from discussion", "Zaproponuj na podstawie rozmowy");
            tools = tools.child(
                self.control(A::SuggestGoal, label, false, self.can_suggest_goal(), cx)
                    .secondary()
                    .label(label)
                    .text_xs(),
            );
        }
        d = d.child(tools.child(self.button(A::Goal, label, cx).text_xs()));
        d
    }
    pub(super) fn hint_accent(cx: &App) -> Hsla {
        rgb(if cx.theme().is_dark() {
            0xb8abff
        } else {
            0x5a409a
        })
        .into()
    }

    fn private_thread(&self, key: &str, indices: &[usize], cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let open = self.session.expanded_qa.contains(key);
        let older = self.session.earlier_qa.contains(key);
        let title = format!("{} · {}", t("Private Q&A"), indices.len());
        let mut d = column()
            .gap_1p5()
            .p_2p5()
            .rounded_lg()
            .border_1()
            .border_color(c.primary.opacity(0.35))
            .bg(if cx.theme().is_dark() {
                rgb(0x192331).into()
            } else {
                c.primary.opacity(0.055)
            })
            .flex_shrink_0()
            .child(
                row()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        self.disclosure_button(A::ToggleQa(key.into()), title, open, cx)
                            .text_xs()
                            .px_0p5()
                            .text_color(c.primary),
                    )
                    .child(div().flex_1())
                    .child(view::icon(Glyph::KeyRound, 12., cx))
                    .child(self.small(t("Only you"))),
            );
        if !open {
            if self.ui.visible(Page::Ask) {
                return d;
            }
            let i = *indices.last().unwrap();
            let q = &self.questions[i];
            let mut preview = row().flex_wrap().gap_1().child(
                div()
                    .id(("topic-question", i))
                    .test_support()
                    .text_sm()
                    .line_clamp(2)
                    .child(q.question.trim().to_owned()),
            );
            if q.answer.is_some() {
                preview = preview
                    .child(Self::tag(tr("AI answered", "Odpowiedź AI"), c.success))
                    .child(
                        self.button(A::FollowUp(i), t("Ask a follow-up"), cx)
                            .px_0p5()
                            .text_xs(),
                    );
            }
            return d.child(preview);
        }
        if indices.len() > 1 {
            d = d.child(
                row().child(
                    self.disclosure_button(
                        A::EarlierQa(key.into()),
                        t(if older {
                            "Hide earlier exchanges"
                        } else {
                            "Show earlier exchanges"
                        }),
                        older,
                        cx,
                    )
                    .text_xs()
                    .px_0p5(),
                ),
            );
        }
        let start = if older { 0 } else { indices.len() - 1 };
        for &i in &indices[start..] {
            let q = &self.questions[i];
            let at = chrono::DateTime::parse_from_rfc3339(&q.at)
                .map(|d| d.format("%H:%M:%S").to_string())
                .unwrap_or_else(|_| q.at.clone());
            d = d
                .child(
                    self.small(format!("{}  ·  {at}", t("You · Written question")))
                        .text_color(c.primary),
                )
                .child(
                    div()
                        .id(("topic-question", i))
                        .test_support()
                        .font_weight(FontWeight::MEDIUM)
                        .child(q.question.trim().to_owned()),
                );
            if let Some(answer) = &q.answer {
                d = d
                    .child(self.small(t("Minuta · AI answer")).text_color(
                        if cx.theme().is_dark() {
                            rgb(0x62deca).into()
                        } else {
                            c.primary
                        },
                    ))
                    .child(gpui_kit::component::text::TextView::markdown(
                        ("topic-answer", i),
                        answer.clone(),
                    ));
                let mut actions = row().flex_wrap().gap_1().child(
                    self.button(A::FollowUp(i), t("Ask a follow-up"), cx)
                        .px_0p5()
                        .text_xs(),
                );
                if let Some(index) = self
                    .hints
                    .iter()
                    .position(|h| h.qa == Some(i) && !h.hidden && self.recording)
                {
                    actions = actions.child(div().flex_1()).child(
                        self.button(A::ShowHint(index), t("See updated hint"), cx)
                            .text_xs()
                            .px_0p5(),
                    );
                }
                d = d.child(actions);
            }
        }
        d
    }

    fn topic_opportunities(
        &self,
        sources: &citations::Citations,
        key: &str,
        expanded: bool,
        open: bool,
        cx: &Context<Self>,
    ) -> Div {
        let mut d = column().gap_1p5().flex_shrink_0();
        for (i, r) in opportunities::history(&self.topics)
            .iter()
            .enumerate()
            .filter(|(_, r)| r["id"] == key)
        {
            let Some(h) = assistant::hint_from(r) else {
                continue;
            };
            let live = self.hints.iter().any(|v| !v.hidden && v.record == Some(i));
            let linked = opportunities::linked_question(&self.topics, r);
            if !expanded && (linked.is_some() || opportunities::stage(r) == Some(Stage::Addressed))
            {
                continue;
            }
            if !open && !expanded && !live && opportunities::waiting(r) {
                continue;
            }
            let historical = linked.is_some_and(|q| !q.pending()) && opportunities::waiting(r);
            let (label, color) = match opportunities::stage(r) {
                _ if historical => (
                    t("Previous hint").to_owned(),
                    cx.theme().colors.muted_foreground,
                ),
                Some(Stage::Live) if live => (h.label().to_owned(), Self::hint_accent(cx)),
                Some(Stage::Pending) => (
                    format!("{} · {}", t("Pending"), h.label()),
                    Self::hint_accent(cx),
                ),
                Some(Stage::Unaddressed) if r["expired"] == true => (
                    format!(
                        "{} · {}",
                        tr("Expired hint", "Wygasła podpowiedź"),
                        h.label()
                    ),
                    cx.theme().colors.muted_foreground,
                ),
                Some(Stage::Live | Stage::Unaddressed) => (
                    format!("{} · {}", t("Unaddressed"), h.label()),
                    cx.theme().colors.warning,
                ),
                Some(Stage::Addressed) if r["completed_merge"] == true => (
                    tr("Merged", "Połączono").to_owned(),
                    cx.theme().colors.primary,
                ),
                Some(Stage::Addressed) if r["resolution"]["outcome"] == "tested_unknown" => (
                    tasks::Outcome::TestedUnknown.label().to_string(),
                    cx.theme().colors.warning,
                ),
                Some(Stage::Addressed) => (
                    tr("Observation", "Obserwacja").to_string(),
                    cx.theme().colors.primary,
                ),
                _ if expanded => (
                    format!("{} · {}", t("Previous hint"), h.label()),
                    cx.theme().colors.muted_foreground,
                ),
                _ => continue,
            };
            let label = if key.is_empty() && !h.subject.is_empty() {
                format!("{} · {label}", h.subject)
            } else {
                label
            };
            let mut line = column()
                .gap_0p5()
                .pl_2()
                .border_l_2()
                .border_color(color.opacity(0.4))
                .child(
                    self.small(label)
                        .text_color(color)
                        .font_weight(FontWeight::SEMIBOLD),
                );
            if let Some((quote, target)) = sources.resolution(&r["resolution"]) {
                line = line.child(
                    div()
                        .id(("resolution-quote", i))
                        .test_support()
                        .aria_label(quote.clone())
                        .child(quote),
                );
                if let Some(n) = target
                    && let Some(raw) = self.lines.get(n)
                {
                    let (time, speaker, _) = actions::split_line(raw);
                    let span = sources.proof_span(n, &r["resolution"]);
                    let time = span.map_or_else(|| time.to_owned(), store::TurnSpan::range);
                    let title = format!("{} · {time}", crate::i18n::current().speaker(speaker));
                    line = line.child(
                        row().child(
                            self.control_in(
                                &format!("resolution-{i}/"),
                                jump(&self.turns[n], span),
                                title.clone(),
                                false,
                                true,
                                cx,
                            )
                            .label(title)
                            .px_0p5()
                            .text_xs(),
                        ),
                    );
                }
                if expanded {
                    line = line.child(self.small(h.text));
                }
            } else if opportunities::stage(r) == Some(Stage::Addressed) {
                line = line.child(div().child(format!("{} · {}", t("Marked addressed"), h.text)));
            } else {
                line = line.child(div().font_weight(FontWeight::MEDIUM).child(h.text));
                if open
                    && !historical
                    && opportunities::waiting(r)
                    && self.recording
                    && self.analysis_enabled()
                {
                    line = line.child(
                        row().child(
                            self.button(A::Promote(i), t("Show as hint"), cx)
                                .text_xs()
                                .px_0p5(),
                        ),
                    );
                }
            }
            d = d.child(line);
        }
        d
    }

    pub(super) fn topic_list(&self, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let mut d = column().gap_1p5().flex_shrink_0();
        use store::TopicStatus::*;
        let manual = self.get("manual", cx);
        let mut threads = BTreeMap::<String, Vec<usize>>::new();
        for (i, q) in self.questions.iter().enumerate() {
            let exists = |id: &&str| {
                self.topics
                    .topics
                    .iter()
                    .any(|t| board::topic_key(t) == *id)
            };
            let topic = q
                .topic_id
                .as_deref()
                .map(|id| merge::canonical(&self.topics, id))
                .filter(exists)
                .or_else(|| {
                    opportunities::history(&self.topics)
                        .iter()
                        .rev()
                        .filter(|r| r["qa"] == i)
                        .filter_map(|r| r["id"].as_str())
                        .find(exists)
                })
                .unwrap_or_default();
            threads.entry(topic.into()).or_default().push(i);
        }
        let matches_filter = |i: usize, item: &store::Topic| match i {
            1 => !matches!(item.status, Covered) && !tasks::informational(item),
            2 => matches!(item.status, Covered),
            4 => !item.questions.is_empty(),
            5 => tasks::informational(item),
            _ => true,
        };
        let mut filters = row().gap_1().flex_wrap();
        for (i, label) in [
            (0, t("All")),
            (1, t("Open")),
            (2, t("Covered")),
            (5, tr("Info", "Info")),
        ] {
            let count = self
                .topics
                .topics
                .iter()
                .filter(|item| matches_filter(i, item))
                .count();
            if i == 5 && count == 0 && self.session.topic_filter != i {
                continue;
            }
            filters = filters.child(
                self.button(A::FilterTopics(i), format!("{label} {count}"), cx)
                    .text_xs()
                    .px_1()
                    .selected(i == self.session.topic_filter),
            );
        }
        let count = self.action_count();
        let questions = self
            .topics
            .topics
            .iter()
            .map(|t| t.questions.len())
            .sum::<usize>();
        for (i, label, n) in [
            (3, tr("Actions", "Zadania"), count),
            (4, t("Questions"), questions),
        ] {
            if n == 0 && self.session.topic_filter != i {
                continue;
            }
            filters = filters.child(
                self.button(A::FilterTopics(i), format!("{label} · {n}"), cx)
                    .text_xs()
                    .px_2()
                    .selected(i == self.session.topic_filter),
            );
        }
        d = d.child(filters).child(self.merge_tools(false, cx));
        if self.session.topic_filter == 3 {
            return d.child(self.action_list(cx));
        }
        if self.session.topic_filter == 4 && questions == 0 {
            return d.child(self.small(tr("No spoken questions yet.", "Brak pytań z rozmowy.")));
        }
        let sources = citations::Citations::new(&self.turns);
        if self.session.topic_filter == 0 {
            if let Some(q) = threads.get("") {
                d = d.child(self.private_thread("", q, cx));
            }
            d = d.child(self.topic_opportunities(&sources, "", false, true, cx));
        }
        if let Some(notes) = self.topics.memory["spoken_notes"]
            .as_array()
            .filter(|n| !n.is_empty())
        {
            d = d.child(heading(t("Spoken notes").to_owned(), c.muted_foreground));
            for note in notes {
                if let Some(text) = note["text"].as_str() {
                    let label = if note["needs_review"] == true {
                        format!("{} · {text}", t("Needs review"))
                    } else {
                        text.to_owned()
                    };
                    d = d.child(self.small(label));
                }
            }
        }
        let location = |v: &Value| {
            let i = sources.proof(v)?;
            let (time, speaker, _) = actions::split_line(self.lines.get(i)?);
            Some((i, sources.proof_span(i, v), time, speaker))
        };
        for (n, item) in self.topics.topics.iter().enumerate() {
            let group = &item.status;
            let questions_only = self.session.topic_filter == 4;
            let informational = tasks::informational(item);
            if !matches_filter(self.session.topic_filter, item) {
                continue;
            }
            let selected = self.session.selected == Some(n);
            let key = board::topic_key(item);
            let expanded = self.session.topic_history.contains(&key);
            let covered = matches!(group, Covered);
            let closed = if questions_only {
                false
            } else if covered {
                self.session.expanded_covered.as_ref() != Some(&key)
            } else {
                self.session.collapsed.contains(&key)
            };
            let partial = item.fields.get("progress").is_some_and(|s| s == "partial");
            let (status, color) = if covered {
                (t("Covered"), c.success)
            } else if closed
                && item
                    .questions
                    .iter()
                    .any(|q| q.state == store::AnswerState::Open)
            {
                (tr("Unanswered", "Bez odpowiedzi"), c.warning)
            } else if informational {
                (tr("Informational", "Informacja"), c.muted_foreground)
            } else if matches!(group, Deferred) {
                (t("Later"), c.warning)
            } else if partial {
                (t("Partial"), Self::hint_accent(cx))
            } else {
                (t("Open"), c.primary)
            };
            let header = left_row()
                .id(("topic-header", n))
                .items_start()
                .gap_1p5()
                .when(!questions_only, |d| {
                    d.child(disclosure(!closed, cx).mt_0p5())
                })
                .child(
                    div()
                        .id(("topic-title", n))
                        .test_support()
                        .min_w_0()
                        .flex_1()
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .whitespace_normal()
                        .line_height(px(20.))
                        .child(item.title.clone()),
                )
                .child(Self::tag(status, color));
            let mut card = column()
                .id(("topic-card", n))
                .test_support()
                .w_full()
                .flex_shrink_0()
                .gap_2()
                .pt_1p5()
                .border_t_1()
                .border_color(c.border)
                .when(selected && self.recording, |d| {
                    d.anchor_scroll(Some(self.ui.notes.selected.clone()))
                });
            // The Questions filter always shows its answers, independent of the topic folds.
            if questions_only {
                card = card.child(header);
            } else {
                let action = if covered {
                    A::ToggleCovered(n)
                } else {
                    A::ToggleSubject(n)
                };
                let hint = if closed {
                    tr("Expand topic", "Rozwiń temat")
                } else {
                    tr("Collapse topic", "Zwiń temat")
                };
                card = card.child(
                    self.control(action, format!("{hint} · {}", item.title), false, true, cx)
                        .toggled(!closed)
                        .aria_expanded(!closed)
                        .w_full()
                        .h_auto()
                        .p_1()
                        .when(!closed, |b| b.bg(c.primary.opacity(0.08)))
                        .child(header),
                );
            }
            if closed {
                d = d.child(card);
                continue;
            }
            let gaps: Vec<_> =
                item.fields
                    .get("gaps")
                    .filter(|_| {
                        item.questions.is_empty()
                            || item.questions.iter().any(|q| {
                                q.state == store::AnswerState::Partial && q.gaps.is_empty()
                            })
                    })
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
            let mut details = column()
                .id(("topic-detail", n))
                .test_support()
                .gap_2()
                .pl_6()
                .flex_shrink_0();
            let summary = ["summary", "known"]
                .iter()
                .find_map(|k| {
                    if *k == "known" && !item.questions.is_empty() {
                        return None;
                    }
                    item.fields
                        .get(*k)
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                })
                .or((item.questions.is_empty() && !item.detail.is_empty())
                    .then_some(item.detail.as_str()))
                .unwrap_or_default();
            let mut shown = vec![hint_key(&item.title)];
            let open = conversation::open(item);
            if matches!(group, Covered)
                && item.fields.get("manual") != Some(&Value::Bool(true))
                && let Some((index, span, time, speaker)) =
                    item.fields.get("evidence").and_then(location)
            {
                let time = span.map_or_else(|| time.to_owned(), store::TurnSpan::range);
                let label = format!("{} · {time}", crate::i18n::current().speaker(speaker));
                details = details.child(
                    row()
                        .gap_1p5()
                        .child(Self::badge(store::Kind::Observation, cx))
                        .child(
                            self.control_in(
                                &format!("outcome-{n}/"),
                                jump(&self.turns[index], span),
                                label.clone(),
                                false,
                                true,
                                cx,
                            )
                            .label(label)
                            .px_0p5()
                            .text_xs()
                            .text_color(c.primary),
                        ),
                );
            }
            for (i, q) in item.questions.iter().enumerate() {
                use store::AnswerState::*;
                let (label, color) = match q.state {
                    Open => (tr("Unanswered", "Bez odpowiedzi"), c.warning),
                    Tentative => (tr("Tentative answer", "Wstępna odpowiedź"), c.warning),
                    Unknown => (tr("Unresolved", "Nierozstrzygnięte"), c.warning),
                    Partial => (
                        tr("Partial answer", "Częściowa odpowiedź"),
                        Self::hint_accent(cx),
                    ),
                    Deferred => (t("Later"), c.warning),
                    Answered | Negative => (tr("Answered", "Odpowiedziano"), c.success),
                };
                let mut meta = row().gap_1p5().flex_wrap().child(Self::tag(label, color));
                if q.pending()
                    && !q.intent.is_empty()
                    && let Some((index, r)) = opportunities::history(&self.topics)
                        .iter()
                        .enumerate()
                        .rev()
                        .find(|(_, r)| r["id"] == key && r["intent"] == q.intent)
                    && let Some(label) = match opportunities::stage(r) {
                        Some(Stage::Unaddressed) if r["expired"] == true => {
                            Some(tr("Expired hint", "Wygasła podpowiedź"))
                        }
                        Some(Stage::Unaddressed) => Some(t("Unaddressed")),
                        Some(Stage::Pending) => Some(t("Pending")),
                        Some(Stage::Live) => Some(t("Hint")),
                        _ => None,
                    }
                {
                    meta = meta.child(Self::tag(label, Self::hint_accent(cx)));
                    if !expanded
                        && open
                        && opportunities::waiting(r)
                        && self.recording
                        && self.analysis_enabled()
                    {
                        meta = meta.child(
                            self.button(A::Promote(index), t("Show as hint"), cx)
                                .text_xs()
                                .px_0p5(),
                        );
                    }
                }
                if let Some((index, first, time, speaker)) = q.sources.first().and_then(location) {
                    let span = if let Some(start) = first {
                        q.sources
                            .iter()
                            .skip(1)
                            .filter_map(location)
                            .filter_map(|(_, span, _, _)| span)
                            .fold(start, store::TurnSpan::cover)
                            .range()
                    } else {
                        match q.sources.last().and_then(location) {
                            Some((_, Some(last), _, _)) => format!("{time}–{}", last.end_time()),
                            Some((_, _, end, _)) if end != time => format!("{time}–{end}"),
                            _ => time.to_owned(),
                        }
                    };
                    meta = meta.child(
                        self.control_in(
                            &format!("spoken-{n}-{i}/"),
                            jump(&self.turns[index], first),
                            t("Show in transcript"),
                            false,
                            true,
                            cx,
                        )
                        .label(format!(
                            "{} · {span}",
                            crate::i18n::current().speaker(speaker)
                        ))
                        .text_xs()
                        .px_0p5(),
                    );
                }
                let mut block = column()
                    .gap_1()
                    .pl_2()
                    .border_l_2()
                    .border_color(color)
                    .child(meta)
                    .child(
                        div()
                            .id(format!("spoken-question-{n}-{i}"))
                            .test_support()
                            .font_weight(FontWeight::MEDIUM)
                            .whitespace_normal()
                            .child(q.text.clone()),
                    );
                shown.push(hint_key(&q.text));
                if !q.known.is_empty() {
                    block = block.child(div().whitespace_normal().child(q.known.clone()));
                    shown.push(hint_key(&q.known));
                }
                if q.state == Partial {
                    for gap in &q.gaps {
                        if !shown.contains(&hint_key(gap)) {
                            block = block.child(
                                self.small(format!("{} · {gap}", t("Still open")))
                                    .text_color(c.warning),
                            );
                            shown.push(hint_key(gap));
                        }
                    }
                }
                if q.pending() && self.analysis_enabled() {
                    block = block.child(
                        row().child(
                            self.button(
                                A::AskPrivately(n, i),
                                tr("Ask privately", "Zapytaj prywatnie"),
                                cx,
                            )
                            .px_0p5()
                            .text_xs()
                            .text_color(c.primary),
                        ),
                    );
                }
                details = details.child(block);
            }
            if questions_only {
                d = d.child(card.child(details));
                continue;
            }
            if !summary.is_empty()
                && !shown.contains(&hint_key(summary))
                && summary != gaps.join(" · ")
            {
                details = details.child(
                    div()
                        .id(("topic-summary", n))
                        .aria_label(summary.to_owned())
                        .test_support()
                        .line_height(px(20.))
                        .child(summary.to_owned()),
                );
                shown.push(hint_key(summary));
            }
            for gap in gaps {
                if !shown.contains(&hint_key(gap)) {
                    details = details.child(
                        self.small(format!("{} · {gap}", t("Still open")))
                            .text_color(c.warning),
                    );
                    shown.push(hint_key(gap));
                }
            }
            // Group after resolving each quote. One physical turn can now
            // contribute to several visible captions and vice versa.
            let mut proofs = BTreeMap::new();
            let mut legacy = vec![];
            let mut unlinked_earlier = BTreeMap::<&str, Vec<Earlier>>::new();
            let mut facts = Vec::new();
            for (i, fact) in item.related.iter().enumerate() {
                if let Some(index) = sources.resolve(fact.turn_id, &fact.quote) {
                    let span = sources.span(index, fact.turn_id, &fact.quote);
                    let proof = proofs.entry((index, span)).or_insert_with(|| Proof {
                        scope: format!("topic-{n}/fact-{i}/"),
                        ..Default::default()
                    });
                    proof.quotes.push(&fact.quote);
                    proof.facts.push(&fact.text);
                } else if !legacy.contains(&fact.quote.as_str()) {
                    legacy.push(fact.quote.as_str());
                }
                // An earlier reading stays at the caption it came from.
                for old in &fact.superseded {
                    if let Some(index) = sources.resolve(old.turn_id, &old.quote) {
                        let span = sources.span(index, old.turn_id, &old.quote);
                        let proof = proofs.entry((index, span)).or_insert_with(|| Proof {
                            scope: format!("topic-{n}/earlier-{}-{i}/", old.turn_id),
                            ..Default::default()
                        });
                        proof.quotes.push(&old.quote);
                        proof.earlier.push(Earlier::new(old));
                    } else {
                        if !legacy.contains(&old.quote.as_str()) {
                            legacy.push(&old.quote);
                        }
                        unlinked_earlier
                            .entry(&old.quote)
                            .or_default()
                            .push(Earlier::new(old));
                    }
                }
                if conversation::duplicates_note(&fact.text, &manual)
                    || shown.contains(&hint_key(&fact.text))
                    || (fact.kind == store::Kind::Question
                        && item
                            .questions
                            .iter()
                            .any(|q| q.sources.iter().any(|v| v["turn_id"] == fact.turn_id)))
                    || fact.kind == store::Kind::Observation && !summary.is_empty()
                {
                    continue;
                }
                shown.push(hint_key(&fact.text));
                let fact_row = row()
                    .id(format!("topic-fact-{n}-{i}"))
                    .aria_label(fact.text.clone())
                    .test_support()
                    .gap_1()
                    .items_start()
                    .child(Self::badge(fact.kind, cx))
                    .when_some(
                        tasks::action_label(&self.topics, item, fact, i),
                        |r, label| r.child(Self::tag(label, c.primary)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .whitespace_normal()
                            .child(fact.text.clone()),
                    );
                let owner = if matches!(fact.owner.as_str(), "self" | "Ja") {
                    tasks::local_owner(&self.topics)
                } else {
                    fact.owner.as_str()
                };
                let meta = [owner, fact.deadline.as_str()]
                    .into_iter()
                    .filter(|v| !v.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                let mut block = column().gap_1().child(fact_row);
                if !meta.is_empty() {
                    block = block.child(
                        div()
                            .id(format!("topic-meta-{n}-{i}"))
                            .test_support()
                            .child(self.small(meta)),
                    );
                }
                facts.push((fact.kind == store::Kind::Issue, block));
            }
            let issue_count = facts.iter().filter(|(issue, _)| *issue).count();
            if issue_count > 1
                && item
                    .fields
                    .get("summary")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
            {
                let mut issues = Vec::new();
                for (issue, block) in facts {
                    if issue {
                        issues.push(block);
                    } else {
                        details = details.child(block);
                    }
                }
                let show = self.session.topic_issues.contains(&key);
                let label = format!(
                    "{} · {}",
                    tr("Reported issues", "Zgłoszone problemy"),
                    issues.len()
                );
                details = details.child(
                    row().child(
                        self.disclosure_button(A::TopicIssues(n), label, show, cx)
                            .text_color(c.warning),
                    ),
                );
                if show {
                    details = details.child(column().gap_2().pl_2().children(issues));
                }
            } else {
                details = details.children(facts.into_iter().map(|(_, block)| block));
            }
            if let Some(indices) = threads.get(&key) {
                details = details.child(self.private_thread(&key, indices, cx));
            }
            details = details.child(self.topic_opportunities(&sources, &key, expanded, open, cx));
            for (i, r, quote) in history_sources(item) {
                let earlier = if let Some(index) = sources.proof(r) {
                    let proof = proofs
                        .entry((index, sources.proof_span(index, r)))
                        .or_insert_with(|| Proof {
                            scope: format!("topic-{n}/proof-{}/", i + 1),
                            ..Default::default()
                        });
                    proof.quotes.push(quote);
                    &mut proof.earlier
                } else {
                    if !legacy.contains(&quote) {
                        legacy.push(quote);
                    }
                    unlinked_earlier.entry(quote).or_default()
                };
                // Older meetings list the replaced wording on its quote.
                let revisions = r["revisions"].as_array().into_iter().flatten();
                for text in revisions.filter_map(Value::as_str) {
                    let text = text.to_owned();
                    let old = Earlier { text, quote };
                    if !earlier.contains(&old) {
                        earlier.push(old);
                    }
                }
            }
            if !item.quote.is_empty()
                && !proofs
                    .values()
                    .any(|p| p.quotes.contains(&item.quote.as_str()))
                && !legacy.contains(&item.quote.as_str())
            {
                legacy.push(&item.quote);
            }
            card = card.child(details);
            let total = proofs.len() + legacy.len();
            let has_history = opportunities::history(&self.topics).iter().any(|r| {
                r["id"] == key
                    && (!open && opportunities::waiting(r)
                        || matches!(
                            opportunities::stage(r),
                            Some(
                                Stage::Revised
                                    | Stage::Dismissed
                                    | Stage::Addressed
                                    | Stage::Withdrawn
                            )
                        ))
            });
            if total > 0 || has_history {
                let title = t("Discussion history");
                let label = if total > 0 {
                    format!("{title} · {total}")
                } else {
                    title.to_owned()
                };
                card = card.child(
                    row().pl_6().child(
                        self.disclosure_button(A::TopicHistory(n), label, expanded, cx)
                            .text_xs(),
                    ),
                );
                if expanded {
                    let mut log = column()
                        .gap_1()
                        .ml_8()
                        .pl_3()
                        .border_l_1()
                        .border_color(c.border);
                    for ((index, span), proof) in proofs {
                        let Some(line) = self.lines.get(index) else {
                            log = log.child(self.small(proof.quotes.join(" · ")));
                            continue;
                        };
                        let (time, who, _) = actions::split_line(line);
                        let time = span.map_or_else(|| time.to_owned(), store::TurnSpan::range);
                        let id = self.turns[index].turn_id;
                        let scope = match span {
                            Some(s) if self.turns[index].span != span => {
                                format!("{key}/{}/{}", s.start, s.end)
                            }
                            _ => key.clone(),
                        };
                        let reveal = self.session.expanded_quotes.contains(&(scope.clone(), id));
                        let speaker = crate::i18n::current().speaker(who);
                        let mut facts = Vec::new();
                        for fact in proof.facts {
                            if !facts.contains(&fact) {
                                facts.push(fact);
                            }
                        }
                        let mut account = column().pt_1().flex_1().min_w_0().whitespace_normal();
                        if !facts.is_empty() || proof.earlier.is_empty() {
                            let line = if facts.is_empty() {
                                speaker.to_owned()
                            } else {
                                facts.join(" · ")
                            };
                            account = account.child(
                                self.small(line.clone())
                                    .id(format!("topic-{n}/current-{id}"))
                                    .aria_label(line)
                                    .test_support(),
                            );
                        }
                        for (i, old) in proof.earlier.iter().enumerate() {
                            let label = old.label(reveal);
                            account = account.child(
                                self.small(label.clone())
                                    .id(format!("topic-{n}/earlier-{id}-{i}"))
                                    .aria_label(label)
                                    .test_support()
                                    .text_color(c.muted_foreground),
                            );
                        }
                        let toggle = self
                            .control(
                                A::TopicQuote(scope.clone(), id),
                                tr("Show or hide quotation", "Pokaż lub ukryj cytat"),
                                reveal,
                                true,
                                cx,
                            )
                            .aria_expanded(reveal)
                            .child(disclosure(reveal, cx))
                            .child(time.to_owned())
                            .min_h(px(24.))
                            .text_xs()
                            .px_0p5()
                            .text_color(c.primary);
                        log = log.child(
                            row()
                                .items_start()
                                .gap_1()
                                .child(toggle)
                                .child(account)
                                .child(
                                    self.control_in(
                                        &proof.scope,
                                        jump(&self.turns[index], span),
                                        format!("{} {time}", t("Show in transcript")),
                                        false,
                                        true,
                                        cx,
                                    )
                                    .label("↗")
                                    .text_xs()
                                    .px_1(),
                                ),
                        );
                        if reveal {
                            let raw = self.turns[index].visible();
                            log = log.child(
                                div()
                                    .id(if scope == key {
                                        format!("quote-{n}-{id}")
                                    } else {
                                        format!("quote-{n}-{id}-{scope}")
                                    })
                                    .test_support()
                                    .ml_3()
                                    .p_2()
                                    .bg(c.secondary)
                                    .rounded_md()
                                    .whitespace_normal()
                                    .child(format!("{speaker} · {raw}")),
                            );
                        }
                    }
                    for (i, quote) in legacy.into_iter().enumerate() {
                        if let Some(earlier) = unlinked_earlier.get(quote).filter(|r| !r.is_empty())
                        {
                            let text = earlier
                                .iter()
                                .map(|old| old.label(false))
                                .collect::<Vec<_>>()
                                .join("\n");
                            log = log.child(
                                self.small(text.clone())
                                    .id(format!("topic-{n}/revisions-{i}"))
                                    .aria_label(text)
                                    .test_support()
                                    .whitespace_normal(),
                            );
                        }
                        log = log.child(self.small(quote.to_owned()));
                    }
                    card = card.child(log);
                }
            }
            let action = |id, label: &str, help: &str| {
                self.control(id, label, false, true, cx)
                    .label(label.to_owned())
                    .tooltip(help.to_owned())
                    .text_color(c.muted_foreground)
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
                if self.recording && self.analysis_enabled() {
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
            if self.topics.topics.len() > 1 {
                controls = controls.child(action(
                    A::Merge(key.clone(), String::new()),
                    tr("Merge into…", "Połącz z…"),
                    tr("Choose the topic to keep", "Wybierz temat do zachowania"),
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
        if self.session.undo_topic.is_some() {
            d = d.child(self.button(A::UndoTopic, t("Undo"), cx));
        }
        d
    }

    pub(super) fn references_view(&self, cx: &Context<Self>) -> Div {
        let mut d = column().gap_2().flex_shrink_0();
        if !self.recording {
            d = d.child(self.button(
                A::Refs,
                format!("{} · {}", t("Reference files"), self.session.files.len()),
                cx,
            ));
        }
        if self.ui.references {
            d=d.child(self.small(t("Add TXT, MD or CSV files, or a folder of them. Minuta reads files directly in the folder and sends relevant excerpts with live analysis and questions.")))
                .child(row().gap_1().flex_wrap().child(self.button(A::FilesRef,t("＋ Add files"),cx))
                .child(self.button(A::FolderRef,t("＋ Add folder"),cx)));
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
            .filter(|h| h["at"].is_u64())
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
