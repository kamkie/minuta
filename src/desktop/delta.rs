//! Opt-in Astra Live that patches the meeting through the `minuta` tools.
//! Calls arrive from Tokio and run here, on the thread that owns the meeting.
use super::{
    agent_tools::{self, Edits, Engine, Meeting, Read},
    *,
};
use crate::quality::{DrainReview, Listener, LiveInterruption, ToolCall, ToolSource};
use store::TranscriptTurn;

#[cfg(test)]
pub(super) mod replay;
#[cfg(test)]
pub(super) mod tests;

const NOTE_INTERVAL_MS: u64 = 50_000;

/// Another chance for a hint whose evidence was corrected.
#[derive(Default)]
struct FollowUp {
    /// The user had asked for the withdrawn card.
    requested: bool,
    /// Voice and topic of an explicit request that is still unanswered.
    unanswered: Option<(Option<String>, String)>,
}

/// Captions a request was given: when, and with which wording.
#[derive(Default)]
struct Sent {
    at: Read,
    words: std::collections::BTreeMap<u64, String>,
}

impl Sent {
    /// A caption it was given earlier keeps its first wording.
    fn add(&mut self, rows: &[TranscriptTurn], edits: &Edits) {
        for row in rows {
            self.at.entry(row.turn_id).or_insert_with(|| {
                self.words.insert(row.turn_id, row.visible().to_owned());
                edits.len()
            });
        }
    }

    /// The agent knows the wording it chose itself, unless it has yet to
    /// learn about an earlier correction of that caption.
    fn reword(&mut self, before: &[TranscriptTurn], after: &[TranscriptTurn]) {
        for (old, new) in before.iter().zip(after) {
            if let Some(words) = self.words.get_mut(&old.turn_id)
                && words == old.visible()
            {
                new.visible().clone_into(words);
            }
        }
    }

    /// Captions that no longer say what the request was given. A correction
    /// that was taken back leaves it right.
    fn corrected(&self, rows: &[TranscriptTurn], edits: &Edits) -> std::collections::BTreeSet<u64> {
        let mut found = edits.corrected(0, &self.at);
        found.retain(|id| {
            let now = rows.iter().find(|r| r.turn_id == *id);
            now.map(TranscriptTurn::visible) != self.words.get(id).map(String::as_str)
        });
        found
    }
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
    edits: Edits,
    // A private command can run while the next update waits for its turn.
    update: Sent,
    command: Sent,
    // At most one is pending, however many hints a correction costs.
    follow_up: Option<FollowUp>,
}

impl DeltaLive {
    /// The running update has these captions in their current wording, unless
    /// it received them earlier.
    pub(super) fn read(&mut self, rows: &[TranscriptTurn]) {
        self.update.add(rows, &self.edits);
    }

