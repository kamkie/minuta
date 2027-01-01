//! Opt-in Astra Live that patches the meeting through the `minuta` tools.
//! Calls arrive from Tokio and run here, on the thread that owns the meeting.
use super::{
    agent_tools::{self, Engine, Meeting},
    *,
};
use crate::quality::{DrainReview, Listener, LiveInterruption, ToolCall, ToolSource};
use store::TranscriptTurn;

#[cfg(test)]
pub(super) mod replay;
#[cfg(test)]
pub(super) mod tests;

const NOTE_INTERVAL_MS: u64 = 50_000;

// Only an unfinished request carries its original guidance into a retry.
// An accepted card is reconsidered separately, when it leaves the screen.
#[derive(Clone, PartialEq)]
enum HintRetry {
    Automatic,
    Requested {
        voice: Option<String>,
        priority: String,
    },
}

impl HintRetry {
    fn for_run(run: &hints::HintRun) -> Self {
        if run.requested && !run.voice_handled {
            Self::Requested {
                voice: run.voice_request.clone(),
                priority: run.priority.clone(),
            }
        } else {
            Self::Automatic
        }
    }
}

struct PendingRetry {
    // A turn already underway when the edit landed has the old caption.
    after_request: u64,
    changed: std::collections::BTreeSet<u64>,
    released: bool,
    retry: HintRetry,
    // User actions can accept a sibling even if the stream never finishes.
    voice_previews: Vec<usize>,
}

#[derive(Default)]
pub(super) struct DeltaLive {
    pub engine: Engine,
    // A board-only batch must not advance the saved draft's speech cursor.
    pub defer_note: bool,
    pub review_at: Option<u64>,
    // New speech allows one more review, whether due now or deferred.
    retry_available: bool,
    pub refreshing: bool,
    // Captions the current batch covers, including the agent's corrections.
    covered: Option<(Vec<String>, Vec<TranscriptTurn>)>,
    // Skip defers these captions to a future update without leaving a job
    // running. Do not count the intervening silence as processing time.
    pub skipped: std::collections::BTreeSet<u64>,
    // Cards that arrived while the user was reading another one.
    queued: Vec<usize>,
    // At least one card must retire when the reader leaves.
    pub(super) retire_after_reading: bool,
    // The same card owns the retry through hover, release and publication.
    retries: std::collections::BTreeMap<usize, PendingRetry>,
}

impl DeltaLive {
    pub(super) fn sync_preview_retries(&mut self, run: &hints::HintRun, cards: &[Hint]) {
        if run.corrected_previews.is_empty() {
            return;
        }
        let answers = cards
            .iter()
            .filter(|h| run.preview.contains(&h.hint_id) && run.voice_preview(h))
            .map(|h| h.hint_id)
            .collect::<Vec<_>>();
        // A steer keeps the same request ID and the original source snapshot.
        // Replace the guidance even for cards already released by the reader.
        for id in &run.corrected_previews {
            if let Some(pending) = self.retries.get_mut(id) {
                pending.retry = HintRetry::for_run(run);
                pending.voice_previews.clone_from(&answers);
            }
        }
    }

    fn defer_retry(
        &mut self,
        h: &Hint,
        after_request: u64,
        retry: HintRetry,
        changed: &std::collections::BTreeSet<u64>,
    ) {
        let pending = self.retries.entry(h.hint_id).or_insert(PendingRetry {
            after_request,
            released: false,
            retry: HintRetry::Automatic,
            voice_previews: vec![],
            changed: Default::default(),
        });
        if matches!(retry, HintRetry::Requested { .. }) {
            pending.retry = retry;
        }
        pending.after_request = after_request;
        pending.changed.extend(
            h.source_turn_ids
                .iter()
                .copied()
                .filter(|id| changed.contains(id)),
        );
    }

    pub(super) fn cancel_retry(&mut self, id: usize) {
        self.retries.remove(&id);
        for pending in self.retries.values_mut() {
            if pending.voice_previews.contains(&id) {
                pending.retry = HintRetry::Automatic;
                pending.voice_previews.clear();
            }
        }
    }

