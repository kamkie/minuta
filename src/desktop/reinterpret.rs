//! Explicit audio second pass. Keep the original ASR layer for inspection.
use super::{view::column, *};
fn wording(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}
pub(super) struct RetryTurn {
    pub row: store::TranscriptTurn,
    pub proposal: Option<String>,
    token: Arc<()>,
}

impl Desktop {
    // A group clip can replace one caption only after a complete merge.
    fn shares_clip(&self, row: &store::TranscriptTurn) -> bool {
        row.resegment.as_ref().is_some_and(|s| {
            self.turns.iter().any(|other| {
                other.turn_id != row.turn_id && s.group.contains(&other.turn_id) && !other.hidden()
            })
        })
    }

    fn preview_model(&self, line: &str, cx: &Context<Self>) -> Option<String> {
        (self.analysis_enabled()
            && self.prefs.auto_repair
            && (self.prefs.automatic || self.prefs.auto_notes)
            && !self.session.failed.contains(&"memory")
            && !live::muted_line(line))
        .then(|| self.get("memory_model", cx))
        .filter(|m| !m.trim().is_empty())
    }

    pub(super) fn audio_retry_control(&self, cx: &Context<Self>) -> Div {
        if self.private_meeting() {
            return column();
        }
        let mut d = column().gap_1();
        if let Some(retry) = &self.session.reinterpret {
            d = d
                .child(self.small(tr("Current transcript", "Bieżąca transkrypcja")))
                .child(retry.row.visible().to_owned());
            return match &retry.proposal {
                None => d.child(self.small(tr(
                    "Listening to this turn again…",
                    "Ponownie rozpoznaję wypowiedź…",
                ))),
                Some(proposed) => {
                    let changed = wording(&self.get("edit", cx));
                    let original = wording(retry.row.visible());
                    let apply = tr("Apply correction", "Zastosuj poprawkę");
                    d.child(self.field(
                        "edit",
                        if *proposed == original {
                            tr(
                                "Same result · Edit to correct it",
                                "Ten sam wynik · Wpisz poprawkę",
                            )
                        } else {
                            tr(
                                "From audio · Edit before applying",
                                "Z nagrania · Możesz poprawić wynik",
                            )
                        },
                    ))
                    .child(
                        self.control(
                            A::ApplyAudio,
                            apply,
                            false,
                            !changed.is_empty() && changed != original,
                            cx,
                        )
                        .primary()
                        .label(apply),
                    )
                }
            };
        }
        let Some(row) = self
            .speaker_target
            .as_ref()
            .and_then(|(i, _)| self.turns.get(*i))
        else {
            return d;
        };
        if let Some((_, error)) = self
            .session
            .reinterpret_error
            .as_ref()
            .filter(|(id, _)| *id == row.turn_id)
        {
            d = d.child(
                div()
                    .id("reinterpret-reason")
                    .test_support()
                    .aria_label(error.clone())
                    .text_color(cx.theme().colors.danger)
                    .child(error.clone()),
            );
        }
        if row.manual_edit.is_some() {
            return d.child(self.small(tr("Manually edited", "Poprawiono ręcznie")));
        }
        if self.shares_clip(row) {
            return d.child(self.small(tr(
                "Audio shared across captions",
                "Wspólne nagranie kilku wypowiedzi",
            )));
        }
        let astra = tr("Reinterpret with Astra", "Rozpoznaj z Astrą");
        d = d
            .child(
                self.control(
                    A::RetryAstra,
                    astra,
                    false,
                    self.busy.is_none() && !self.session.stopping,
                    cx,
                )
                .w_full()
                .label(astra),
            )
            .child(self.small(tr(
                "Selected audio and vocabulary to OpenAI · Codex plan",
                "Wybrany fragment i słownik do OpenAI · plan Codex",
            )));
        let label = tr(
            "Reinterpret this turn from audio",
            "Rozpoznaj wypowiedź ponownie",
        );
        let review = self
            .speaker_target
            .as_ref()
            .and_then(|(_, line)| self.preview_model(line, cx));
        let d = d
            .child(
                self.control(
                    A::RetryAudio,
                    label,
                    false,
                    self.busy.is_none() && !self.session.stopping,
                    cx,
                )
                .w_full()
                .child(
                    view::left_row()
                        .child(view::icon(Glyph::Headphones, 16., cx))
                        .child(label),
                ),
            )
            .child(self.small(tr(
                "gpt-transcribe · Clip and nearby text · Paid API",
                "gpt-transcribe · Fragment i sąsiedni tekst · Płatne API",
            )));
        match review {
            Some(model) => d.child(self.small(format!(
                "{} · {model}",
                tr(
                    "Text review with context · Thinking",
                    "Korekta tekstu z kontekstem · Myślenie",
                )
            ))),
            None => d,
        }
    }

