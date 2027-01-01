//! Astra Agent in the window: settings, the isolated audio lane, urgent
//! requests during a turn and the handover to Codex Desktop. Board, note and
//! hint updates arrive like those of the tool session, see delta.rs.
use super::{
    view::{column, row},
    *,
};
use crate::quality::{Activity, Agent, AgentConfig, AgentKind, Listener, WebSearch};
use std::collections::BTreeSet;

#[cfg(test)]
mod replay;
#[cfg(test)]
mod tests;

const EDITOR_CAPTIONS: usize = 24;
/// Recording time one batch collects, unless its captions fill up first.
const EDITOR_BATCH: u64 = 25_000;
const EDITOR_CONTEXT: usize = 4;
// Speech can be recorded but not readable yet.
const EDITOR_ATTEMPTS: u8 = 4;
const EDITOR_FAILURES: u8 = 3;
const EDITOR_DRAIN: Duration = Duration::from_secs(45);

pub(super) use crate::quality::AgentAudio;
use crate::quality::AgentOptions;

#[derive(Default)]
struct Editor {
    seen: BTreeSet<u64>,
    attempts: BTreeMap<u64, u8>,
    running: bool,
    next: u64,
    failures: u8,
    off: bool,
    // The single session takes over. It has read these captions as text and
    // will not hear them, so this lane still does.
    closing: Option<BTreeSet<u64>>,
    // Stop waits for the last corrections, but not for long. Saving the
    // recording counts, because the user waits for that too.
    until: Option<Instant>,
}

#[derive(Default)]
pub(super) struct AgentLive {
    staging: bool,
    // At most one memory request can still be running in the old mode.
    pub(super) previous_audio_request: Option<u64>,
    // After repeated transport failures, a timer alone cannot spend more
    // quota on the same captions. The next eligible turn can wake the queue.
    pub(super) retry_after_turn: Option<u64>,
    // Dropping the sender releases a final hint that arrived before the
    // desktop processed the steer acknowledgment.
    pub(super) steering: Option<tokio::sync::watch::Sender<()>>,
    // The server would not add input to the turn of this request.
    refused: Option<u64>,
    editor: Option<Editor>,
}

/// Instruction files Codex finds from the repository root down to the folder.
pub(super) fn instructions(dir: &Path) -> Vec<PathBuf> {
    let root = dir.ancestors().find(|d| d.join(".git").exists());
    let mut files = dir
        .ancestors()
        .take_while(|d| root.map_or(*d == dir, |root| d.starts_with(root)))
        .map(|d| d.join("AGENTS.md"))
        .filter(|file| file.is_file())
        .collect::<Vec<_>>();
    files.reverse();
    files
}

fn label(activity: Activity) -> &'static str {
    match activity {
        Activity::Connecting => tr("Connecting to Codex", "Łączę z Codex"),
        Activity::Orienting => tr("Reading the context folder", "Czytam folder kontekstu"),
        Activity::Thinking => tr("Analyzing", "Analizuję"),
        Activity::Reading => tr("Reading files", "Czytam pliki"),
        Activity::Searching => tr("Searching the web", "Przeszukuję sieć"),
        Activity::Writing => tr("Writing the update", "Piszę aktualizację"),
        Activity::Applying => tr("Updating notes", "Aktualizuję notatki"),
        Activity::Closing => tr("Preparing the Codex thread", "Przygotowuję wątek Codex"),
    }
}

impl Editor {
    /// An eligible caption that no audio batch has covered.
    fn wants(&self, row: &store::TranscriptTurn) -> bool {
        !self.off
            && !self.seen.contains(&row.turn_id)
            && self
                .closing
                .as_ref()
                .is_none_or(|rest| rest.contains(&row.turn_id))
            && row.manual_edit.is_none()
            && row.correction.is_none()
            && row.visible() == row.evidence_text()
    }
}

/// Only a permanent failure of the saved Codex session changes the route.
/// A writer conflict, timeout or local save failure keeps the same target.
pub(super) async fn use_question_fallback(
    request: &mut crate::Request,
    model: String,
    effort: String,
) -> bool {
    let Some(agent) = request.extra.listener.as_ref().and_then(Listener::as_agent) else {
        return false;
    };
    if !agent.followup_unavailable().await {
        return false;
    }
    request.extra.listener = None;
    request.extra.effort = effort;
    request.model = model;
    true
}

