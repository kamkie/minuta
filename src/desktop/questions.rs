use super::panels::profile;
use super::view::{column, row};
use super::*;
use gpui_kit::component::text::TextView;
impl Desktop {
    pub(super) fn qa(&self, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let mut answers = column()
            .id("answers")
            .track_scroll(&self.ui.answer_scroll)
            .gap_2p5()
            .overflow_y_scroll()
            .flex_1();
        let pending = self.session.active_question.as_ref();
        if self.questions.is_empty()
            && pending.is_none()
            && self.session.failed_questions.is_empty()
        {
            answers = answers.child(self.small(t(if self.recording {
                "What would you like to ask? You can also paste a screenshot."
            } else {
                "No saved questions yet. Ask about this meeting."
            })));
        }
        for (i, q) in self.questions.iter().enumerate() {
            if pending.is_some_and(|p| p.request_id == q.request_id) {
                continue;
            }
            let mut card = column()
                .flex_shrink_0()
                .gap_1p5()
                .p_2p5()
                .rounded_lg()
                .bg(c.sidebar);
            if let Some(reply) = q.reply_to.and_then(|n| self.questions.get(n)) {
                card = card.child(
                    self.small(format!("↪ {}", reply.question.trim()))
                        .truncate(),
                );
            }
            card = card
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(q.question.trim().to_owned()),
                )
                .child(self.small(format!(
                        "{} · {} · {} {}",
                        chrono::DateTime::parse_from_rfc3339(&q.at)
                            .map(|d| d
                                .format(tr("%Y-%m-%d · %H:%M", "%d.%m.%Y · %H:%M"))
                                .to_string())
                            .unwrap_or_else(|_| q.at.clone()),
                        t(if q.after { "After the meeting" } else { "Live" }),
                        q.model,
                        if q.image { t("With image") } else { "" }
                    )));
            let include = |action, added, label| {
                self.button(
                    action,
                    if added {
                        tr(
                            "Included in meeting note · Undo",
                            "W notatce ze spotkania · Cofnij",
                        )
                    } else {
                        label
                    },
                    cx,
                )
                .when(added, |b| b.primary())
            };
            card = card.child(row().child(include(
                A::IncludeQ(i),
                q.question_in_note,
                tr(
                    "Include question in meeting note",
                    "Uwzględnij pytanie w notatce",
                ),
            )));
            if let Some(answer) = &q.answer {
                card = card
                    .child(
                        row()
                            .gap_1()
                            .child(Self::tag(tr("AI answered", "Odpowiedź AI"), c.success)),
                    )
                    .child(TextView::markdown(("answer", i), answer.clone()))
                    .child(
                        row()
                            .flex_wrap()
                            .gap_1()
                            .child(self.button(
                                A::Reply(Some(i)),
                                tr("Reply to this answer", "Dopytaj o tę odpowiedź"),
                                cx,
                            ))
                            .child(include(
                                A::IncludeA(i),
                                q.in_note,
                                tr(
                                    "Include answer in meeting note",
                                    "Uwzględnij odpowiedź w notatce",
                                ),
                            )),
                    );
                if let Some([a, b]) = &q.merge_topics {
                    card = card.child(self.merge_offer(a, b, false, cx));
                }
            }
            if q.answer.is_none() && self.analysis_enabled() {
                let failed = self
                    .session
                    .failed_questions
                    .iter()
                    .position(|f| f.request_id == q.request_id);
                let label = t(if q.image && failed.is_none() {
                    "Retry with image"
                } else {
                    "Retry"
                });
                let action = failed.map_or(A::Retry(i), A::RetryFailed);
                card = card.child(self.small(t("No saved answer."))).child(
                    self.control(action, label, false, self.can_ask(), cx)
                        .child(label),
                );
            }
            answers = answers.child(card);
        }
        for (i, q) in self.session.failed_questions.iter().enumerate() {
            if self
                .questions
                .iter()
                .any(|saved| saved.request_id == q.request_id)
            {
                continue;
            }
            answers = answers.child(div().child(q.text.clone())).child(
                self.control(A::RetryFailed(i), t("Retry"), false, self.can_ask(), cx)
                    .child(t("Retry")),
            );
        }
        if let Some(q) = pending {
            answers = answers.child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(q.text.clone()),
            );
            if self.agent().is_some_and(crate::quality::Agent::answering) {
                answers = answers.child(
                    self.control_in("qa/", A::StopAnswer, t("Stop answer"), false, true, cx)
                        .label(t("Stop answer")),
                );
            }
            answers = answers.child(TextView::markdown(
                "pending",
                if self.output("ask").is_empty() {
                    t("Preparing an answer…").to_string()
                } else {
                    self.output("ask").to_owned()
                },
            ));
        }
        if let Some((words, result)) = &self.session.command_feedback {
            answers = answers.child(
                column()
                    .id("command-result")
                    .test_support()
                    .gap_1()
                    .child(self.small(tr("Private command", "Polecenie prywatne")))
                    .child(words.clone())
                    .child(div().whitespace_normal().child(result.clone())),
            );
        }
        let mut d = column()
            .flex_1()
            .gap_1p5()
            .child(answers.vertical_scrollbar(&self.ui.answer_scroll))
            .child(self.merge_tools(true, cx))
            .on_drop(cx.listener(|v, drop: &ExternalPaths, _, cx| {
                if let Some(file) = drop.paths().first()
                    && let Err(e) = v.consume_file(file, &A::Image)
                {
                    v.message = e;
                }
                cx.notify();
            }));
        if self.ui.command_notice && self.ui.notice.is_some() {
            d = d.child(self.notice_view(None, true, cx));
        }
        if !self.analysis_enabled() {
            return d.child(self.small(t("Analysis is off. Enable it in Models and account to ask questions via the API."))).child(self.button(A::Panel(Page::Models),t("Models and account"),cx));
        }
        if !self.recording {
            d = d.child(
                row()
                    .flex_wrap()
                    .justify_between()
                    .child(t("Ask about this meeting"))
                    .child(self.button(
                        A::Panel(Page::Models),
                        format!(
                            "{} · {}",
                            profile(&self.prefs.account),
                            self.question_model(cx)
                        ),
                        cx,
                    )),
            );
        }
        if self.recording && !self.session.direction.is_empty() {
            d = d.child(
                row()
                    .items_start()
                    .flex_shrink_0()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .bg(c.secondary)
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .child(
                                self.small(tr(
                                    "Private direction · this meeting",
                                    "Prywatna wskazówka · to spotkanie",
                                ))
                                .text_color(Self::hint_accent(cx)),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .line_clamp(3)
                                    .child(self.session.direction.clone()),
                            ),
                    )
                    .child(self.button(A::ClearDirection, tr("Clear", "Wyczyść"), cx)),
            );
        }
        let context = self
            .reply
            .and_then(|i| self.questions.get(i))
            .map(|q| {
                let time = chrono::DateTime::parse_from_rfc3339(&q.at)
                    .map(|d| d.format("%H:%M").to_string())
                    .unwrap_or_default();
                (
                    format!("{} · {time}", tr("Following up", "Dopytujesz")),
                    q.question.split_whitespace().collect::<Vec<_>>().join(" "),
                )
            })
            .or_else(|| {
                self.session
                    .ask_topic
                    .as_ref()
                    .and_then(|key| {
                        self.topics
                            .topics
                            .iter()
                            .find(|t| board::topic_key(t) == *key)
                    })
                    .map(|t| {
                        (
                            tr("Private question", "Pytanie prywatne").to_owned(),
                            t.title.clone(),
                        )
                    })
            });
        if let Some((title, text)) = context {
            d = d.child(
                row()
                    .items_start()
                    .flex_shrink_0()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .bg(c.secondary)
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .child(self.small(title).text_color(Self::hint_accent(cx)))
                            .child(div().text_sm().line_clamp(2).child(text)),
                    )
                    .child(
                        self.control(
                            A::Reply(None),
                            tr("Remove follow-up context · Esc", "Odłącz kontekst · Esc"),
                            false,
                            true,
                            cx,
                        )
                        .p_0()
                        .size(px(26.))
                        .child(view::icon(Glyph::X, 15., cx)),
                    ),
            );
        }
        if self.ui.show_prompt {
            d = d.child(self.field("ask_prompt", t("Answer instructions")));
        }
        let weak = cx.entity().downgrade();
        let editor = Textarea::new(&self.areas["question"])
            .h(px(65.))
            .aria_label(t("Question for the assistant"))
            .on_paste(move |item, _, cx| {
                let Some(image) = item.entries().iter().find_map(|e| {
                    if let ClipboardEntry::Image(img) = e {
                        Some(img.bytes.clone())
                    } else {
                        None
                    }
                }) else {
                    return false;
                };
                let weak = weak.clone();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |v, cx| v.attach_image(&image, cx));
                });
                true
            });
        let image = self.session.image.is_some();
        if self.session.editing_command.is_some() {
            let run = tr("Run edited command", "Wykonaj poprawione polecenie");
            return d
                .child(self.small(tr(
                    "Private command · Enter runs · Esc detaches",
                    "Polecenie prywatne · Enter wykonuje · Esc odłącza",
                )))
                .child(editor)
                .child(
                    row()
                        .gap_1()
                        .flex_wrap()
                        .child(self.button(
                            A::Reply(None),
                            tr("Switch to question", "Zmień na pytanie"),
                            cx,
                        ))
                        .child(
                            self.control(
                                A::Ask,
                                run,
                                false,
                                self.can_ask()
                                    && !image
                                    && !self.session.voice_pending
                                    && !self.get("question", cx).trim().is_empty(),
                                cx,
                            )
                            .primary()
                            .label(run),
                        ),
                );
        }
        d.child(editor)
            .child(
                self.small(
                    if self.reply.is_some() || self.session.ask_topic.is_some() {
                        tr(
                            "Enter sends · Shift+Enter new line · Esc detaches",
                            "Enter wysyła · Shift+Enter nowy wiersz · Esc odłącza",
                        )
                    } else {
                        tr(
                            "Enter sends · Shift+Enter new line",
                            "Enter wysyła · Shift+Enter nowy wiersz",
                        )
                    },
                )
                .whitespace_normal(),
            )
            .child(
                row()
                    .gap_1()
                    .flex_shrink_0()
                    .flex_wrap()
                    .when(self.recording && self.analysis_enabled() && !self.paused, |r| {
                        r.child(self.talk_button(talk::Destination::Question, cx))
                    })
                    .child(
                        self.control(
                            if image { A::ClearImage } else { A::Image },
                            t(if image { "Remove image" } else { "Add image" }),
                            false,
                            true,
                            cx,
                        )
                        .when(!image, |d| d.child("＋"))
                        .when_some(
                            self.session.image.as_ref(),
                            |d, data| {
                                d.child(
                                    img(Arc::new(Image::from_bytes(
                                        ImageFormat::Jpeg,
                                        data.clone(),
                                    )))
                                    .w(px(40.))
                                    .h(px(28.)),
                                )
                                .child("×")
                            },
                        ),
                    )
                    .child(
                        self.button(A::QaPrompt, tr("Prompt", "Instrukcja"), cx)
                            .when(self.ui.show_prompt, |b| b.primary()),
                    )
                    .child(div().flex_1())
                    .when(self.recording, |r| {
                        r.child(self.control(
                            A::Steer,
                            tr("Use this text to guide hints and answers for this meeting","Użyj tego tekstu, by ukierunkować podpowiedzi i odpowiedzi na tym spotkaniu"),
                            false,
                            !image && !self.session.finishing && !self.session.stopping && !self.get("question", cx).trim().is_empty(),
                            cx,
                        ).label(if self.session.direction.is_empty(){tr("Steer","Ukierunkuj")}else{tr("Replace direction","Zmień wskazówkę")}))
                    })
                    .child(
                        self.control(
                            A::Ask,
                            t("Ask"),
                            false,
                            self.can_ask() && !self.get("question", cx).trim().is_empty(),
                            cx,
                        )
                        .primary()
                        .with_size(gpui_kit::component::Size::Medium)
                        .px_3()
                        .label(t("Ask")),
                    ),
            )
    }
}
