//! Explicit audio second pass. Keep the original ASR layer for inspection.
use super::{view::column, *};
pub(super) struct RetryTurn {
    pub row: store::TranscriptTurn,
    pub proposal: Option<String>,
    token: Arc<()>,
}

impl Desktop {
    pub(super) fn audio_retry_control(&self, cx: &Context<Self>) -> Div {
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
                Some(text) => d
                    .child(self.small(tr("From audio", "Z nagrania")))
                    .child(text.clone())
                    .child(
                        self.button(
                            A::ApplyAudio,
                            tr("Apply correction", "Zastosuj poprawkę"),
                            cx,
                        )
                        .primary(),
                    ),
            };
        }
        let Some(row) = self
            .speaker_target
            .as_ref()
            .and_then(|(i, _)| self.turns.get(*i))
        else {
            return d;
        };
        if row.manual_edit.is_some() {
            return d.child(self.small(tr("Manually edited", "Poprawiono ręcznie")));
        }
        let label = tr(
            "Reinterpret this turn from audio",
            "Rozpoznaj wypowiedź ponownie",
        );
        d.child(
            self.control(
                A::RetryAudio,
                label,
                false,
                self.busy.is_none() && !self.session.stopping,
                cx,
            )
            .label(label),
        )
        .child(self.small(tr(
            "gpt-transcribe · Selected audio only · API charges apply",
            "gpt-transcribe · Tylko wybrany fragment · Opłata za API",
        )))
    }

    pub(super) fn retry_audio(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let Some((i, line)) = self.speaker_target.as_ref() else {
            return Ok(());
        };
        let index = *i;
        let Some(row) = self
            .turns
            .get(index)
            .filter(|r| r.manual_edit.is_none() && self.lines.get(index) == Some(line))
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
            .push_str("\nTranscribe the selected utterance. Nearby terminology: ");
        for r in self
            .turns
            .iter()
            .skip(index.saturating_sub(3))
            .take(index.min(3))
        {
            settings.context.extend(r.visible().chars().take(180));
            settings.context.push(' ');
        }
        let token = Arc::new(());
        self.session.reinterpret = Some(RetryTurn {
            row: row.clone(),
            proposal: None,
            token: token.clone(),
        });
        self.meeting_event(json!({"kind":"reinterpret_requested","turn_id":row.turn_id}));
        self.task(
            w,
            cx,
            move |b| async move {
                let dir = store::folder(&b.root, &id)?;
                let active = b
                    .recording
                    .lock()
                    .unwrap()
                    .as_ref()
                    .filter(|s| s.meeting.id == id)
                    .map(|s| (s.audio_file.clone(), s.feed.lock().unwrap().offset_ms));
                let pcm = crate::quality::Archive::selected_audio(&dir, index, &row, active)?;
                let mut sent = 0;
                let response = live::replay(&settings, &pcm, &mut sent).await;
                if sent > 0 {
                    crate::update_bill(&b, &dir, &id, |report| {
                        report.repair(sent);
                        Ok(())
                    })?;
                }
                let value = response?.split_whitespace().collect::<Vec<_>>().join(" ");
                if value.is_empty() || value == row.visible() {
                    return Err(tr(
                        "No alternative transcription found.",
                        "Nie znaleziono innej transkrypcji.",
                    )
                    .into());
                }
                Ok(value)
            },
            move |v, result, _, _| {
                let Some(retry) = v
                    .session
                    .reinterpret
                    .as_mut()
                    .filter(|r| Arc::ptr_eq(&r.token, &token))
                else {
                    return;
                };
                match result {
                    Ok(words) => retry.proposal = Some(words),
                    Err(error) => {
                        v.session.reinterpret = None;
                        v.message = error;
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
        row.display_text = text.clone();
        row.correction = Some(store::Correction {
            heard: row.raw_text.clone(),
            likely: text.clone(),
            source: "reinterpret".into(),
            reason: "repair".into(),
            confidence: 1.,
            vocabulary: false,
        });
        self.apply_corrections(vec![row], cx)?;
        self.session.revision += 1;
        self.session.socket.invalidate();
        self.discard_held_hints();
        self.session.inspect_pending = true;
        self.close_modal(w, cx);
        self.save_topics(cx)?;
        self.meeting_event(json!({"kind":"reinterpret_applied","turn_id":id}));
        self.ui
            .confirm(tr("Transcript corrected", "Poprawiono transkrypcję"));
        if self.prefs.analysis && self.has_meeting_speech() {
            self.session.recheck = Some(id);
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
                v.apply_audio(w, cx).unwrap();
                let saved = store::document(&v.backend.root.join(v.id.as_ref().unwrap())).unwrap();
                assert_eq!(saved.turns[0].raw_text, row.raw_text);
                assert_eq!(saved.turns[0].visible(), "Corrected");
                assert_eq!(saved.turns[0].evidence_text(), "Corrected");
            })
        });
    }
}