    pub(super) fn retry_audio(
        &mut self,
        astra: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let Some((i, line)) = self.speaker_target.as_ref() else {
            return Ok(());
        };
        let index = *i;
        let Some(row) = self
            .turns
            .get(index)
            .filter(|r| {
                r.manual_edit.is_none()
                    && !self.shares_clip(r)
                    && self.lines.get(index) == Some(line)
            })
            .cloned()
        else {
            return Err(changed());
        };
        if self.session.reinterpret.is_some() || self.busy.is_some() || self.session.stopping {
            return Ok(());
        }
        let id = self.id.clone().ok_or_else(changed)?;
        let mut settings = self.config(cx);
        settings.model = "gpt-transcribe".into();
        settings.polish_context = true;
        settings
            .context
            .push_str("\nTranscribe this single utterance in the languages spoken.");
        let active = self
            .backend
            .recording
            .lock()
            .unwrap()
            .as_ref()
            .filter(|s| s.meeting.id == id)
            .map(|s| (s.audio_file.clone(), s.feed.clone()));
        let task = if active.is_some() {
            "reinterpret_live"
        } else {
            "reinterpret"
        };
        let active = active.filter(|(_, feed)| {
            row.span
                .is_some_and(|s| s.start >= feed.lock().unwrap().offset_ms)
        });
        if let Some((_, feed)) = &active {
            crate::quality::context::for_row(
                &mut settings.context,
                &row,
                &self.turns,
                &self.lines,
                feed.lock().unwrap().offset_ms,
            );
        }
        settings.context.push('\n');
        let mut subjects = self
            .topics
            .topics
            .iter()
            .filter_map(|t| {
                let distance = t
                    .related
                    .iter()
                    .filter(|h| h.turn_id != row.turn_id)
                    .filter_map(|h| self.turns.iter().position(|r| r.turn_id == h.turn_id))
                    .map(|i| i.abs_diff(index))
                    .min()?;
                (distance <= 8 && !t.related.iter().any(|h| h.turn_id == row.turn_id))
                    .then_some((distance, &t.title))
            })
            .collect::<Vec<_>>();
        subjects.sort_by_key(|(distance, _)| *distance);
        for (_, title) in subjects.into_iter().take(3) {
            settings.context.push_str("Topic: ");
            settings.context.extend(title.chars().take(100));
            settings.context.push('\n');
        }
        if let Some((old, _)) = self.session.reinterpret_error.take()
            && let Some(i) = self.turns.iter().position(|t| t.turn_id == old)
        {
            self.list.remeasure_items(i..i + 1);
        }
        let token = Arc::new(());
        self.session.reinterpret = Some(RetryTurn {
            row: row.clone(),
            proposal: None,
            token: token.clone(),
        });
        let turn_id = row.turn_id;
        let proofreader = self.preview_model(line, cx);
        let engine = if astra {
            "gpt-6.3-astra"
        } else {
            "gpt-transcribe"
        };
        self.meeting_event(
            json!({"kind":"reinterpret_requested","turn_id":turn_id,"model":engine}),
        );
        self.task(
            w,
            cx,
            move |b| async move {
                let result: Result<String> = async {
                    let dir = store::folder(&b.root, &id)?;
                    let pcm = crate::quality::Archive::selected_audio(&dir, index, &row, active, &mut settings.context)?;
                    if astra {
                        return crate::quality::reinterpret_astra(&pcm,&settings,|charge| {
                            crate::update_bill(&b,&dir,&id,|report| {
                                report.astra(charge,true);
                                Ok(())
                            })
                        }).await;
                    }
                    let mut sent = 0;
                    let response = live::replay(&settings, &pcm, &mut sent).await;
                    if sent > 0 {
                        crate::update_bill(&b, &dir, &id, |report| {
                            report.repair(sent);
                            Ok(())
                        })?;
                    }
                    let value=wording(&response?);
                    if value.is_empty() {
                        return Err(tr(
                            "No alternative transcription found.",
                            "Nie znaleziono innej transkrypcji.",
                        )
                        .into());
                    }
                    if let Some(model)=proofreader {
                        return crate::quality::review_reading(&b.root,&model,&settings,&row,&value,|charge,plan|{
                            crate::update_bill(&b,&dir,&id,|report|{
                                report.record(task,model.trim(),charge,plan);
                                Ok(())
                            })
                        }).await;
                    }
                    Ok(value)
                }
                .await;
                crate::diagnostics::meeting_event(&b.root,&id,json!({
                    "kind":"reinterpret_result","turn_id":turn_id,"model":engine,
                    "outcome":match &result { Ok(words) if *words==wording(row.visible())=>"unchanged", Ok(_)=>"proposed",Err(_)=>"failed" },
                    "proposal":result.as_ref().ok()
                }));
                Ok(result)
            },
            move |v, result, w, cx| {
                let Some(retry) = v
                    .session
                    .reinterpret
                    .as_mut()
                    .filter(|r| Arc::ptr_eq(&r.token, &token))
                else {
                    return;
                };
                match result.flatten() {
                    Ok(words) => {
                        retry.proposal = Some(words.clone());
                        v.set("edit", words, w, cx);
                    }
                    Err(error) => {
                        v.session.reinterpret = None;
                        v.session.reinterpret_error=Some((turn_id,format!("{engine} · {error}")));
                        if let Some(i)=v.turns.iter().position(|t|t.turn_id==turn_id){
                            v.list.remeasure_items(i..i+1);
                        }
                        cx.notify();
                    }
                }
            },
        );
        Ok(())
    }