    fn published_hints(
        &mut self,
        request: u64,
        deliberate: bool,
        out: &agent_tools::Outcome,
        cards: &[Hint],
        topics: &store::MeetingTopics,
    ) {
        // A later operation can revise or resolve a show in the same
        // commit. A queued card is hidden until release but still Live.
        let shown = cards
            .iter()
            .filter(|h| {
                out.shown_hints.contains(&h.hint_id)
                    && (!h.hidden || self.queued.contains(&h.hint_id))
                    && h.record
                        .and_then(|i| opportunities::history(topics).get(i))
                        .and_then(opportunities::stage)
                        == Some(Stage::Live)
            })
            .collect::<Vec<_>>();
        if shown.is_empty() {
            return;
        }
        // A newer explicit request takes precedence unless the reply tried
        // to replace this card and the reader blocked it. In that case, as
        // for passive suggestions, check what the whole batch actually saved.
        self.retries.retain(|id, pending| {
            if pending.after_request >= request {
                return true;
            }
            if !out.blocked_hints.contains(id)
                && (deliberate || matches!(pending.retry, HintRetry::Automatic))
            {
                return false;
            }
            let Some(old) = cards.iter().find(|h| h.hint_id == *id) else {
                return true;
            };
            !shown.iter().any(|h| {
                // A shared background caption is insufficient. A passive
                // result must address this subject and the edited evidence.
                h.hint_id == *id
                    || hints::same_topic(topics, old, h)
                        && h.source_turn_ids
                            .iter()
                            .any(|turn| pending.changed.contains(turn))
            })
        });
    }

    // One fresh batch can cover several withdrawals. Prefer the original
    // guidance of an unanswered request over an automatic refresh.
    fn take_retry(&mut self) -> Option<HintRetry> {
        let next = self
            .retries
            .values()
            .filter(|p| p.released)
            .max_by_key(|p| match &p.retry {
                HintRetry::Automatic => (0, p.after_request),
                HintRetry::Requested { voice, priority } => (
                    if voice.is_some() || !priority.is_empty() {
                        2
                    } else {
                        1
                    },
                    p.after_request,
                ),
            })?
            .retry
            .clone();
        self.retries.retain(|_, pending| !pending.released);
        Some(next)
    }

    pub(super) fn note_due(
        &mut self,
        now: u64,
        updated: Option<u64>,
        review: bool,
        new_speech: bool,
    ) -> bool {
        let deadline = updated.map(|last| last.saturating_add(NOTE_INTERVAL_MS));
        self.defer_note =
            !review && !self.engine.note.is_empty() && deadline.is_some_and(|at| now < at);
        self.retry_available |= new_speech;
        if !self.defer_note {
            // A newer review takes the place of any scheduled one.
            self.review_at = None;
        } else if new_speech {
            self.review_at = deadline;
        }
        !self.defer_note
    }

    fn retry_review(&mut self, now: u64) {
        if std::mem::take(&mut self.retry_available) {
            self.review_at = Some(now.saturating_add(NOTE_INTERVAL_MS));
        }
    }
}

