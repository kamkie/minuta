//! On-device notes. Four-minute drafts seed synthesis. Astra Live produces
//! a publishable note with each board update.
use super::*;
use crate::{notes, quality::Archive};

const INTERVAL: u64 = 240_000;

#[derive(Default)]
pub(super) struct Drafts {
    pub ready: Option<notes::Draft>,
    // Recording clock when a live note was accepted, not the end of the last clip.
    pub updated_ms: Option<u64>,
    // Physical turns processed for lag. Note freshness is tracked separately.
    pub covered: std::collections::BTreeSet<u64>,
    // The same for updates that refreshed live notes, and for text drafts.
    pub noted: std::collections::BTreeSet<u64>,
    pub drafted: std::collections::BTreeSet<u64>,
    pub writing: bool,
    pub listener: Option<crate::quality::Listener>,
    /// Tool-driven Astra Live. None uses full snapshots.
    pub delta: Option<delta::DeltaLive>,
    pub agent: Option<agent::AgentLive>,
    pub title: Option<String>,
    next: u64,
    failures: u32,
    pub refining: bool,
    prepared: Option<Refinement>,
}

impl Drafts {
    /// Text to show. A patched note stays visible while captions change.
    pub(super) fn working(&self) -> Option<String> {
        if let Some(delta) = &self.delta {
            let note = &delta.engine.note;
            return (!note.is_empty()).then(|| note.render());
        }
        self.ready.as_ref().map(|draft| draft.text.clone())
    }
    pub(super) fn unavailable(&self) -> bool {
        self.next == u64::MAX
    }
    fn failed(&mut self, now: u64, error: &notes::Failure) {
        self.next = if matches!(error, notes::Failure::Transient(_)) {
            let delay = 30_000u64 << self.failures.min(3);
            self.failures = self.failures.saturating_add(1);
            now.saturating_add(delay)
        } else {
            u64::MAX
        };
    }
    pub(super) fn next_after(&mut self, ms: u64) {
        self.next = ms.saturating_add(INTERVAL);
    }
}

struct Refinement {
    before: Archive,
    after: Archive,
    text: String,
    turns: Vec<store::TranscriptTurn>,
}

impl Desktop {
    pub(super) fn astra_notes(&self, cx: &App) -> bool {
        self.mode() == Mode::Device
            && self.analysis_enabled()
            && self.prefs.final_notes
            && crate::pricing::base_model(&self.get("final_model", cx)) == "gpt-6.3-astra"
    }