impl Desktop {
    pub(super) fn use_profile_questions(&mut self, cx: &App) {
        self.session.followup_unavailable = true;
        let model = self.question_model(cx);
        if let Some(Some(queued)) = self.session.queued.get_mut("ask") {
            queued.model = model;
        }
    }

    pub(super) fn agent(&self) -> Option<&Agent> {
        self.session.drafts.listener.as_ref()?.as_agent()
    }

    /// Whether the next recording starts an agent.
    pub(super) fn agent_mode(&self, cx: &App) -> bool {
        self.live_drafts(cx) && self.draft_mode() == "agent" && !self.private_meeting()
    }

    pub(super) fn agent_questions(&self) -> bool {
        self.analysis_enabled()
            && if self.recording {
                self.agent().is_some()
            } else {
                self.session.codex_thread.is_some() && !self.session.followup_unavailable
            }
    }

    pub(super) fn question_model(&self, cx: &App) -> String {
        if self.agent_questions() {
            "gpt-6.3-astra".into()
        } else {
            self.get("ask_model", cx)
        }
    }

    pub(super) fn question_listener(&self, id: &str) -> Option<Listener> {
        if !self.agent_questions() {
            return None;
        }
        if self.recording {
            return self.session.drafts.listener.clone();
        }
        let thread = self.session.codex_thread.clone()?;
        let config = AgentConfig {
            kind: AgentKind::Followup,
            adaptive_limit: None,
            context_dir: thread.cwd.is_absolute().then(|| thread.cwd.clone()),
            name: thread.title.clone(),
            thread: Some(thread),
            options: AgentOptions {
                audio: AgentAudio::Off,
                ..self.agent_options()
            },
            editor: None,
            previous: BTreeSet::new(),
            schema: agent_tools::update(),
        };
        Some(Listener::agent(config, vec![], self.bill_sink(id.to_owned())).0)
    }

    /// Problems that would stop the agent after the recording has begun.
    pub(super) fn check_agent(&self) -> Result<()> {
        match &self.prefs.agent_context_dir {
            Some(dir) if !dir.is_dir() => Err(localized_format!(
                crate::i18n::current(),
                "Context folder not found: {}. Choose another one or clear it.",
                "Nie znaleziono folderu kontekstu: {}. Wybierz inny lub usuń wybór.",
                dir.display()
            )),
            _ => Ok(()),
        }
    }

    fn agent_options(&self) -> AgentOptions {
        AgentOptions {
            web_search: self.prefs.agent_web_search,
            fast: self.agent().map_or(self.prefs.agent_fast, Agent::fast_mode),
            audio: self.prefs.agent_audio,
        }
    }

    fn needs_editor(&self) -> bool {
        self.prefs.agent_audio == AgentAudio::Ephemeral
    }

    pub(super) fn agent_settings_enabled(&self) -> bool {
        self.idle() || self.recording && self.agent().is_some() && !self.session.stopping
    }