    pub(super) fn apply_audio(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let Some(retry) = &self.session.reinterpret else {
            return Ok(());
        };
        let Some(text) = &retry.proposal else {
            return Ok(());
        };
        let Some((i, line)) = &self.speaker_target else {
            return Err(changed());
        };
        if self.busy.is_some()
            || self.session.stopping
            || self.session.finishing
            || self.streams.contains_key("final")
            || self.turns.get(*i) != Some(&retry.row)
            || self.lines.get(*i) != Some(line)
            || retry.row.manual_edit.is_some()
        {
            return Err(changed());
        }
        let mut row = retry.row.clone();
        let id = row.turn_id;
        let edited = wording(&self.get("edit", cx));
        if edited.is_empty() || edited == wording(row.visible()) {
            return Err(tr(
                "Edit the suggestion or cancel to keep the current wording.",
                "Popraw propozycję lub anuluj, aby zachować obecną treść.",
            )
            .into());
        }
        row.remember_evidence();
        if edited != *text {
            row.manual_edit = Some(edited.clone());
        }
        if let Some(s) = &mut row.resegment {
            s.text.clone_from(&edited);
        } else {
            row.display_text.clone_from(&edited);
        }
        row.memory_edits.clear();
        row.correction = Some(store::Correction {
            heard: row.raw_text.clone(),
            likely: edited,
            source: "reinterpret".into(),
            reason: "repair".into(),
            confidence: 1.,
            vocabulary: false,
        });
        let review = self.session.reinterpret.take();
        if let Err(error) = self.apply_corrections(vec![row], cx) {
            self.session.reinterpret = review;
            return Err(error);
        }
        self.session.revision += 1;
        self.session.socket.invalidate("reinterpret");
        self.discard_held_hints();
        self.session.inspect_pending = true;
        self.close_turn_menu();
        self.save_topics(cx)?;
        self.meeting_event(json!({"kind":"reinterpret_applied","turn_id":id}));
        self.ui
            .confirm(tr("Transcript corrected", "Poprawiono transkrypcję"));
        if self.analysis_enabled() && self.has_meeting_speech() {
            self.session.recheck = Some(id);
            self.session.recheck_retried = false;
            self.request("memory", w, cx)?;
        }
        Ok(())
    }
}
fn changed() -> String {
    tr(
        "Select the updated turn.",
        "Wybierz zaktualizowaną wypowiedź.",
    )
    .into()
}