/// MINUTA_ASTRA_DELTA overrides the saved choice for scripted comparisons.
pub(super) fn override_mode() -> Option<bool> {
    match std::env::var("MINUTA_ASTRA_DELTA").ok()?.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

fn same_words(a: &TranscriptTurn, b: &TranscriptTurn) -> bool {
    a.turn_id == b.turn_id && a.raw_text == b.raw_text && a.manual_edit == b.manual_edit
}

impl Desktop {
    pub(super) fn delta_live(&self) -> bool {
        override_mode().unwrap_or(self.prefs.astra_live_delta)
    }

    /// Records plan usage of a session that patches this meeting.
    pub(super) fn bill_sink(&self, id: String) -> crate::quality::Bill {
        let app = self.backend.clone();
        Box::new(move |mode, charge| {
            let dir = store::folder(&app.root, &id)?;
            crate::bill_once(&app, &dir, &id, |report| {
                report.record(mode, "gpt-6.3-astra", charge, true);
                Ok(())
            })
            .inspect_err(|error| {
                crate::diagnostics::log_event(
                    &app,
                    &id,
                    json!({"kind":"billing_failed","mode":mode,"error":error}),
                );
            })
        })
    }

    pub(super) fn start_delta(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else { return };
        let summary = store::folder(&self.backend.root, &id)
            .and_then(|dir| store::saved_summary(&dir))
            .unwrap_or_default();
        let (listener, calls) =
            Listener::delta(agent_tools::functions(), summary, self.bill_sink(id));
        self.session.drafts.listener = Some(listener);
        self.session.drafts.delta = Some(Default::default());
        self.serve_tools(calls, w, cx);
    }

    /// Answer the calls of a session until it closes.
    pub(super) fn serve_tools(
        &mut self,
        mut calls: tokio::sync::mpsc::UnboundedReceiver<crate::quality::ToolRequest>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = self.generation;
        cx.spawn_in(w, async move |view, cx| {
            while let Some(request) = calls.recv().await {
                // The server can finish in the same read as a steer response.
                // Reconcile against the run chosen by its acknowledgment.
                if request.final_hint()
                    && let Ok(Some(mut steering)) = view.update(cx, |v, _| {
                        v.session
                            .drafts
                            .agent
                            .as_ref()?
                            .steering
                            .as_ref()
                            .map(|s| s.subscribe())
                    })
                {
                    let _ = steering.changed().await;
                }
                // Stop and reload replace the meeting from disk. Apply the call
                // to the result, not to the state about to be discarded.
                while view
                    .update(cx, |v, _| v.generation == generation && v.busy.is_some())
                    .unwrap_or_default()
                    && !request.abandoned()
                {
                    cx.background_executor()
                        .timer(Duration::from_millis(25))
                        .await;
                }
                if request.abandoned() {
                    continue;
                }
                // The turn may have ended while this call was queued.
                let _ = view.update_in(cx, |v, w, cx| {
                    let source = request.source;
                    request.apply(|call| {
                        if v.generation == generation {
                            v.apply_delta_call(call, source, Some(w), cx)
                        } else {
                            closed()
                        }
                    });
                });
            }
        })
        .detach();
    }

    /// Orientation for the next batch, taken with the captions it will cover.
    pub(super) fn delta_batch(&mut self) -> Option<Value> {
        let batch = self.orientation()?;
        self.session.drafts.delta.as_mut()?.covered =
            Some(((*self.lines).clone(), (*self.turns).clone()));
        Some(batch)
    }

    /// Current state for a session. A request that is already running keeps
    /// the captions it covers.
    pub(super) fn orientation(&mut self) -> Option<Value> {
        let agent = self.agent().is_some();
        let mut delta = self.session.drafts.delta.take()?;
        let mut meeting = Meeting {
            topics: &mut self.topics,
            transcript: &self.transcript,
            rows: &self.turns,
            agent: None,
            voice_choices: &self.meter["voiceChoices"],
            notes: None,
            hints: &mut self.hints,
            run: None,
            hold: false,
            writable: false,
            recording: false,
            private_command: false,
            ms: 0,
        };
        let state = if agent {
            let mut state = delta.engine.briefing(&mut meeting);
            if self
                .agent()
                .is_some_and(crate::quality::Agent::recovery_pending)
            {
                state["note"] = delta.engine.note.state(true);
            }
            state
        } else {
            delta.engine.header(&mut meeting)
        };
        let edited = delta.engine.edited(&self.transcript, &self.turns);
        self.session.drafts.delta = Some(delta);
        Some(if agent {
            // Stays local. The session knows which captions its thread lacks.
            // A wording edit on a joined caption also changes its evidence.
            // This local metadata controls application order, not the prompt.
            let joined = self
                .turns
                .iter()
                .filter(|row| row.resegment.is_some())
                .map(|row| row.turn_id)
                .collect::<Vec<_>>();
            json!({"state":state,"document":assistant::agent_turns(&self.transcript, &self.turns),"joined":joined})
        } else {
            json!({"state":state,"edited_turns":edited})
        })
    }

    /// Current caption revision, for an agent that only edits captions.
    pub(super) fn transcript_revision(&mut self) -> Option<u64> {
        self.orientation()?["state"]["transcript_rev"].as_u64()
    }

    #[cfg(test)]
    pub(super) fn delta_call(&mut self, call: &ToolCall, cx: &mut Context<Self>) -> Value {
        self.apply_delta_call(call, ToolSource::Update, None, cx)
    }

    /// A call of the audio lane next to the agent.
    #[cfg(test)]
    pub(super) fn editor_call(&mut self, call: &ToolCall, cx: &mut Context<Self>) -> Value {
        self.apply_delta_call(call, ToolSource::Editor, None, cx)
    }

    /// Apply one call completely or leave the meeting unchanged.
    fn apply_delta_call(
        &mut self,
        call: &ToolCall,
        source: ToolSource,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> Value {
        let command = source == ToolSource::PrivateCommand;
        if command
            && (!self.recording
                || self.paused
                || self.session.stopping
                || !self.session.voice_pending)
        {
            return closed();
        }
        if command && call.tool == "private_command" {
            let Some(w) = window else { return closed() };
            return self.execute_command_ops(&call.arguments, w, cx);
        }
        if command && call.tool == "command_state"
            || source == ToolSource::Update && call.tool == "agent_state" && self.agent().is_some()
        {
            let Some(mut delta) = self.orientation() else {
                return closed();
            };
            if let Some(live) = &self.session.drafts.delta {
                delta["state"]["note"] = live.engine.note.state(true);
            }
            if call.arguments["background"] == true {
                let visible = delta["document"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|t| t["hidden"] != true && t["muted"] != true)
                    .filter_map(|t| t["turn_id"].as_u64())
                    .collect::<std::collections::BTreeSet<_>>();
                for (row, topic) in delta["state"]["topics"]
                    .as_array_mut()
                    .into_iter()
                    .flatten()
                    .zip(&self.topics.topics)
                {
                    row["summary"] = json!(topic.fields.get("summary"));
                    row["facts"] = topic
                        .related
                        .iter()
                        .filter(|h| h.kind != store::Kind::Question && visible.contains(&h.turn_id))
                        .map(|h| {
                            json!({"entry_id":h.entry_id,"kind":h.kind,"text":h.text,
                                "turn_id":h.turn_id,"owner":h.owner,"deadline":h.deadline})
                        })
                        .collect();
                }
            }
            return delta;
        }
        let manual = self.get("manual", cx);
        let (hold, ms) = (self.hold_presentation(), self.ms());
        let writable = !self.session.stopping;
        let Some(delta) = &self.session.drafts.delta else {
            return closed();
        };
        let mut engine = delta.engine.clone();
        engine.separate_editor = source == ToolSource::Editor;
        let mut topics = self.topics.clone();
        let mut cards = self.hints.clone();
        let mut run = if command {
            Some(hints::HintRun {
                requested: true,
                invited: true,
                goal: self.get("goal", cx),
                prior: cards
                    .iter()
                    .filter(|h| !h.hidden && !h.pinned)
                    .map(|h| (h.hint_id, h.clone()))
                    .collect(),
                ..Default::default()
            })
        } else {
            self.session.hint_run.clone()
        };
        let current = || {
            self.session
                .active
                .get("memory")
                .is_some_and(|tag| tag.snapshot_revision == self.session.revision)
                && run.as_ref().is_some_and(|r| r.goal == self.get("goal", cx))
                && delta.covered.as_ref().is_some_and(|(_, rows)| {
                    let mut live = self.turns.iter();
                    // The parallel editor can fix spelling while a hint is in
                    // flight. Match the same source and user edits as Sent.
                    rows.iter().all(|row| live.any(|now| same_words(row, now)))
                })
        };
        let live = writable && self.recording && !self.session.finishing;
        let recording = live
            && !self.paused
            && (command || self.agent().is_none() || call.tool != "hint" || current());
        let mut meeting = Meeting {
            topics: &mut topics,
            transcript: &self.transcript,
            rows: &self.turns,
            agent: self.agent(),
            voice_choices: &self.meter["voiceChoices"],
            notes: (command || self.session.update_highlights).then_some(manual.as_str()),
            hints: &mut cards,
            run: run.as_mut(),
            hold,
            writable,
            recording,
            private_command: command,
            ms,
        };
        if source == ToolSource::Preview {
            if !meeting.recording
                || !self
                    .agent()
                    .is_some_and(crate::quality::Agent::preview_active)
                || hold
                || meeting.run.as_ref().is_none_or(|r| r.preview_at.is_some())
            {
                return closed();
            }
            engine.preview(&mut meeting, &call.arguments);
            for mut card in cards.into_iter().skip(self.hints.len()) {
                // Until commit, a newly assigned topic ID has no meaning on
                // the real board. A pin or dismissal must not save that ID.
                if !hints::subject_open(&self.topics, &card) {
                    card.topic.clear();
                }
                self.hints.push(card);
            }
            if let (Some(delta), Some(run)) = (&mut self.session.drafts.delta, &run) {
                delta.sync_preview_retries(run, &self.hints);
            }
            self.session.hint_run = run;
            cx.notify();
            return Value::Null;
        }
        let mut out = engine.call(&mut meeting, call);
        if out.board {
            let queued = cards
                .iter()
                .filter(|h| h.hidden && !self.hints.iter().any(|old| old.hint_id == h.hint_id))
                .map(|h| h.hint_id)
                .collect::<Vec<_>>();
            let previous = std::mem::replace(&mut self.hints, cards);
            if let Err(error) = self.commit_topics(topics, cx) {
                self.hints = previous;
                return self.unsaved(error, cx);
            }
            if let Some(delta) = &mut self.session.drafts.delta {
                delta.queued.extend(queued);
                // This save is durable even if the rest of the turn fails.
                if source == ToolSource::Update
                    && !out.shown_hints.is_empty()
                    && let Some(tag) = self.session.active.get("memory")
                    && let Some(run) = &mut run
                {
                    if run.saved_voice_answer(&call.arguments["ops"], &out.reply["results"]) {
                        run.voice_handled = true;
                        delta.sync_preview_retries(run, &self.hints);
                    }
                    delta.published_hints(
                        tag.request_id,
                        run.requested && !run.repair,
                        &out,
                        &self.hints,
                        &self.topics,
                    );
                }
            }
            if !out.undo_status.is_empty() {
                self.session.undo_topic = Some(TopicUndo::Status(out.undo_status));
            }
        }
        // Ranking state follows the cards, so a failed save can be retried.
        if !command {
            self.session.hint_run = run;
        }
        if !out.transcript_changes.is_empty() {
            let ids = out
                .transcript_changes
                .iter()
                .map(|r| r.turn_id)
                .collect::<std::collections::BTreeSet<_>>();
            let before = self.turns.clone();
            if let Err(error) = self.apply_wording(out.transcript_changes, true, cx) {
                return self.unsaved(error, cx);
            }
            // Only retire after the edit has been saved. A single-session reply
            // can already be using the correction it applies after hint_ops.
            if engine.separate_editor {
                let mut changed = std::collections::BTreeSet::new();
                for (old, new) in before.iter().zip(self.turns.iter()) {
                    if old.visible() == new.visible() {
                        continue;
                    }
                    let spelling = old.resegment == new.resegment
                        && out.spelling_only.get(&new.turn_id) == Some(&true);
                    if let Some(agent) = self.agent() {
                        agent.editor_change(new.turn_id, old.visible(), new.visible(), spelling);
                        if new.hidden()
                            && let Some(run) = &mut self.session.hint_run
                        {
                            run.joined_sources.insert(new.turn_id);
                        }
                    }
                    if !spelling {
                        changed.insert(new.turn_id);
                    }
                }
                self.retire_corrected_hints(&changed, cx);
            }
            if !engine.separate_editor && self.agent().is_some() {
                // The session records the wording that its thread chose.
                out.reply["captions"] = assistant::turns(&self.transcript, &self.turns, 0)
                    .into_iter()
                    .filter(|t| t["turn_id"].as_u64().is_some_and(|id| ids.contains(&id)))
                    .collect();
            }
            // The note already reflects the agent's own corrections.
            if !engine.separate_editor
                && let Some((lines, rows)) = self
                    .session
                    .drafts
                    .delta
                    .as_mut()
                    .and_then(|d| d.covered.as_mut())
            {
                for (line, row) in self.lines.iter().zip(self.turns.iter()) {
                    if ids.contains(&row.turn_id)
                        && let Some(i) = rows.iter().position(|r| r.turn_id == row.turn_id)
                    {
                        rows[i] = row.clone();
                        lines[i].clone_from(line);
                    }
                }
            }
        }
        if out.note {
            let text = engine.note.summary();
            if let Some(listener) = &self.session.drafts.listener {
                listener.publish_note(engine.note.title(), text.clone());
            }
            self.session.drafts.title = titled(&engine.note);
            if text.is_empty() {
                self.session.drafts.ready = None;
            } else if let Some(draft) = &mut self.session.drafts.ready {
                draft.text = text;
            }
        }
        if let Some(delta) = &mut self.session.drafts.delta {
            if !command && self.session.drafts.agent.is_some() && call.tool == "note_patch" {
                if out.reply["status"] == "ok" {
                    delta.defer_note = false;
                    delta.review_at = None;
                } else if !delta.defer_note {
                    // The turn succeeded. Keep accepted edits and let the next
                    // review use the receipt instead of replaying operations.
                    delta.defer_note = true;
                    // The recording clock resumes with the meeting.
                    if live {
                        delta.retry_review(ms);
                    }
                }
            }
            delta.engine = engine;
        }
        cx.notify();
        out.reply
    }

    fn unsaved(&mut self, error: String, cx: &mut Context<Self>) -> Value {
        self.message.clone_from(&error);
        cx.notify();
        json!({"status":"error","code":"save_failed","message":error})
    }

    /// The batch is complete. Accept the note as covering its captions unless
    /// somebody else changed them meanwhile.
    pub(super) fn finish_delta(&mut self, snapshot: &str, rows: &[TranscriptTurn]) {
        let interruption = self
            .agent()
            .and_then(crate::quality::Agent::take_interruption);
        let answered = self.agent().map(crate::quality::Agent::covered);
        let drain_review = self
            .agent()
            .and_then(crate::quality::Agent::take_drain_review);
        let now = self.ms();
        let end = rows.len();
        let Some(delta) = &mut self.session.drafts.delta else {
            return;
        };
        let Some((lines, covered)) = delta.covered.take() else {
            return;
        };
        let delivered = &covered[..end.min(covered.len())];
        delta.engine.deliver(&lines.join("\n"), delivered);
        let ids = delivered.iter().map(|r| r.turn_id);
        if let Some(reason) = interruption {
            match reason {
                LiveInterruption::Skipped => {
                    delta.review_at = None;
                    delta.retry_available = false;
                    delta.skipped.extend(ids);
                }
                LiveInterruption::NoReply { pending } => {
                    if !pending {
                        delta.skipped.extend(ids);
                    }
                    // A timed-out board turn keeps the existing deadline.
                    // A timed-out review uses the same budget as a refusal.
                    if !delta.defer_note
                        && self.recording
                        && !self.session.stopping
                        && !self.session.finishing
                    {
                        delta.retry_review(now);
                    }
                }
            }
            return;
        }
        // A successful review can also return an empty note_ops array.
        match drain_review {
            Some(DrainReview::Complete) => {
                delta.defer_note = false;
                delta.review_at = None;
            }
            Some(DrainReview::Rejected)
                if self.recording && !self.session.stopping && !self.session.finishing =>
            {
                // The last clips can change a note after their text was
                // covered. Give that review one retry even during silence.
                delta.defer_note = true;
                delta.retry_available = true;
                delta.retry_review(now);
            }
            _ => {}
        }
        if !delta.defer_note {
            delta.retry_available = false;
        }
        // A concurrent audio edit can invalidate the note snapshot even
        // though the main lane has finished processing these physical turns.
        for id in ids.chain(answered.into_iter().flatten()) {
            delta.skipped.remove(&id);
            self.session.drafts.covered.insert(id);
        }
        if delta.defer_note
            || self.turns.len() < end
            || covered.len() < end
            || snapshot.lines().count() < end
            || !covered[..end]
                .iter()
                .zip(self.turns.iter())
                .all(|(a, b)| same_words(a, b))
        {
            return;
        }
        let speech = crate::notes::speech(&self.lines[..end].join("\n"), &self.turns[..end]);
        if speech != crate::notes::speech(&lines[..end].join("\n"), &covered[..end]) {
            return;
        }
        let note = &delta.engine.note;
        self.session.drafts.updated_ms = Some(now);
        self.session.drafts.title = titled(note);
        self.session.drafts.ready = (!note.is_empty()).then(|| crate::notes::Draft {
            speech,
            text: note.summary(),
        });
    }

    /// The correction may be the last thing we hear. Reuse the normal
    /// scheduler without waiting for the next batch of remote speech.
    pub(super) fn retry_corrected_hints(&mut self, run: &hints::HintRun) {
        if !self.recording || self.session.finishing || self.session.stopping {
            return;
        }
        let retry = if run.timing.shown == 0 {
            HintRetry::for_run(run)
        } else {
            HintRetry::Automatic
        };
        // Pinning or dismissing a preview cancels its retry. A different
        // stale card in the final reply can still need the original request.
        let covered = self.session.drafts.delta.as_ref().is_some_and(|delta| {
            run.corrected_previews.iter().any(|id| {
                delta
                    .retries
                    .get(id)
                    .is_some_and(|pending| retry == HintRetry::Automatic || pending.retry == retry)
            })
        });
        if covered {
            self.retry_released_hints();
        } else {
            self.schedule_hint_retry(retry);
        }
    }

    pub(super) fn retry_released_hints(&mut self) {
        if !self.session.hint_requested
            && let Some(retry) = self
                .session
                .drafts
                .delta
                .as_mut()
                .and_then(DeltaLive::take_retry)
        {
            self.schedule_hint_retry(retry);
        }
    }

    fn schedule_hint_retry(&mut self, retry: HintRetry) {
        if !self.recording
            || self.session.finishing
            || self.session.stopping
            || self.session.hint_requested
        {
            return;
        }
        if let HintRetry::Requested { voice, priority } = retry {
            self.session.hint_requested = true;
            self.session.hint_repair = true;
            self.session.voice_hint = voice;
            self.session.priority = priority;
        } else if self.prefs.automatic {
            self.session.listening_due = 0;
            self.session.hint_due = Some(self.ms());
        }
    }

    fn retire_corrected_hints(
        &mut self,
        changed: &std::collections::BTreeSet<u64>,
        cx: &mut Context<Self>,
    ) {
        let hold = self.hold_presentation();
        let Some(delta) = &mut self.session.drafts.delta else {
            return;
        };
        if changed.is_empty() && !delta.retire_after_reading {
            return;
        }
        delta.retire_after_reading = false;
        let hidden_changed =
            !changed.is_empty() && opportunities::retire_hidden(&mut self.topics, changed);
        let mut withdrew_live = false;
        let mut pins_changed = false;
        for h in &mut self.hints {
            if h.hidden && !delta.queued.contains(&h.hint_id) {
                if h.retiring {
                    delta.cancel_retry(h.hint_id);
                }
                continue;
            }
            let affected = h.source_turn_ids.iter().any(|id| changed.contains(id));
            if !h.retiring && !affected {
                continue;
            }
            let live = h
                .record
                .and_then(|i| opportunities::history(&self.topics).get(i))
                .and_then(opportunities::stage)
                == Some(Stage::Live);
            if affected {
                // Capture an unfinished request before an unrelated final
                // card can obscure which preview the correction retired.
                let preview = self
                    .session
                    .hint_run
                    .as_mut()
                    .filter(|run| h.record.is_none() && run.preview.contains(&h.hint_id));
                let eligible = live || preview.is_some();
                let retry = if let Some(run) = preview {
                    run.corrected_previews.insert(h.hint_id);
                    HintRetry::for_run(run)
                } else if live && h.requested {
                    // A saved card retains only the fact it was requested.
                    HintRetry::Requested {
                        voice: None,
                        priority: String::new(),
                    }
                } else {
                    HintRetry::Automatic
                };
                if delta.retries.contains_key(&h.hint_id)
                    || eligible
                        && (self.prefs.automatic || matches!(retry, HintRetry::Requested { .. }))
                {
                    delta.defer_retry(h, self.session.next_request, retry, changed);
                }
            }
            if h.pinned {
                pins_changed |= !h.retiring;
                h.retiring = true;
                continue;
            }
            h.retiring = hold && !h.hidden;
            if h.retiring {
                delta.retire_after_reading = true;
                continue;
            }
            delta.queued.retain(|id| *id != h.hint_id);
            h.hidden = true;
            if let Some(run) = &mut self.session.hint_run {
                run.prior.retain(|(id, _)| *id != h.hint_id);
                run.preview.retain(|id| *id != h.hint_id);
                run.preview_requests.remove(&h.hint_id);
            }
            if let Some(pending) = delta.retries.get_mut(&h.hint_id) {
                pending.released = true;
            }
            if live {
                opportunities::change(&mut self.topics, h, Stage::SourceChanged);
                withdrew_live = true;
            }
            cx.notify();
        }
        if let Some(run) = &self.session.hint_run {
            delta.sync_preview_retries(run, &self.hints);
        }
        if let Some(A::Hide(i) | A::Pin(i)) = &self.session.undone
            && self
                .hints
                .get(*i)
                .is_some_and(|h| opportunities::outdated(&self.topics, h))
        {
            self.session.undone = None;
        }
        let result = if pins_changed {
            self.persist_pins(cx)
        } else if withdrew_live || hidden_changed {
            self.save_topics(cx)
        } else {
            return;
        };
        if let Err(error) = result {
            self.message = error;
        }
    }

    pub(super) fn reveal_queued_hints(&mut self, cx: &mut Context<Self>) {
        if self.hold_presentation() {
            return;
        }
        self.retire_corrected_hints(&Default::default(), cx);
        let Some(delta) = &mut self.session.drafts.delta else {
            return;
        };
        for id in std::mem::take(&mut delta.queued) {
            let live = |h: &Hint| {
                h.record
                    .and_then(|i| opportunities::history(&self.topics).get(i))
                    .and_then(opportunities::stage)
                    == Some(Stage::Live)
            };
            if let Some(h) = self.hints.iter_mut().find(|h| h.hint_id == id && live(h)) {
                h.hidden = !self.recording;
            }
        }
    }
}

// An empty title would be saved as an empty TITLE line.
fn titled(note: &agent_tools::Note) -> Option<String> {
    (!note.title().is_empty()).then(|| note.title().to_owned())
}

fn closed() -> Value {
    json!({"status":"error","code":"meeting_closed","message":"The meeting is no longer live."})
}