    pub(super) fn draft_mode(&self) -> &'static str {
        match self
            .prefs
            .profiles
            .get(&self.prefs.account)
            .and_then(|p| p.get("astra_notes"))
            .map(String::as_str)
        {
            Some("after") => "after",
            Some("audio") => "audio",
            Some("live") => "live",
            Some("session") => "session",
            Some("agent") => "agent",
            _ => "after",
        }
    }

    // A draft may complete while Stop drains the last words or board
    // update. Once final synthesis has started the bill still belongs to
    // the original meeting but its draft is no longer a UI result.
    pub(super) fn accepting_drafts(&self) -> bool {
        self.recording || self.session.finishing && self.end_after
    }

    pub(super) fn live_drafts(&self, cx: &App) -> bool {
        self.astra_notes(cx) && self.draft_mode() != "after"
    }

    pub(super) fn maybe_draft(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let ms = self.ms();
        if self.session.stopping
            || self.session.drafts.listener.is_some()
            || self.session.drafts.writing
            || ms < self.session.drafts.next
            || !self.live_drafts(cx)
        {
            return;
        }
        let Some(id) = self.id.clone() else { return };
        let model = self.get("final_model", cx);
        let account = self.prefs.account.clone();
        let prompt = self.get("final_prompt", cx);
        // Keep the newest turns for the next update. Live word alignment
        // and optional audio corrections can still be revising them.
        let end = self
            .turns
            .iter()
            .take_while(|t| t.span.is_none_or(|s| s.end + 30_000 <= ms))
            .count();
        let prefix = self
            .transcript
            .lines()
            .take(end)
            .collect::<Vec<_>>()
            .join("\n");
        let speech = notes::speech(&prefix, &self.turns[..end]);
        let ids = self.turns[..end]
            .iter()
            .map(|t| t.turn_id)
            .collect::<Vec<_>>();
        let state = &mut self.session.drafts;
        let (previous, part) = notes::Draft::resume(state.ready.as_ref(), &speech);
        let covered = speech.lines().count() - part.lines().count();
        let part = notes::timed_speech(&prefix, &self.turns, covered);
        if part.trim().is_empty() {
            state.next = ms + 15_000;
            state.drafted.extend(ids);
            return;
        }
        let previous = previous.to_owned();
        state.writing = true;
        state.next = ms + INTERVAL;
        let generation = self.generation;
        let start = Instant::now();
        let mut extra = notes::Extra {
            live_digest: true,
            effort: "low".into(),
            goal: self.get("goal", cx),
            meeting_context: self.get("context", cx),
            ..Default::default()
        };
        extra.context =
            json!({"meeting_context":extra.meeting_context,"terms":self.get("words",cx)});
        self.log_fields(json!({"kind":"request_started","mode":"digest","turns":end}));
        self.task(
            w,
            cx,
            move |b| async move {
                let dir = store::folder(&b.root, &id)?;
                let key = notes::Account {
                    root: &b.root,
                    profile: &account,
                };
                let result = match notes::ask(
                    &key,
                    &model,
                    "digest",
                    &prompt,
                    &previous,
                    &part,
                    "",
                    &extra,
                    |_| {},
                )
                .await
                {
                    Ok(reply) => reply,
                    Err(error) => return Ok((Err(error), None)),
                };
                let billing = crate::update_bill(&b, &dir, &id, |report| {
                    report.record("digest", &model, result.charge.clone(), result.plan);
                    Ok(())
                });
                crate::diagnostics::log_event(
                    &b,
                    &id,
                    json!({
                        "kind":"model_usage", "mode":"digest", "plan":result.plan,
                        "input_tokens":result.charge.input, "cached_tokens":result.charge.cached,
                        "output_tokens":result.charge.output, "billing_saved":billing.is_ok(),
                    }),
                );
                let draft = result
                    .text
                    .map(|text| notes::Draft { speech, text })
                    .map_err(notes::Failure::from);
                Ok((draft, billing.err()))
            },
            move |v, result, _, cx| {
                if v.generation != generation {
                    return;
                }
                v.session.drafts.writing = false;
                let (draft, warning) =
                    result.unwrap_or_else(|e| (Err(notes::Failure::from(e)), None));
                if let Some(message) = warning {
                    v.message = message;
                    cx.notify();
                }
                if !v.accepting_drafts() {
                    let duration = start.elapsed().as_millis();
                    v.log_fields(
                        json!({"kind":"draft_superseded","mode":"digest","duration_ms":duration}),
                    );
                    return;
                }
                let now = v.ms();
                let drafts = &mut v.session.drafts;
                let ok = match draft {
                    Ok(draft) if !draft.text.trim().is_empty() => {
                        drafts.failures = 0;
                        let current = notes::speech(&v.transcript, &v.turns);
                        if draft.tail(&current).is_some() {
                            drafts.ready = Some(draft);
                            drafts.drafted.extend(ids);
                        }
                        true
                    }
                    Ok(_) => {
                        drafts.failed(now, &notes::Failure::Transient(String::new()));
                        false
                    }
                    Err(error) => {
                        drafts.failed(now, &error);
                        v.message = error.message();
                        false
                    }
                };
                let kind = if ok {
                    "request_finished"
                } else {
                    "request_failed"
                };
                let duration = start.elapsed().as_millis();
                v.log_fields(json!({"kind":kind,"mode":"digest","duration_ms":duration}));
                cx.notify();
            },
        );
    }

    // Only the read/compute part runs concurrently. Publish labels after the
    // note has been saved, with a second check against the actual disk layers.
    pub(super) fn refine_in_parallel(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else { return };
        self.session.pending_speakers = false;
        self.session.drafts.refining = true;
        let generation = self.generation;
        let start = Instant::now();
        self.task(
            w,
            cx,
            move |b| async move {
                let dir = store::folder(&b.root, &id)?;
                let meeting = store::read(&dir)?;
                let doc = store::document(&dir)?;
                let before =
                    Archive::load(&dir, &doc.transcript, meeting.duration, &meeting.language)?;
                let mut after = before.clone();
                after.analyze_speakers(&dir, true, |_, _| {}).await?;
                Ok(Refinement {
                    before,
                    after,
                    text: doc.transcript,
                    turns: doc.turns,
                })
            },
            move |v, result, _, cx| {
                if v.generation != generation {
                    return;
                }
                let duration = start.elapsed().as_millis();
                v.log_fields(json!({
                    "kind":"finish_with_speakers","duration_ms":duration,"ok":result.is_ok()
                }));
                v.session.drafts.prepared = result.ok();
                v.session.drafts.refining = v.session.drafts.prepared.is_some();
                cx.notify();
            },
        );
    }

    pub(super) fn publish_speakers(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if self.recording
            || self.session.finishing
            || !self.streams.is_empty()
            || self.busy.is_some()
        {
            return Ok(());
        }
        let Some(mut work) = self.session.drafts.prepared.take() else {
            return Ok(());
        };
        self.session.drafts.refining = false;
        let Some(id) = self.id.as_ref() else {
            return Ok(());
        };
        let dir = store::folder(&self.backend.root, id)?;
        let doc = {
            let _guard = self.backend.billing.lock().unwrap();
            let current = store::document(&dir)?;
            if current.transcript != work.text || current.turns != work.turns {
                drop(_guard);
                self.log("speaker_refinement_restarted");
                self.refine_in_parallel(w, cx);
                return Ok(());
            }
            work.after.finish_speakers(&dir, &work.before, &work.text)?;
            store::document(&dir)?
        };
        self.review = work.after.view();
        self.update_captions(doc.transcript, doc.turns, cx);
        self.save_topics(cx)?;
        cx.notify();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Archive, Drafts, Refinement, notes};
    #[test]
    fn draft_retry_is_bounded_and_distinguishes_terminal_failure() {
        let mut d = Drafts::default();
        for delay in [30_000, 60_000, 120_000, 240_000, 240_000] {
            d.failed(400, &notes::Failure::Transient("offline".into()));
            assert_eq!(d.next, delay + 400);
        }
        d.failed(400, &notes::Failure::Other("account".into()));
        assert!(d.unavailable());
    }

    #[gpui_kit::test]
    fn correction_during_refinement_restarts_from_the_current_document(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.session.drafts.refining = true;
                v.session.drafts.prepared = Some(Refinement {
                    before: Archive::default(),
                    after: Archive::default(),
                    text: "Superseded transcript".into(),
                    turns: vec![],
                });
                let old = v.transcript.clone();
                let pending = v.pending;
                v.session.finishing = true;
                v.publish_speakers(w, cx).unwrap();
                assert_eq!(v.pending, pending);
                assert!(v.session.drafts.prepared.is_some());
                v.session.finishing = false;
                v.publish_speakers(w, cx).unwrap();
                assert!(v.session.drafts.prepared.is_none());
                assert!(v.session.drafts.refining);
                assert_eq!(v.pending, pending + 1);
                assert_eq!(v.transcript, old);
            })
        });
    }
}