    pub(super) fn refresh_agent_options(
        &mut self,
        fast: Option<bool>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(agent), Some(id)) = (self.agent().cloned(), self.id.clone()) else {
            return;
        };
        let mut options = self.agent_options();
        // An unrelated lane change should not retry a refused tier.
        if let Some(fast) = fast {
            options.fast = fast;
        }
        agent.configure(options);
        let generation = self.generation;
        self.task(
            w,
            cx,
            move |b| async move {
                let dir = store::folder(&b.root, &id)?;
                agent
                    .refresh_options(&b, &dir, &id)
                    .await
                    .map_err(|e| e.message())
            },
            move |v, result, _, _| {
                if v.generation == generation {
                    v.sync_editor();
                    if let Err(error) = result {
                        v.message = error;
                    } else if let Some(notice) = v
                        .session
                        .drafts
                        .listener
                        .as_ref()
                        .and_then(Listener::notice)
                    {
                        v.message = notice;
                    }
                }
            },
        );
    }

    fn sync_editor(&mut self) {
        let Some(agent) = self.agent().cloned() else {
            return;
        };
        if agent.running() {
            return;
        }
        let enabled = self.needs_editor();
        // The batch still has to report the captions it covered. The next tick
        // comes back here.
        let covering = self.streams.contains_key("memory");
        let single = self.prefs.agent_audio == AgentAudio::Single;
        let editor = self.editor();
        let settled = editor.is_some_and(|e| e.closing.is_none()) == enabled;
        if editor.is_some_and(|e| e.running) || covering && !settled {
            return;
        }
        let covered = &self.session.drafts.covered;
        // An update can finish between the switch and this call. Only the
        // agent knows which mode it ran in.
        let rest = editor.filter(|e| single && e.closing.is_none()).map(|e| {
            let texts = agent.texts();
            self.unheard(e)
                .map(|(_, id)| id)
                .filter(|id| texts.contains(id))
                .collect::<BTreeSet<_>>()
        });
        let Some(live) = self.session.drafts.agent.as_mut() else {
            return;
        };
        match &mut live.editor {
            None if enabled => {
                live.editor = Some(Editor {
                    seen: agent.editor_seen(covered),
                    ..Default::default()
                });
            }
            Some(editor) if enabled => {
                editor.closing = None;
                editor.seen.extend(agent.listened());
            }
            Some(editor) if single && !editor.off => {
                editor.closing = editor.closing.take().or(rest);
                if editor
                    .closing
                    .as_ref()
                    .is_none_or(|rest| rest.is_subset(&editor.seen))
                {
                    live.editor = None;
                }
            }
            _ => live.editor = None,
        }
    }

    pub(super) fn start_agent(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let adaptive = std::env::var("MINUTA_AGENT_ADAPTIVE").as_deref() == Ok("1");
        self.start_agent_with(adaptive, w, cx);
    }

    fn start_agent_with(&mut self, adaptive: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.private_meeting() {
            return;
        }
        let Some(id) = self.id.clone() else { return };
        let audio = self.needs_editor();
        // Earlier recordings of this meeting have had their review.
        let previous = self
            .turns
            .iter()
            .map(|r| r.turn_id)
            .collect::<BTreeSet<_>>();
        let config = AgentConfig {
            adaptive_limit: (adaptive && self.prefs.agent_audio == AgentAudio::Single)
                .then_some(self.prefs.compact_at),
            kind: if self.prefs.agent_persist {
                AgentKind::Persisted
            } else {
                AgentKind::Ephemeral
            },
            context_dir: self.prefs.agent_context_dir.clone(),
            options: self.agent_options(),
            name: crate::quality::thread_name(&self.get("title", cx), &id),
            schema: agent_tools::update(),
            editor: Some(agent_tools::editor()),
            thread: self.session.codex_thread.clone(),
            previous: previous.clone(),
        };
        if config.adaptive_limit.is_some()
            && let Some(session) = self.backend.recording.lock().unwrap().as_ref()
            && session.meeting.id == id
            && !session.meeting.private_meeting
            && !crate::cohere::local(&session.settings.borrow().model)
        {
            session.feed.lock().unwrap().agent_activity = Some(Default::default());
        }
        let summary = store::folder(&self.backend.root, &id)
            .and_then(|dir| store::saved_summary(&dir))
            .unwrap_or_default();
        let (listener, calls) = Listener::agent(config, summary, self.bill_sink(id));
        self.serve_tools(calls, w, cx);
        self.session.drafts.listener = Some(listener);
        self.session.drafts.delta = Some(Default::default());
        self.session.drafts.agent = Some(AgentLive {
            editor: audio.then(|| Editor {
                seen: previous,
                ..Default::default()
            }),
            ..Default::default()
        });
    }

    /// Collect up to two adjacent clips without generating another response.
    /// A speech boundary, missing VAD, local input or a ready batch flushes
    /// immediately. The normal cursor stays put until a reply is applied.
    pub(super) fn collect_speech(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let s = &self.session;
        if s.stopping
            || s.urgent
            || s.deferred_question
            || s.hint_requested
            || s.direction_pending
            || s.retry_analysis_at.is_some()
            || s.qa_due.is_some()
            || s.refresh_board
            || !self.streams.is_empty()
            || self.meter["agent_speaking"] != true
        {
            return false;
        }
        if s.drafts.agent.as_ref().is_some_and(|a| a.staging) {
            return true;
        }
        let Some(agent) = self.agent().cloned() else {
            return false;
        };
        let Some(staged) = agent.collecting(|id| {
            self.turns.iter().zip(self.lines.iter()).any(|(r, l)| {
                r.turn_id == id
                    && !r.hidden()
                    && !r.private_audio
                    && !live::muted_line(l)
                    && r.manual_edit.is_none()
                    && r.correction.is_none()
                    && r.visible() == r.evidence_text()
            })
        }) else {
            return false;
        };
        let mut waiting =
            self.turns
                .iter()
                .zip(self.lines.iter())
                .enumerate()
                .filter(|(_, (r, l))| {
                    !r.hidden()
                        && !r.private_audio
                        && !live::muted_line(l)
                        && !s.drafts.covered.contains(&r.turn_id)
                        && !staged.contains(&r.turn_id)
                });
        let Some((i, (_, line))) = waiting.next() else {
            return !staged.is_empty();
        };
        if staged.len() >= 2 || waiting.next().is_some() || actions::split_line(line).1 == "Ja" {
            return false;
        }
        let Some(id) = self.id.clone() else {
            return false;
        };
        let Some(turn) = assistant::turns(&self.transcript, &self.turns[..=i], i).pop() else {
            return false;
        };
        self.session.drafts.agent.as_mut().unwrap().staging = true;
        let generation = self.generation;
        self.task(
            w,
            cx,
            move |b| async move {
                let dir = store::folder(&b.root, &id)?;
                agent.stage(&b, &dir, &id, turn).await;
                Ok(())
            },
            move |v, result, _, _| {
                if v.generation == generation
                    && let Some(live) = &mut v.session.drafts.agent
                {
                    live.staging = false;
                    if let Err(e) = result {
                        v.message = e;
                    }
                }
            },
        );
        true
    }

    /// Open the thread right away, so it has a name and knows its folder
    /// before the first captions arrive.
    pub(super) fn open_agent(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(agent), Some(id)) = (self.agent().cloned(), self.id.clone()) else {
            return;
        };
        self.task(
            w,
            cx,
            |b| async move {
                let dir = store::folder(&b.root, &id)?;
                agent.open(&b, &dir, &id).await.map_err(|e| e.message())
            },
            |v, _, _, _| {
                if let Some(notice) = v
                    .session
                    .drafts
                    .listener
                    .as_ref()
                    .and_then(Listener::notice)
                {
                    v.message = notice;
                }
            },
        );
    }

    /// Add an urgent request to the running turn instead of waiting for it.
    pub(super) fn preempt_agent(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let s = &self.session;
        let request = s.active.get("memory").map(|tag| tag.request_id);
        let Some(live) = &s.drafts.agent else { return };
        // Automatic Q&A refreshes and newly heard questions belong to a normal batch.
        if !s.hint_requested
            || live.steering.is_some()
            || live.refused == request && request.is_some()
        {
            return;
        }
        let Some(agent) = self
            .agent()
            .filter(|a| a.running() && !a.answering())
            .cloned()
        else {
            return;
        };
        let kept = (
            s.hint_requested,
            s.voice_hint.clone(),
            s.priority.clone(),
            s.urgent || s.deferred_question,
            s.qa_due,
        );
        let repair = s.hint_repair;
        let previous = self.session.hint_run.take();
        let Some(mut guidance) = self.guidance(kept.2.clone(), true, cx) else {
            self.session.hint_run = previous;
            return;
        };
        guidance["live_hints"] = json!(true);
        let interim = guidance["interim"].as_str().unwrap_or_default().to_owned();
        let now = self.ms();
        if let Some(run) = &mut self.session.hint_run {
            run.timing = crate::diagnostics::HintTiming::start(
                request.unwrap_or_default(),
                now,
                None,
                self.session.latest_change_ms,
            );
        }
        // The original run still owns its previews while Codex decides.
        // Dismissals and pins during that wait belong to it too.
        let mut next = std::mem::replace(&mut self.session.hint_run, previous);
        let batch = self.orientation().unwrap_or_default();
        self.log_fields(json!({"kind":"agent_steer","request_id":request}));
        if let Some(live) = &mut self.session.drafts.agent {
            live.steering = Some(tokio::sync::watch::Sender::new(()));
        }
        let generation = self.generation;
        self.task(
            w,
            cx,
            |_| async move { Ok(agent.steer(batch, guidance, interim).await) },
            move |v, accepted, _, _| {
                if v.generation != generation {
                    return;
                }
                let accepted = accepted.unwrap_or_default();
                let running = request.is_some()
                    && request == v.session.active.get("memory").map(|tag| tag.request_id);
                if let Some(live) = &mut v.session.drafts.agent {
                    live.steering = None;
                    live.refused = request.filter(|_| !accepted);
                }
                if accepted {
                    if running {
                        if let Some(run) = v.session.hint_run.take() {
                            run.discard(&mut v.hints);
                            if let Some(next) = &mut next {
                                next.prior.retain(|(id, _)| !run.preview.contains(id));
                                // The reader can still be holding the original preview.
                                next.preview
                                    .extend(run.preview.iter().copied().filter(|id| {
                                        v.hints
                                            .iter()
                                            .any(|h| h.hint_id == *id && h.retiring && !h.hidden)
                                    }));
                                next.dismissed_during.extend(run.dismissed_during);
                                next.corrected_previews.extend(run.corrected_previews);
                                if let Some(delta) = &mut v.session.drafts.delta {
                                    delta.sync_preview_retries(next, &v.hints);
                                }
                                next.joined_sources.extend(run.joined_sources);
                            }
                        }
                        v.session.hint_run = next;
                    }
                    v.session.queued.remove("memory");
                    return;
                }
                // The next batch answers it.
                if !v.session.hint_requested {
                    v.session.hint_repair = repair;
                }
                v.session.hint_requested |= kept.0;
                v.session.voice_hint = kept.1;
                v.session.priority = kept.2;
                v.session.urgent |= kept.3;
                v.session.qa_due = v.session.qa_due.or(kept.4);
            },
        );
    }

    fn editor(&self) -> Option<&Editor> {
        self.session.drafts.agent.as_ref()?.editor.as_ref()
    }

    /// Index and ID of the captions the audio lane still owes.
    fn unheard<'a>(&'a self, editor: &'a Editor) -> impl Iterator<Item = (usize, u64)> + 'a {
        self.turns
            .iter()
            .zip(self.lines.iter())
            .enumerate()
            .filter(|(_, (row, line))| {
                !row.hidden() && !live::muted_line(line) && editor.wants(row)
            })
            .map(|(i, (row, _))| (i, row.turn_id))
    }

    /// The separate audio session of the agent is at work.
    pub(super) fn audio_lane(&self) -> bool {
        self.editor().is_some_and(|e| !e.off)
    }

    pub(super) fn audio_pending(&self, row: &store::TranscriptTurn) -> bool {
        self.editor().is_some_and(|e| e.wants(row))
    }

    /// Any lane of the agent is at work, including its start and the audio lane.
    #[cfg(test)]
    pub(super) fn agent_working(&self) -> bool {
        self.streams.contains_key("memory")
            || self.agent().is_some_and(|a| a.activity().is_some())
            || self.editor().is_some_and(|e| e.running)
    }

    /// A short wait lets corrected captions join the batch being collected.
    pub(super) fn editor_busy(&self, ms: u64) -> bool {
        self.editor().is_some_and(|e| e.running)
            && ms < self.session.listening_due + 10_000
            && !self.session.urgent
            && !self.session.hint_requested
    }

    /// When a question is still queued or running, drive_editor starts the
    /// drain clock once the answer has settled.
    pub(super) fn limit_editor(&mut self) {
        if self.streams.contains_key("ask") {
            return;
        }
        let agent = self.session.drafts.agent.as_mut();
        if let Some(editor) = agent.and_then(|a| a.editor.as_mut()) {
            editor.until = Some(Instant::now() + EDITOR_DRAIN);
        }
    }

    fn batch_time(&self) -> u64 {
        self.prefs.pace(EDITOR_BATCH).clamp(20_000, 30_000)
    }

    /// Send new captions with their clips to the isolated audio lane. Returns
    /// whether Stop should wait for it.
    pub(super) fn drive_editor(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let ms = self.ms();
        let finishing = self.session.finishing;
        let Some(agent) = self.agent().cloned() else {
            return false;
        };
        self.sync_editor();
        let enabled = self.needs_editor();
        let Some(lane) = agent.editor().cloned() else {
            return false;
        };
        let Some(editor) = self.editor() else {
            return false;
        };
        let closing = editor.closing.is_some();
        // A turn of the meeting thread may hold these clips already. Until it
        // settles, send only what it is certain never to hear.
        let texts =
            (self.streams.contains_key("memory") && agent.listening()).then(|| agent.texts());
        let listened = agent.listened();
        let (waiting, held): (Vec<_>, Vec<_>) = self
            .unheard(editor)
            .filter(|(_, id)| !listened.contains(id))
            .partition(|(_, id)| texts.as_ref().is_none_or(|texts| texts.contains(id)));
        let due = waiting.first().is_some_and(|&(i, _)| {
            waiting.len() >= EDITOR_CAPTIONS
                || meeting::caption_ms(&self.turns[i], &self.lines[i])
                    .is_none_or(|start| ms >= start + self.batch_time())
        });
        let Some(editor) = self
            .session
            .drafts
            .agent
            .as_mut()
            .and_then(|a| a.editor.as_mut())
        else {
            return false;
        };
        if editor.off || !enabled && !closing {
            // Stop waits until a turn cut short has settled.
            return editor.running;
        }
        if finishing
            && *editor
                .until
                .get_or_insert_with(|| Instant::now() + EDITOR_DRAIN)
                < Instant::now()
        {
            // Nothing may change the captions under the final update.
            editor.off = true;
            lane.close();
            let running = editor.running;
            let unheard = waiting
                .iter()
                .chain(&held)
                .map(|(_, id)| *id)
                .collect::<Vec<_>>();
            if !unheard.is_empty() {
                self.message = localized_format!(
                    crate::i18n::current(),
                    "Checking the recording took too long. Captions left as recognized: {}.",
                    "Sprawdzanie nagrania trwało zbyt długo. Napisy bez sprawdzenia: {}.",
                    unheard.len()
                );
                cx.notify();
            }
            self.log_fields(json!({"kind":"agent_audio_expired","unheard":unheard}));
            #[cfg(test)]
            agent.replay_expired(&unheard);
            return running;
        }
        if editor.running {
            return true;
        }
        // Longer batches mean fewer requests over the same thread. Stop and a
        // change of the audio session take what is left at once.
        if !finishing && (ms < editor.next || !due && !closing) {
            return false;
        }
        let sending = &waiting[..waiting.len().min(EDITOR_CAPTIONS)];
        let (Some(&(first, _)), Some(&(last, _))) = (sending.first(), sending.last()) else {
            return finishing && !held.is_empty();
        };
        let new = sending.iter().map(|(_, id)| *id).collect::<Vec<_>>();
        let start = first.saturating_sub(EDITOR_CONTEXT);
        let mut shown = assistant::turns(&self.transcript, &self.turns[..=last], start);
        shown.retain(|t| t["hidden"] != true);
        let Some(revision) = self.transcript_revision() else {
            return false;
        };
        let batch = json!({"transcript_rev":revision,"turns":shown,
            "terms":actions::entries(&self.get("words", cx)),"context":self.get("context", cx)});
        let Some(id) = self.id.clone() else {
            return false;
        };
        if let Some(editor) = self
            .session
            .drafts
            .agent
            .as_mut()
            .and_then(|a| a.editor.as_mut())
        {
            editor.running = true;
        }
        let generation = self.generation;
        let sent = new.clone();
        self.task(
            w,
            cx,
            |b| async move {
                let dir = store::folder(&b.root, &id)?;
                let pending = std::sync::atomic::AtomicBool::new(false);
                let heard = lane.correct(&b, &dir, &id, batch, &sent, &pending).await;
                Ok((heard, pending.into_inner()))
            },
            move |v, result, _, _| {
                if v.generation != generation {
                    return;
                }
                let now = v.ms();
                let pace = v.prefs.pace(8_000);
                let Some(editor) = v
                    .session
                    .drafts
                    .agent
                    .as_mut()
                    .and_then(|a| a.editor.as_mut())
                else {
                    return;
                };
                editor.running = false;
                if editor.off {
                    return;
                }
                editor.next = now + pace;
                let (heard, pending) =
                    result.unwrap_or_else(|e| (Err(crate::notes::Failure::Other(e)), false));
                match heard {
                    Ok(heard) => {
                        editor.failures = 0;
                        for id in new {
                            let tries = editor.attempts.entry(id).or_default();
                            *tries += 1;
                            if !pending || heard.contains(&id) || *tries >= EDITOR_ATTEMPTS {
                                editor.seen.insert(id);
                                editor.attempts.remove(&id);
                            }
                        }
                    }
                    Err(error) => {
                        editor.failures += 1;
                        editor.next = now + 15_000 * u64::from(editor.failures);
                        if editor.failures >= EDITOR_FAILURES
                            || !matches!(error, crate::notes::Failure::Transient(_))
                        {
                            editor.off = true;
                            v.message = localized_format!(
                                crate::i18n::current(),
                                "Live audio corrections stopped. Astra Agent continues from text. {}",
                                "Korekty z nagrania zatrzymane. Astra Agent działa dalej na podstawie tekstu. {}",
                                error.message()
                            );
                        }
                    }
                }
            },
        );
        true
    }

    /// The final update has no audio. In one session, repeat the last batch
    /// after Stop once, so that its clips are still heard.
    pub(super) fn retry_last_clips(&mut self) -> bool {
        if !self.session.finishing
            || self.session.stop_retried
            || self.agent().is_none()
            || self.prefs.agent_audio != AgentAudio::Single
        {
            return false;
        }
        self.session.stop_retried = true;
        // The text cursor may already be at the end of a partial audio drain.
        self.session.refresh_board = true;
        self.last_analysis.clear();
        true
    }

    /// The meeting is saved. End the live role of the thread in the background.
    pub(super) fn hand_off(&mut self, agent: Agent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else { return };
        self.session.handing_off = true;
        let title = self.get("title", cx);
        let generation = self.generation;
        self.task(
            w,
            cx,
            |b| async move {
                let dir = store::folder(&b.root, &id)?;
                let result = agent.hand_off(&b, &dir, &id, &title).await;
                // The link is saved even if the closing message failed.
                let saved = store::read(&dir)?.codex_thread();
                Ok((result.err().map(|e| e.message()), saved))
            },
            move |v, result, _, _| {
                if v.generation != generation {
                    return;
                }
                v.session.handing_off = false;
                if let Ok((problem, thread)) = result {
                    v.session.codex_thread = thread;
                    if let Some(problem) = problem {
                        v.message = localized_format!(
                            crate::i18n::current(),
                            "The note is saved. The Codex thread was not fully prepared. {problem}",
                            "Notatka jest zapisana. Nie udało się w pełni przygotować wątku Codex. {problem}"
                        );
                    }
                }
            },
        );
    }

    /// What the agent does now, or None between turns.
    pub(super) fn agent_activity(&self) -> Option<String> {
        let agent = self.agent()?;
        let show = |name: &str, seconds: u64| format!("{name} · {seconds} s");
        if let Some((activity, elapsed)) = agent.activity() {
            if agent.answering() {
                return Some(show(t("Preparing an answer…"), elapsed.as_secs()));
            }
            return Some(show(label(activity), elapsed.as_secs()));
        }
        let waiting = self.streams.get("memory")?;
        Some(show(
            tr("Queued", "W kolejce"),
            waiting.started.elapsed().as_secs(),
        ))
    }

    pub(super) fn refresh_sources(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.ui.agent_sources.clear();
        // A disconnected network folder must not block the window.
        if let Some(dir) = self.prefs.agent_context_dir.clone() {
            self.task(
                w,
                cx,
                |_| async move {
                    tokio::task::spawn_blocking(move || {
                        let files = instructions(&dir);
                        (dir, files)
                    })
                    .await
                    .map_err(|e| e.to_string())
                },
                |v, found, _, _| {
                    if let Ok((dir, files)) = found
                        && v.prefs.agent_context_dir.as_ref() == Some(&dir)
                    {
                        v.ui.agent_sources = files;
                    }
                },
            );
        }
    }

    pub(super) fn set_context_dir(
        &mut self,
        dir: Option<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if !self.idle() {
            return Ok(());
        }
        self.prefs.agent_context_dir = dir;
        self.persist(cx)?;
        self.refresh_sources(w, cx);
        cx.notify();
        Ok(())
    }

    pub(super) fn choose_context_dir(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(w, async move |view, cx| {
            let Ok(Ok(Some(folders))) = picker.await else {
                return;
            };
            let _ = view.update_in(cx, |v, w, cx| {
                if let Err(e) = v.set_context_dir(folders.into_iter().next(), w, cx) {
                    v.message = e;
                }
            });
        })
        .detach();
    }

    pub(super) fn agent_command(
        &mut self,
        action: A,
        idle: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.ui.menu.clear();
        match action {
            A::AgentFolder if idle => self.choose_context_dir(w, cx),
            A::AgentFolderClear if idle => self.set_context_dir(None, w, cx)?,
            A::AgentSearch(arg) if self.agent_settings_enabled() => {
                self.prefs.agent_web_search =
                    serde_json::from_value(json!(arg)).map_err(|e| e.to_string())?;
                self.persist(cx)?;
                self.refresh_agent_options(None, w, cx);
            }
            A::AgentAudio(arg) if self.agent_settings_enabled() => {
                let previous = self.prefs.agent_audio;
                self.prefs.agent_audio =
                    serde_json::from_value(json!(arg)).map_err(|e| e.to_string())?;
                self.persist(cx)?;
                if previous != self.prefs.agent_audio
                    && let Some(agent) = &mut self.session.drafts.agent
                {
                    self.session.analysis_misses = 0;
                    agent.previous_audio_request =
                        self.session.active.get("memory").map(|tag| tag.request_id);
                    agent.retry_after_turn = None;
                    // Retry pending work immediately in the new mode.
                    if let Some(at) = &mut self.session.retry_analysis_at {
                        *at = Instant::now();
                    }
                }
                self.refresh_agent_options(None, w, cx);
            }
            A::SkipTurn | A::StopAnswer => {
                if self
                    .agent()
                    .is_some_and(|agent| agent.skip(matches!(action, A::StopAnswer)))
                {
                    if action == A::SkipTurn
                        && let Some(run) = &self.session.hint_run
                    {
                        if let Some(delta) = &mut self.session.drafts.delta {
                            for &id in &run.corrected_previews {
                                delta.cancel_retry(id);
                            }
                        }
                        run.discard(&mut self.hints);
                    }
                    self.log("agent_skip");
                }
            }
            A::OpenThread => {
                if let Some(thread) = &self.session.codex_thread {
                    cx.open_url(&format!("codex://threads/{}", thread.id));
                }
            }
            A::CopyThread => {
                if let Some(thread) = &self.session.codex_thread {
                    cx.write_to_clipboard(ClipboardItem::new_string(thread.id.clone()));
                    self.ui.confirm(t("Codex thread ID copied"));
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn agent_settings(&self, cx: &Context<Self>) -> Div {
        let idle = self.idle();
        let enabled = self.agent_settings_enabled();
        let dir = self.prefs.agent_context_dir.as_deref();
        let folder = dir.map_or_else(
            || t("None").to_owned(),
            |d| {
                d.file_name()
                    .unwrap_or(d.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            },
        );
        let search = match self.prefs.agent_web_search {
            WebSearch::Disabled => "disabled",
            WebSearch::Cached => "cached",
            WebSearch::Live => "live",
        };
        let audio = match self.prefs.agent_audio {
            AgentAudio::Off => "off",
            AgentAudio::Ephemeral => "ephemeral",
            AgentAudio::Single => "single",
        };
        let saved = self.prefs.agent_persist;
        let subtitle = t(match (audio, saved) {
            ("single", true) => {
                "One session hears speech and voice commands and updates everything. Codex Desktop keeps the clips."
            }
            ("single", false) => {
                "One session hears speech and voice commands and updates everything. Nothing saved in Codex Desktop."
            }
            (_, true) => "Saved in Codex Desktop (~/.codex).",
            (_, false) => "Temporary session. Nothing saved in Codex Desktop.",
        });
        let instructions = dir.is_some_and(|dir| {
            self.agent().map_or_else(
                || {
                    self.ui
                        .agent_sources
                        .iter()
                        .any(|file| file == &dir.join("AGENTS.md"))
                },
                |agent| agent.has_folder_instructions(dir),
            )
        });
        column()
            .gap_1p5()
            .child(t("Context folder"))
            .child(
                row()
                    .gap_1p5()
                    .child(
                        self.small(folder)
                            .id("agent-folder")
                            .test_support()
                            .aria_label(
                                dir.map_or_else(|| t("None").into(), |d| d.display().to_string()),
                            )
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .when(instructions, |d| {
                        d.child(
                            self.small("✓ AGENTS.md")
                                .id("agent-sources")
                                .test_support()
                                .aria_label("✓ AGENTS.md"),
                        )
                    })
                    .child(
                        self.control(A::AgentFolder, t("Choose"), false, idle, cx)
                            .label(t("Choose")),
                    )
                    .when(dir.is_some(), |d| {
                        d.child(
                            self.control(A::AgentFolderClear, t("Clear"), false, idle, cx)
                                .label(t("Clear")),
                        )
                    }),
            )
            .child(self.toggle(
                Flag::AgentFast,
                t("Fast mode"),
                self.agent_options().fast,
                cx,
            ))
            .child(t("Web search"))
            .child(self.segments(
                A::AgentSearch,
                search,
                [
                    ("disabled", tr("Off", "Wyłączone")),
                    ("cached", t("Cached")),
                    ("live", t("Live")),
                ],
                enabled,
                cx,
            ))
            .when(dir.is_some() || search != "disabled", |d| {
                d.child(self.small(t(if search != "disabled" {
                    "Read-only. Web queries use meeting content."
                } else {
                    "Read-only access can extend beyond this folder."
                })))
            })
            .child(t("Live audio & resegment"))
            .child(self.segments(
                A::AgentAudio,
                audio,
                [
                    ("off", t("Text only")),
                    ("ephemeral", t("2-lane audio")),
                    ("single", t("1-session audio")),
                ],
                enabled,
                cx,
            ))
            .child(self.toggle(Flag::AgentPersist, t("Keep in Codex Desktop"), saved, cx))
            .child(
                self.small(subtitle)
                    .id("agent-disclosure")
                    .test_support()
                    .aria_label(subtitle),
            )
    }
}