#[cfg(test)]
mod tests {
    use super::{A, Arc, RetryTurn, store};
    #[test]
    fn spacing_is_not_an_audio_change() {
        assert_eq!(super::wording("Two  words. \n"), "Two words.");
    }
    #[gpui_kit::test]
    fn audio_review_tracks_a_turn_across_late_insertions(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.captions("[00:05] Ada · Friday".into(), cx);
                v.click(A::Edit(0), w, cx);
                let row = v.turns[0].clone();
                v.session.reinterpret = Some(RetryTurn {
                    row: row.clone(),
                    proposal: None,
                    token: Arc::new(()),
                });
                v.update_captions(
                    "[00:02] Ja · When?\n[00:05] Ada · Friday".into(),
                    vec![store::TranscriptTurn::new(2, "When?"), row.clone()],
                    cx,
                );
                assert_eq!(v.editing, Some(1));
                assert_eq!(v.speaker_target.as_ref().unwrap().0, 1);
                assert_eq!(v.session.reinterpret.as_ref().unwrap().row, row);
                v.captions("[00:02] Ja · When?".into(), cx);
                assert!(v.session.turn_menu.is_none() && v.session.reinterpret.is_none());
                assert!(!v.message.is_empty());
            })
        });
    }

    #[gpui_kit::test]
    fn explicit_audio_review_preserves_the_original_and_rejects_stale_results(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.prefs.analysis = false;
                v.click(A::Edit(0), w, cx);
                let row = v.turns[0].clone();
                let mut stale = row.clone();
                stale.raw_text.push('!');
                v.session.reinterpret = Some(RetryTurn {
                    row: stale,
                    proposal: Some("Corrected".into()),
                    token: Arc::new(()),
                });
                assert!(v.apply_audio(w, cx).is_err());
                assert_eq!(v.turns[0], row);
                v.session.reinterpret.as_mut().unwrap().row = row.clone();
                v.set("edit", "Corrected", w, cx);
                v.apply_audio(w, cx).unwrap();
                assert!(v.message.is_empty());
                let saved = store::document(&v.backend.root.join(v.id.as_ref().unwrap())).unwrap();
                assert_eq!(saved.turns[0].raw_text, row.raw_text);
                assert_eq!(saved.turns[0].visible(), "Corrected");
                assert_eq!(saved.turns[0].evidence_text(), "Corrected");
            })
        });
    }
    #[gpui_kit::test]
    fn failed_reinterpretation_stays_by_the_caption_with_an_astra_retry(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use super::Tab;
        use gpui_kit::test::TestWindowExt;
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.session.tab = Tab::Full;
                v.click(A::Edit(0), w, cx);
                v.click(A::TurnActions(true), w, cx);
                v.click(A::RetryAudio, w, cx);
            })
        });
        f.until(cx, |v| v.pending == 0);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                let (turn, message) = v.session.reinterpret_error.as_ref().unwrap();
                assert_eq!(*turn, v.turns[0].turn_id);
                assert!(message.starts_with("gpt-transcribe · "));
                v.click(A::CloseTurn, w, cx);
            });
            w.render_frame(cx);
            assert!(
                w.find("reinterpret-error")
                    .label()
                    .unwrap()
                    .contains("gpt-transcribe")
            );
            w.click("reinterpret-retry-astra", cx);
        });
        f.until(cx, |v| v.pending == 0);
        f.run(cx, |v, _, cx| {
            assert!(
                v.read(cx)
                    .session
                    .reinterpret_error
                    .as_ref()
                    .unwrap()
                    .1
                    .starts_with("gpt-6.3-astra")
            );
            v.update(cx, |v, cx| {
                let mut row = v.turns[0].clone();
                row.edit_wording("New wording".into());
                v.update_captions("[00:02] Ja · New wording".into(), vec![row], cx);
                assert!(v.session.reinterpret_error.is_none());
            });
        });
    }
}