    fn follow_up(&mut self, next: FollowUp) {
        let pending = self.follow_up.get_or_insert_default();
        pending.requested |= next.requested;
        if next.unanswered.is_some() {
            pending.unanswered = next.unanswered;
        }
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
        let delta = self.session.drafts.delta.as_mut()?;
        delta.covered = Some(((*self.lines).clone(), (*self.turns).clone()));
        delta.update = Sent::default();
        delta.read(&self.turns);
        // A newer request already works with the corrected captions.
        if self.session.hint_run.as_ref().is_some_and(|r| r.requested) {
            delta.follow_up = None;
        }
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
            json!({"state":state,"document":assistant::agent_turns(&self.transcript, &self.turns)})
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

    #[cfg(test)]
    pub(super) fn command_call(&mut self, call: &ToolCall, cx: &mut Context<Self>) -> Value {
        self.apply_delta_call(call, ToolSource::PrivateCommand, None, cx)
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
            if let Some(live) = &mut self.session.drafts.delta {
                delta["state"]["note"] = live.engine.note.state(true);
                if command {
                    live.command = Sent::default();
                    live.command.add(&self.turns, &live.edits);
                } else {
                    live.read(&self.turns);
                }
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
                command: true,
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
        if let Some(run) = &mut run {
            let sent = if command {
                &delta.command
            } else {
                &delta.update
            };
            run.read.clone_from(&sent.at);
            run.corrected = sent.corrected(&self.turns, &delta.edits);
        }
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
            if !out.undo_status.is_empty() {
                self.session.undo_topic = Some(TopicUndo::Status(out.undo_status));
            }
            if let Some(delta) = &mut self.session.drafts.delta {
                delta.queued.extend(queued);
            }
        }
        // Ranking state follows the cards, so a failed save can be retried.
        if !command {
            self.session.hint_run.clone_from(&run);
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
            if !engine.separate_editor
                && let Some(delta) = &mut self.session.drafts.delta
            {
                delta.update.reword(&before, &self.turns);
                delta.command.reword(&before, &self.turns);
            }
            self.mark_stale_hints(out.edits, cx);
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
        // An update settles this once it is complete.
        if command && let Some(run) = &run {
            self.follow_up_refused_hints(run);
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

    fn mark_stale_hints(&mut self, edits: Vec<agent_tools::Edit>, cx: &mut Context<Self>) {
        let Some(delta) = &mut self.session.drafts.delta else {
            return;
        };
        let from = delta.edits.len();
        delta.edits.extend(edits);
        let mut found = false;
        for h in &mut self.hints {
            if h.stale || delta.edits.corrected(from, &h.sources).is_empty() {
                continue;
            }
            h.stale = true;
            found = true;
            // A pinned card can outlast the recording.
            let stage = h
                .record
                .and_then(|i| opportunities::history(&self.topics).get(i))
                .and_then(opportunities::stage);
            if let Some(stage) = stage {
                opportunities::change(&mut self.topics, h, stage);
            }
        }
        if !found {
            return;
        }
        self.withdraw_stale_hints(cx);
        if let Err(error) = self.save_topics(cx) {
            self.message = error;
        }
    }

    /// Hide cards that rely on superseded wording. One that is pinned or being
    /// read stays until the user lets go of it.
    pub(super) fn withdraw_stale_hints(&mut self, cx: &mut Context<Self>) {
        let hold = self.hold_presentation();
        let mut withdrawn = Vec::new();
        for h in &mut self.hints {
            if !h.stale || h.pinned || hold && !h.hidden {
                continue;
            }
            if !h.hidden {
                h.hidden = true;
                cx.notify();
            }
            // A reply in progress can still offer a valid card in its place.
            if let Some(run) = &mut self.session.hint_run {
                run.prior.retain(|(id, _)| *id != h.hint_id);
                run.preview.retain(|id| *id != h.hint_id);
            }
            let stage = h
                .record
                .and_then(|i| opportunities::history(&self.topics).get(i))
                .and_then(opportunities::stage);
            if matches!(stage, Some(Stage::Live | Stage::Unaddressed)) {
                opportunities::change(&mut self.topics, h, Stage::Withdrawn);
                withdrawn.push(h.record);
            }
            // Expired cards were no longer on offer. The final reply decides
            // about a preview.
            if stage == Some(Stage::Live)
                && !h.retried
                && let Some(delta) = &mut self.session.drafts.delta
            {
                delta.follow_up(FollowUp {
                    requested: h.requested,
                    unanswered: None,
                });
            }
        }
        if withdrawn.is_empty() {
            return;
        }
        for history in withdrawn {
            self.log_fields(json!({"kind":"hint_withdrawn","history":history}));
        }
        if let Err(error) = self.save_topics(cx) {
            self.message = error;
        }
    }

    /// Nobody has to speak for the corrected wording to deserve a hint. Wait
    /// until the user has finished reading.
    pub(super) fn follow_up_stale_hint(&mut self) {
        if self.hold_presentation() {
            return;
        }
        let delta = self.session.drafts.delta.as_mut();
        let Some(next) = delta.and_then(|d| d.follow_up.take()) else {
            return;
        };
        if self.session.hint_requested {
            return;
        }
        if let Some((voice, priority)) = next.unanswered {
            self.session.hint_requested = true;
            self.session.voice_hint = voice;
            self.session.priority = priority;
        } else if self.prefs.automatic {
            self.session.hint_due = Some(self.ms());
        } else {
            // On demand covers only what the user asked for.
            self.session.hint_requested = next.requested;
        }
    }

    /// A card was refused because its evidence was corrected meanwhile.
    pub(super) fn follow_up_refused_hints(&mut self, run: &hints::HintRun) {
        let refused = || run.timing.decisions.iter().filter(|d| d.outdated());
        if refused().next().is_none() {
            return;
        }
        let asked = refused().any(|d| d.requested());
        // The user can still pin the preview of a refused card.
        for h in self.hints.iter_mut().filter(|h| h.stale) {
            if run.preview.contains(&h.hint_id) || refused().any(|d| d.proposes(&h.text)) {
                h.retried = true;
                let row = h
                    .record
                    .and_then(|i| opportunities::history(&self.topics).get(i));
                if let Some(stage) = row.and_then(opportunities::stage) {
                    opportunities::change(&mut self.topics, h, stage);
                }
            }
        }
        // The user has the answer of a private command and can repeat it.
        let open =
            !run.command && run.requested && !run.voice_handled && (asked || run.timing.shown == 0);
        if let Some(delta) = &mut self.session.drafts.delta {
            delta.follow_up(FollowUp {
                requested: asked,
                unanswered: open.then(|| (run.voice_request.clone(), run.priority.clone())),
            });
        }
    }

    pub(super) fn reveal_queued_hints(&mut self) {
        if self.hold_presentation() {
            return;
        }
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
