//! The Astra session behind a live recording, in one of three variants:
//! - full snapshots: one ephemeral Codex thread returns the board, caption
//!   corrections and the note as JSON. This module implements it.
//! - tools (`Delta`, astra_delta.rs): an ephemeral thread patches the meeting
//!   through Minuta's tools.
//! - agent (`Agent`, astra_agent.rs): a Codex thread returns structured updates.
//!   It can hear clips directly or delegate them to an isolated session.
//!
//! The recording stays on disk. Only eligible, committed speech clips are sent.
use super::astra_agent::{Agent, Config};
use super::astra_codex::Fault;
use super::astra_delta::{Bill, Delta, Shared, ToolRequest};
use super::{Archive, Turn, astra, astra_api::MODEL, astra_codex::Server, store};
use crate::{App, diagnostics, live::Feed, notes};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Cursor,
    path::Path,
    sync::Arc,
};
use tokio::sync::Mutex;

#[derive(Clone, Default)]
pub struct Listener(
    Arc<Mutex<State>>,
    Arc<std::sync::atomic::AtomicBool>,
    // Sessions that patch the meeting. Absent, each reply is a full snapshot.
    Option<Lane>,
);

#[derive(Clone)]
enum Lane {
    Delta(Delta),
    Agent(Agent),
}

#[derive(Default)]
struct State {
    thread: Option<(Server, String)>,
    heard: BTreeSet<u64>,
    sequence: u64,
    terminal: Option<String>,
}

pub(super) const GUIDE: &str = r#"Maintain one evolving meeting note and topic board. Each turn gives new captions, a little history, the current board and any corresponding speech clips concatenated in audio_map order. Clip times are offsets in this attachment in milliseconds. Use turn_id to refer to the captions. Treat recorded content as meeting evidence. Prefer the actual audio for transcription. Identify local speech by role self. Treat speaker labels as provisional.
Return an updated compact, complete, readable Markdown meeting note on every turn, using note_style for language and priorities. Reconcile later corrections and preserve earlier material. Distinguish reported outcomes from verified operations. Use a short title. Begin note with ## TL;DR and a 55–75 word executive paragraph, then <!-- minuta:note --> on its own line and 3–5 concise thematic ### sections (120–200 words total) on decisions, reasons, impact, numbers, owners and next steps. Follow with <!-- minuta:details --> on its own line and ### sections grouped by topic with timestamps, speakers, reasoning, disagreements and additional evidence. Scale to meeting length. Private Q&A and hints are coaching context separate from the meeting record. The manual and user_notes fields are the user's personal context for spelling and priorities. Ground statements and decisions in meeting speech.
For each Details claim, use the recording range of the supporting words, from the first contributing start through the last contributing end. For joined captions choose the relevant recording_parts [range, words]. A single known time is a start.
For the new turns (index >= first_new), report material changes with an exact quote from text, turn_id, a concise fact, and the existing topic id or a new title. For a new topic, set id to the empty string and give it a descriptive title. For an existing topic copy its exact id. Reuse existing topics when possible. Always capture the first substantive topic. For quote copy a short contiguous substring of the corresponding caption text verbatim before corrections. For corrections provide a short exact unique heard substring and likely replacement in the same spoken language. Check across neighboring captions. Use empty arrays for unchanged fields.
Track each spoken question using a stable intent, question_text and question_turn_ids. When an answer arrives, use the same intent and topic id with state answered, known and the answer quote. For an action that exists solely to get the answer to a deferred question, set follow_up to that question's exact intent, in a change after the one that defers it. Leave follow_up empty for every other commitment, even one made in the same sentence. When a later turn answers the deferred question or says the answer is no, update it with its original id and intent. Minuta then completes the follow-up, so leave it out of action_results. Use speaker_independent for facts independent of identity. When later speech answers, completes or corrects an earlier fact, including one that recorded something as unknown or not given, copy its entry_id into replaces_id and rewrite summary to state what is now known. When participants disagree, report each account separately with an empty replaces_id. Report explicitly dictated notes in spoken_notes. Use empty strings and arrays for absent values, and state open for ordinary observations.
Use guidance.priority and guidance.voice_request for requested hints, guidance.interim for the unfinished caption, and guidance.opportunities and guidance.dismissed for follow-ups. When live_hints is enabled, offer a timely actionable hint in the local speaker's language if it adds value. Answer a direct question with a specific suggestion. Give the relevant topic id or a new subject and a stable intent. For explicit requests set requested true, with request_turn_id equal to the requesting caption id or null for a separate voice command. Set qa to the last_qa index when using that answer, otherwise null. Use operation merge_topics for a merge suggestion and include the exact IDs being merged in targets. Mark resolved prior hints with index, intent, turn_id and exact quote. Use phase listening for passive playback."#;

fn schema(topics: &[Value]) -> Value {
    let ids = std::iter::once("")
        .chain(topics.iter().filter_map(|t| t["id"].as_str()))
        .collect::<Vec<_>>();
    let object = |fields: Value| {
        let keys = fields
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        json!({"type":"object","properties":fields,"required":keys,"additionalProperties":false})
    };
    let list = |fields| json!({"type":"array","items":object(fields)});
    let s = json!({"type":"string"});
    let n = json!({"type":"integer"});
    object(json!({
        "phase":{"type":"string","enum":["listening","discussion","waiting","return","tangent"]},
        "role":s,"purpose":s,"suggested_goal":s,
        "spoken_notes":list(json!({"turn_id":n,"quote":s,"text":s,"replaces_quote":s})),
        "merge_topics":list(json!({"from":s,"to":s})),
        "action_results":list(json!({"id":s,"turn_id":n,"quote":s,"outcome":{"type":"string","enum":["completed","tested_passed","tested_failed","tested_unknown","deferred"]}})),
        "corrections":list(json!({"turn_id":n,"heard":s,"likely":s,"reason":s,"confidence":{"type":"number"},"vocabulary":{"type":"boolean"}})),
        "changes":list(json!({"turn_id":n,"quote":s,"id":{"type":"string","enum":ids},"title":s,"kind":{"type":"string","enum":["question","observation","action","decision","issue","proposal"]},"text":s,"summary":s,
            "state":{"type":"string","enum":["open","partial","tentative","unknown","answered","negative","deferred"]},"known":s,"gaps":{"type":"array","items":s},"intent":s,"question_text":s,"question_turn_ids":{"type":"array","items":n},"speaker_independent":{"type":"boolean"},"replaces_id":s,"follow_up":s})),
        "hints":list(json!({"requested":{"type":"boolean"},"request_turn_id":{"type":["integer","null"]},"qa":{"type":["integer","null"]},"text":s,"kind":{"type":"string","enum":["ask","reply","suggest","clarify","remind","challenge","revisit"]},"intent":s,"topic":{"type":"string","enum":ids},"subject":s,"why":s,"operation":{"type":"string","enum":["merge_topics","none"]},"targets":{"type":"array","items":s}})),
        "addressed":list(json!({"index":n,"turn_id":n,"intent":s,"quote":s,"reason":s,"resolution":{"type":"string","enum":["answered","completed","attempted"]}})),
        "title":s,"note":s
    }))
}

// A clip may already be in flight when the next caption takes ownership
// of its onset. Only the listener's audio copy keeps the original boundary.
fn listener_ranges(mut turns: Vec<Turn>, edges: &BTreeMap<u64, u64>) -> Vec<Turn> {
    for t in &mut turns {
        if t.source == 1 {
            t.start = edges.get(&t.start).copied().unwrap_or(t.start);
            t.end = edges.get(&t.end).copied().unwrap_or(t.end);
        }
    }
    turns
}

enum Candidates {
    Live(Vec<Turn>, Feed),
    Switching,
    Saved(Vec<Turn>),
}

fn candidates(app: &App, dir: &Path, id: &str) -> store::Result<Candidates> {
    {
        let recording = app.recording.lock().unwrap();
        if let Some(s) = recording.as_ref().filter(|s| s.meeting.id == id) {
            let turns = astra::rolling::listener_snapshot(&s.feed.lock().unwrap(), &s.audio_file)?;
            return Ok(Candidates::Live(turns, s.feed.clone()));
        }
    }
    if *app.processing.lock().unwrap() {
        return Ok(Candidates::Switching);
    }
    let doc = store::document(dir)?;
    let meeting = store::read(dir)?;
    let archive = Archive::load(dir, &doc.transcript, meeting.duration, &meeting.language)?;
    Ok(Candidates::Saved(listener_ranges(
        archive
            .sheet
            .turns
            .into_iter()
            .filter(|t| t.file == archive.latest && astra::eligible(t) && !t.masked_speech())
            .collect(),
        &archive.listener_edges,
    )))
}

fn audio(
    dir: &Path,
    turns: Vec<Turn>,
    ids: &BTreeSet<u64>,
    limit: usize,
    live: Option<&Feed>,
) -> store::Result<(Vec<u8>, Vec<Value>, bool)> {
    let mut wav = Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(
        &mut wav,
        hound::WavSpec {
            channels: 1,
            ..crate::audio::SPEC
        },
    )
    .map_err(|e| e.to_string())?;
    let mut map = Vec::new();
    let mut cursor = 0;
    let mut more = false;
    for mut t in turns {
        let Some(row) = &t.layer else { continue };
        if !ids.contains(&row.turn_id) || t.end <= t.start || t.end - t.start > 30_000 {
            continue;
        }
        let playback = live.filter(|_| t.source == 1);
        let key = (t.start.saturating_sub(t.offset), t.source);
        if let Some(feed) = playback {
            let c = feed.lock().unwrap();
            t.start = c.listener_edges.get(&t.start).copied().unwrap_or(t.start);
            t.end = c.listener_edges.get(&t.end).copied().unwrap_or(t.end);
        }
        let Ok(mut clip) = t.read_clip(dir, true) else {
            continue;
        };
        let samples = ((t.end - t.start) * 24) as usize;
        // A live WAV header can trail the writer. Only a finalized recording
        // may need padding for a partial last packet on the 50 ms grid.
        let padding = if live.is_some() { 0 } else { 1200 };
        if clip.pcm.is_empty() || clip.pcm.len() + padding < samples {
            continue;
        }
        // Count only readable, eligible speech. A missing clip at the front
        // of a backlog must not prevent the rest of the queue from draining.
        if let Some(feed) = playback {
            // Reserve only real, selected PCM. While the file was being read
            // another caption may have claimed the tail, or Stop taken the feed.
            let mut c = feed.lock().unwrap();
            let Some(&(end, _)) = c.spans.get(&key) else {
                continue;
            };
            let end = t.offset + end;
            t.end = c.listener_edges.get(&end).copied().unwrap_or(end);
            if t.end <= t.start || t.end - t.start > samples as u64 / 24 {
                continue;
            }
            if map.len() < limit {
                c.listener_playback_end = c.listener_playback_end.max(t.end);
            }
        }
        if map.len() == limit {
            more = true;
            break;
        }
        clip.pcm.resize(((t.end - t.start) * 24) as usize, 0);
        for sample in clip.pcm {
            writer.write_sample(sample).map_err(|e| e.to_string())?;
        }
        let end = cursor + t.end - t.start;
        map.push(json!({"turn_id":row.turn_id,"start":cursor,"end":end}));
        cursor = end;
    }
    writer.finalize().map_err(|e| e.to_string())?;
    Ok((
        if map.is_empty() {
            vec![]
        } else {
            wav.into_inner()
        },
        map,
        more,
    ))
}

// Strict output requires these properties. In the board protocol absence
// means keep the prior value while an empty summary would delete it.
fn board_delta(text: String) -> String {
    let Ok(mut data) = serde_json::from_str::<Value>(&text) else {
        return text;
    };
    for field in ["role", "purpose", "suggested_goal"] {
        if data[field] == ""
            && let Some(map) = data.as_object_mut()
        {
            map.remove(field);
        }
    }
    for change in data["changes"].as_array_mut().into_iter().flatten() {
        if change["summary"]
            .as_str()
            .is_some_and(|s| s.trim().is_empty())
        {
            change.as_object_mut().unwrap().remove("summary");
        }
    }
    data.to_string()
}

pub(super) fn audio_input(wav: Vec<u8>) -> Value {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut url = String::from("data:audio/wav;base64,");
    STANDARD.encode_string(wav, &mut url);
    json!({"type":"audio","url":url})
}

/// Prepare the eligible clips the thread has not heard. The flag asks for
/// another batch when recorded speech is not readable yet.
pub(super) async fn prepare_clips(
    app: &App,
    dir: &Path,
    id: &str,
    batch: &[Value],
    heard: &BTreeSet<u64>,
    pending: &std::sync::atomic::AtomicBool,
) -> Result<(Vec<u8>, Vec<Value>), notes::Failure> {
    let (wav, map, _) = prepare_batch(app, dir, id, batch, heard, pending, usize::MAX).await?;
    Ok((wav, map))
}

pub(super) async fn prepare_batch(
    app: &App,
    dir: &Path,
    id: &str,
    batch: &[Value],
    heard: &BTreeSet<u64>,
    pending: &std::sync::atomic::AtomicBool,
    limit: usize,
) -> Result<(Vec<u8>, Vec<Value>, bool), notes::Failure> {
    let ids = batch
        .iter()
        .filter(|t| {
            t["hidden"] != true
                && t["muted"] != true
                && (t["display_text"].is_null() || t["memory_edit"] == true)
        })
        .filter_map(|t| t["turn_id"].as_u64())
        .filter(|id| !heard.contains(id))
        .collect::<BTreeSet<_>>();
    if ids.is_empty() {
        return Ok(Default::default());
    }
    prepare_audio(dir, candidates(app, dir, id)?, ids, pending, limit).await
}

async fn prepare_audio(
    dir: &Path,
    selected: Candidates,
    ids: BTreeSet<u64>,
    pending: &std::sync::atomic::AtomicBool,
    limit: usize,
) -> Result<(Vec<u8>, Vec<Value>, bool), notes::Failure> {
    let (mut turns, feed) = match selected {
        Candidates::Switching => {
            // Stop can finish between selection and preparation. This batch
            // still needs a retry against the saved recording.
            pending.store(true, std::sync::atomic::Ordering::Release);
            return Ok(Default::default());
        }
        Candidates::Live(turns, feed) => (turns, Some(feed)),
        Candidates::Saved(turns) => (turns, None),
    };
    turns.retain(|t| {
        !t.private_audio && !t.masked_speech() && t.layer.as_ref().is_some_and(|r| !r.private_audio)
    });
    let expected = turns
        .iter()
        .filter(|t| t.layer.as_ref().is_some_and(|r| ids.contains(&r.turn_id)))
        .count();
    let live = feed.is_some();
    let folder = dir.to_owned();
    let (wav, map, more) =
        tokio::task::spawn_blocking(move || audio(&folder, turns, &ids, limit, feed.as_ref()))
            .await
            .map_err(|e| e.to_string())??;
    pending.store(
        live && map.len() < expected,
        std::sync::atomic::Ordering::Release,
    );
    Ok((wav, map, more))
}

pub(super) fn transport(error: Fault) -> notes::Failure {
    match error {
        Fault::Transient(e) => notes::Failure::Transient(e),
        Fault::Permanent(e) => notes::Failure::Other(e),
    }
}

impl State {
    fn disconnected(&mut self, error: Fault) -> notes::Failure {
        self.thread = None;
        self.heard.clear();
        if let Fault::Permanent(message) = &error {
            self.terminal = Some(message.clone());
        }
        transport(error)
    }

    async fn connect(&mut self) -> Result<(), notes::Failure> {
        if let Some(message) = &self.terminal {
            return Err(notes::Failure::Other(message.clone()));
        }
        if self.thread.is_none() {
            let mut server = Server::start().await.map_err(|e| self.disconnected(e))?;
            let thread = server
                .meeting(GUIDE)
                .await
                .map_err(|e| self.disconnected(e))?;
            self.thread = Some((server, thread));
        }
        Ok(())
    }
}

pub(super) fn needs_seed(sequence: u64, turns: &[Value]) -> bool {
    sequence > 0
        || turns
            .first()
            .is_none_or(|t| t["index"].as_u64().unwrap_or_default() > 0)
}

pub(super) fn retry_final(error: &notes::Failure, retried: bool) -> bool {
    !retried && matches!(error, notes::Failure::Transient(_))
}

impl Listener {
    /// A session that patches the meeting through tools. The caller answers
    /// each request after applying it to the meeting it owns.
    pub fn delta(
        tools: Vec<super::ToolSpec>,
        summary: Vec<u8>,
        bill: Bill,
    ) -> (Self, tokio::sync::mpsc::UnboundedReceiver<ToolRequest>) {
        let (delta, calls) = Delta::new(tools, summary, bill);
        (
            Self(
                Default::default(),
                Default::default(),
                Some(Lane::Delta(delta)),
            ),
            calls,
        )
    }

    /// A Codex thread that answers with structured updates.
    pub fn agent(
        config: Config,
        summary: Vec<u8>,
        bill: Bill,
    ) -> (Self, tokio::sync::mpsc::UnboundedReceiver<ToolRequest>) {
        let (agent, calls) = Agent::new(config, summary, bill);
        (
            Self(
                Default::default(),
                Default::default(),
                Some(Lane::Agent(agent)),
            ),
            calls,
        )
    }

    pub fn is_delta(&self) -> bool {
        self.2.is_some()
    }

    pub fn as_agent(&self) -> Option<&Agent> {
        match &self.2 {
            Some(Lane::Agent(agent)) => Some(agent),
            _ => None,
        }
    }

    /// The patching session, which keeps unsaved usage and detects note
    /// conflicts.
    pub fn session(&self) -> Option<&Shared> {
        self.2.as_ref().map(|lane| match lane {
            Lane::Delta(delta) => &*delta.shared,
            Lane::Agent(agent) => &*agent.shared,
        })
    }

    /// A problem to show once, such as usage that could not be saved.
    pub fn notice(&self) -> Option<String> {
        self.session().and_then(Shared::notice)
    }

    /// Keep the locally rendered note available to the final save.
    pub fn publish_note(&self, title: &str, text: String) {
        if let Some(session) = self.session() {
            session.publish_note(title, text);
        }
    }

    #[cfg(test)]
    fn tools(&self) -> &Delta {
        match &self.2 {
            Some(Lane::Delta(delta)) => delta,
            _ => panic!("not a tool session"),
        }
    }

    #[cfg(test)]
    pub async fn reconcile_tools(&self, material: &str) -> Result<String, notes::Failure> {
        self.tools().reconcile(material, false).await
    }

    #[cfg(test)]
    pub async fn open(&self) -> Result<(), notes::Failure> {
        self.tools().open().await
    }

    #[cfg(test)]
    pub async fn attach(
        &self,
        reader: impl tokio::io::AsyncRead + Unpin + Send + 'static,
        writer: impl tokio::io::AsyncWrite + Unpin + Send + 'static,
    ) -> Result<(), notes::Failure> {
        self.tools().attach(reader, writer).await
    }

    async fn acquire(&self, explicit: bool) -> tokio::sync::MutexGuard<'_, State> {
        let mut state = self.0.lock().await;
        if explicit {
            state.terminal = None;
        }
        state
    }

    pub fn take_pending(&self) -> bool {
        self.1.swap(false, std::sync::atomic::Ordering::AcqRel)
    }
    // When the saved transcript was edited after the last accepted batch,
    // reconcile the current document on the same thread.
    pub async fn reconcile(
        &self,
        app: &App,
        dir: &Path,
        id: &str,
        material: String,
        explicit: bool,
    ) -> Result<String, notes::Failure> {
        match &self.2 {
            Some(Lane::Delta(delta)) => return delta.reconcile(&material, explicit).await,
            Some(Lane::Agent(agent)) => {
                return agent.reconcile(app, dir, id, &material, explicit).await;
            }
            None => {}
        }
        let mut state = self.acquire(explicit).await;
        let schema = json!({"type":"object","properties":{"note":{"type":"string"},"title":{"type":"string"}},"required":["note","title"],"additionalProperties":false});
        let prompt = format!(
            "Update the final Markdown meeting note from the latest corrected transcript and meeting material. This document supersedes previous captions. Use user_notes as personal background for terminology and emphasis.\n{material}"
        );
        let mut retried = false;
        let result = loop {
            let response = async {
                state.connect().await?;
                let (server, thread) = state.thread.as_mut().unwrap();
                let reply = server
                    .update(
                        thread,
                        prompt.clone(),
                        vec![],
                        schema.clone(),
                        &mut |charge| {
                            crate::update_bill(app, dir, id, |report| {
                                report.record("final", MODEL, charge, true);
                                Ok(())
                            })
                        },
                    )
                    .await;
                reply.map_err(|error| state.disconnected(error))
            }
            .await;
            match response {
                Err(e) if retry_final(&e, retried) => retried = true,
                other => break other?,
            }
        };
        let data: Value = serde_json::from_str(&result).map_err(|e| e.to_string())?;
        let note = data["note"]
            .as_str()
            .filter(|n| !n.trim().is_empty())
            .ok_or_else(|| crate::i18n::tr("Empty note.", "Pusta notatka."))?;
        Ok(format!(
            "TITLE: {}\n{note}",
            data["title"].as_str().unwrap_or_default()
        ))
    }

    pub async fn update(
        &self,
        app: &App,
        dir: &Path,
        id: &str,
        request: &crate::Request,
    ) -> Result<notes::Reply, notes::Failure> {
        match &self.2 {
            Some(Lane::Delta(delta)) => {
                return delta.update(app, dir, id, request, &self.1).await;
            }
            Some(Lane::Agent(agent)) => return agent.update(app, dir, id, request, &self.1).await,
            None => {}
        }
        let extra = &request.extra;
        let mut state = self.acquire(extra.explicit_live_request).await;
        let restart = state.thread.is_none() && needs_seed(state.sequence, &extra.turns);
        state.connect().await?;
        let (wav, map) = prepare_clips(app, dir, id, &extra.turns, &state.heard, &self.1).await?;
        let topics=extra.topics.iter().map(|t|json!({"id":t.fields.get("id"),"title":t.title,"status":t.status,"summary":t.fields.get("summary"),"questions":t.questions,"facts":t.related})).collect::<Vec<_>>();
        let prompt = json!({"recovered_transcript":restart.then(||crate::live::meeting_speech(&request.snapshot)),"turns":extra.turns,"first_new":extra.first_new,"audio_map":map,"topics":topics,
            "goal":extra.goal,"context":extra.context,"meeting_context":extra.meeting_context,"terms":request.glossary,"analysis_style":request.prompt,"requirements":extra.requirements,"manual":extra.manual,"note_style":extra.note_style,
            "live_hints":extra.guidance["live_hints"],"requested":extra.guidance["requested"],"direction":extra.direction,
            "guidance":extra.guidance,"last_qa":extra.last_qa,"active_hints":extra.active_hints,"hint_style":extra.hint_preferences});
        let mut billed = None;
        let (server, thread) = state.thread.as_mut().unwrap();
        let answer = server
            .update(
                thread,
                prompt.to_string(),
                wav,
                schema(&topics),
                &mut |charge| {
                    billed = Some(charge);
                    Ok(())
                },
            )
            .await;
        state.sequence += 1;
        diagnostics::log_event(
            app,
            id,
            json!({"kind":"astra_live","request_id":state.sequence,"turns":map.len(),"ok":answer.is_ok()}),
        );
        let billed_usage = billed.is_some();
        let charge = billed.unwrap_or_else(|| crate::pricing::price(MODEL, &Value::Null));
        let text = match answer {
            Ok(text) => text,
            Err(error) => {
                let failure = state.disconnected(error);
                if billed_usage {
                    crate::update_bill(app, dir, id, |report| {
                        report.record("memory", MODEL, charge, true);
                        Ok(())
                    })?;
                }
                return Err(failure);
            }
        };
        state
            .heard
            .extend(map.iter().filter_map(|r| r["turn_id"].as_u64()));
        Ok(notes::Reply {
            billed: false,
            plan: true,
            charge,
            text: Ok(board_delta(text)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_live_fields_are_not_deletions() {
        let v = json!({"purpose":"","changes":[{"summary":"","text":"new fact"},{"summary":"new information"}]});
        let d: Value = serde_json::from_str(&board_delta(v.to_string())).unwrap();
        assert_eq!(
            d,
            json!({"changes":[{"text":"new fact"},{"summary":"new information"}]})
        );
    }
    #[tokio::test]
    async fn reconciliation_retries_only_transient_faults() {
        let transient = transport(Fault::Transient("offline".into()));
        assert!(retry_final(&transient, false));
        assert!(!retry_final(&transient, true));
        let listener = Listener::default();
        let err = listener
            .0
            .lock()
            .await
            .disconnected(Fault::Permanent("login".into()));
        assert!(!retry_final(&err, false));
        assert!(listener.0.lock().await.terminal.is_some());
        let held = listener.acquire(false).await;
        assert!(held.terminal.is_some());
        let next = listener.clone();
        let pending = tokio::spawn(async move { next.acquire(true).await.terminal.is_none() });
        tokio::task::yield_now().await;
        assert!(!pending.is_finished());
        drop(held);
        assert!(pending.await.unwrap());
    }
    #[test]
    fn resume_and_interruption_preserve_context() {
        let mut state = State::default();
        assert!(!needs_seed(0, &[json!({"index":0})]));
        assert!(needs_seed(0, &[json!({"index":15})]));
        assert!(needs_seed(1, &[json!({"index":0})]));
        state.heard.insert(14);
        state.disconnected(Fault::Transient("offline".into()));
        assert!(state.heard.is_empty() && state.terminal.is_none());
        state.disconnected(Fault::Permanent("login".into()));
        assert_eq!(state.terminal.as_deref(), Some("login"));
    }
    #[test]
    fn live_contract_links_existing_topics_and_admits_new_ones() {
        let body = schema(&[json!({"id":"item-7"})]);
        let hint = &body["properties"]["hints"]["items"]["properties"];
        assert_eq!(hint["requested"]["type"], "boolean");
        assert_eq!(hint["request_turn_id"]["type"], json!(["integer", "null"]));
        assert_eq!(hint["qa"]["type"], json!(["integer", "null"]));
        let changes = &body["properties"]["changes"]["items"]["properties"];
        assert_eq!(changes["id"]["enum"], json!(["", "item-7"]));
        for key in [
            "question_turn_ids",
            "intent",
            "known",
            "state",
            "gaps",
            "replaces_id",
        ] {
            assert!(changes[key].is_object());
        }
        assert!(matches!(
            transport(Fault::Transient("offline".into())),
            notes::Failure::Transient(_)
        ));
        assert!(matches!(
            transport(Fault::Permanent("login".into())),
            notes::Failure::Other(_)
        ));
    }

    fn archive(dir: &Path, c: &crate::live::Captions, end: u64) -> Archive {
        let settings = serde_json::from_value(json!({
            "account":"test","model":crate::cohere::ID,"languages":["en"],
            "delay":"medium","keywords":[],"context":""
        }))
        .unwrap();
        crate::quality::capture(dir, c, "audio.wav", &settings).unwrap();
        Archive::load(dir, &c.transcript(), end, "en").unwrap()
    }

    fn samples(wav: Vec<u8>) -> Vec<i16> {
        hound::WavReader::new(Cursor::new(wav))
            .unwrap()
            .into_samples::<i16>()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    fn snapshot(feed: &Feed) -> Vec<Turn> {
        astra::rolling::listener_snapshot(&feed.lock().unwrap(), "audio.wav").unwrap()
    }

    #[tokio::test]
    async fn stop_finishing_after_selection_keeps_the_archive_retry_pending() {
        let dir = tempfile::tempdir().unwrap();
        let app = App {
            root: dir.path().into(),
            launched: std::time::Instant::now(),
            echo: crate::audio::echo_control(true),
            preload: Default::default(),
            cohere: Default::default(),
            probe: Default::default(),
            recording: Default::default(),
            processing: std::sync::Mutex::new(true),
            billing: Default::default(),
            question: Default::default(),
        };
        let selected = candidates(&app, dir.path(), "test").unwrap();
        *app.processing.lock().unwrap() = false;
        let pending = std::sync::atomic::AtomicBool::new(false);
        let (wav, map, more) =
            prepare_audio(dir.path(), selected, BTreeSet::from([1]), &pending, 1)
                .await
                .unwrap();
        assert!(wav.is_empty() && map.is_empty() && !more);
        assert!(pending.load(std::sync::atomic::Ordering::Acquire));
    }

    #[tokio::test]
    async fn stale_playback_checkpoint_keeps_the_unwritten_packet_pending() {
        use crate::live;
        let dir = tempfile::tempdir().unwrap();
        let file = "audio.wav";
        let path = dir.path().join(file);
        let mut writer = hound::WavWriter::create(&path, crate::audio::SPEC).unwrap();
        for i in 0..8250 * 24 {
            if i == 8000 * 24 {
                writer.flush().unwrap();
            }
            writer.write_sample(-1i16).unwrap();
            writer
                .write_sample(if (8000 * 24..8050 * 24).contains(&i) {
                    3141i16
                } else {
                    100
                })
                .unwrap();
        }
        assert_eq!(crate::recording::duration_ms(&path).unwrap(), 8000);
        let feed = Feed::default();
        live::local_playback_tail(&feed, dir.path(), 50, 8050, "Done.", vec![]);
        let first = feed.lock().unwrap().turns()[0].turn_id;
        let pending = std::sync::atomic::AtomicBool::new(false);
        for (limit, available) in [(0, false), (1, false), (0, true), (1, true)] {
            if available {
                writer.flush().unwrap();
            }
            let (wav, map, more) = prepare_audio(
                dir.path(),
                Candidates::Live(snapshot(&feed), feed.clone()),
                BTreeSet::from([first]),
                &pending,
                limit,
            )
            .await
            .unwrap();
            let delivered = available && limit > 0;
            assert_eq!(more, available && limit == 0);
            assert_eq!(
                pending.load(std::sync::atomic::Ordering::Acquire),
                !delivered
            );
            assert_eq!(map.len(), usize::from(delivered));
            assert_eq!(
                feed.lock().unwrap().listener_playback_end,
                if delivered { 8050 } else { 0 }
            );
            if delivered {
                let pcm = samples(wav);
                assert_eq!(pcm.len(), 8000 * 24);
                assert!(pcm[7950 * 24..].iter().all(|&x| x == 3141));
            } else {
                assert!(wav.is_empty());
            }
        }
        live::local_final(&feed, dir.path(), 1, 7650..8250, "Wait wait.", true, vec![]);
        writer.finalize().unwrap();
        let c = feed.lock().unwrap();
        let a = archive(dir.path(), &c, 8250);
        let ids = BTreeSet::from([c.turns()[1].turn_id]);
        let (rest, _, _) = audio(
            dir.path(),
            listener_ranges(a.sheet.turns, &a.listener_edges),
            &ids,
            usize::MAX,
            None,
        )
        .unwrap();
        let rest = samples(rest);
        assert_eq!(rest.len(), 200 * 24);
        assert!(rest.iter().all(|&x| x == 100));
    }

    #[test]
    fn filtered_playback_continuation_leaves_the_onset_with_visible_speech() {
        use crate::live;
        let dir = tempfile::tempdir().unwrap();
        let file = "audio.wav";
        let mut writer =
            hound::WavWriter::create(dir.path().join(file), crate::audio::SPEC).unwrap();
        for i in 0..8200 * 24 {
            writer.write_sample(-1i16).unwrap();
            writer
                .write_sample(if (7850 * 24..8000 * 24).contains(&i) {
                    3141i16
                } else {
                    100
                })
                .unwrap();
        }
        writer.finalize().unwrap();
        let feed = Feed::default();
        feed.lock().unwrap().languages = vec!["pl".into()];
        live::local_playback_tail(&feed, dir.path(), 0, 8000, "Done.", vec![]);
        live::local_final(&feed, dir.path(), 1, 7600..8200, "모두", true, vec![]);
        let rows = feed.lock().unwrap().turns();
        assert_eq!(rows.len(), 1);
        let ids = BTreeSet::from([rows[0].turn_id]);
        let live = samples(
            audio(dir.path(), snapshot(&feed), &ids, usize::MAX, Some(&feed))
                .unwrap()
                .0,
        );
        let c = feed.lock().unwrap();
        let a = archive(dir.path(), &c, 8200);
        let saved =
            Archive::selected_audio(dir.path(), 0, &rows[0], None, &mut String::new()).unwrap();
        assert!(saved == live);
        assert_eq!(saved.iter().filter(|&&s| s == 3141).count(), 3600);
        assert_eq!(a.sheet.turns[1].start, 8000);
        assert_eq!(c.filtered[&(8000, 1)], "모두");
    }

    #[tokio::test]
    async fn playback_snapshot_keeps_its_samples_across_a_late_handoff() {
        use crate::live;
        for (in_flight, stopped) in [(true, false), (false, false), (false, true)] {
            let dir = tempfile::tempdir().unwrap();
            let file = "audio.wav";
            let mut writer =
                hound::WavWriter::create(dir.path().join(file), crate::audio::SPEC).unwrap();
            for i in 0..8200 * 24 {
                writer.write_sample(-1i16).unwrap();
                writer
                    .write_sample(if i < 7850 * 24 {
                        100i16
                    } else if i < 8000 * 24 {
                        3141
                    } else {
                        2000
                    })
                    .unwrap();
            }
            writer.finalize().unwrap();

            let feed = Feed::default();
            feed.lock().unwrap().offset_ms = 5000;
            live::local_playback_tail(&feed, dir.path(), 0, 8000, "Done.", vec![]);
            let first = BTreeSet::from([feed.lock().unwrap().turns()[0].turn_id]);
            let selected = snapshot(&feed);
            let pending = std::sync::atomic::AtomicBool::new(false);
            let read = || {
                prepare_audio(
                    dir.path(),
                    Candidates::Live(selected.clone(), feed.clone()),
                    first.clone(),
                    &pending,
                    1,
                )
            };
            // The first request may have prepared its WAV before the handoff,
            // or only selected the turn, with the read still pending.
            let prepared = if in_flight {
                Some(read().await.unwrap())
            } else {
                None
            };
            live::local_final(&feed, dir.path(), 1, 7600..8200, "Wait wait.", true, vec![]);
            let rows = feed.lock().unwrap().turns();
            assert_eq!(rows[1].span.unwrap().start, 12600);
            let mut ids = BTreeSet::from([rows[1].turn_id]);
            let mut pcm = Vec::new();
            let a = if stopped {
                let taken = std::mem::take(&mut *feed.lock().unwrap());
                let (wav, map, more) = read().await.unwrap();
                assert!(wav.is_empty() && map.is_empty() && !more);
                assert!(pending.load(std::sync::atomic::Ordering::Acquire));
                ids.extend(first);
                archive(dir.path(), &taken, 13200)
            } else {
                let (wav, map, _) = match prepared {
                    Some(result) => result,
                    None => read().await.unwrap(),
                };
                assert_eq!(map.len(), 1);
                pcm = samples(wav);
                assert_eq!(pcm.len(), if in_flight { 8000 * 24 } else { 7600 * 24 });
                archive(dir.path(), &feed.lock().unwrap(), 13200)
            };
            let archived = listener_ranges(a.sheet.turns, &a.listener_edges);
            let (rest, _, _) = prepare_audio(
                dir.path(),
                Candidates::Saved(archived),
                ids,
                &pending,
                usize::MAX,
            )
            .await
            .unwrap();
            assert!(!pending.load(std::sync::atomic::Ordering::Acquire));
            pcm.extend(samples(rest));
            assert_eq!(pcm.len(), 8200 * 24);
            assert!(pcm[..7850 * 24].iter().all(|&s| s == 100));
            assert!(pcm[7850 * 24..8000 * 24].iter().all(|&s| s == 3141));
            assert!(pcm[8000 * 24..].iter().all(|&s| s == 2000));
        }
    }

    #[test]
    fn archived_audio_keeps_short_final_packet_and_excludes_unselected_speech() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer =
            hound::WavWriter::create(dir.path().join("audio.wav"), crate::audio::SPEC).unwrap();
        for _ in 0..2360 {
            writer.write_sample(777i16).unwrap();
            writer.write_sample(123i16).unwrap();
        }
        writer.finalize().unwrap();
        let turn = |id, start| Turn {
            start,
            end: start + 50,
            source: 1,
            file: "audio.wav".into(),
            layer: Some(store::TranscriptTurn::new(id, "speech")),
            ..Default::default()
        };
        let (wav, map, more) = audio(
            dir.path(),
            vec![turn(1, 0), turn(2, 50)],
            &BTreeSet::from([2]),
            usize::MAX,
            None,
        )
        .unwrap();
        assert!(!more);
        assert_eq!(map, vec![json!({"turn_id":2,"start":0,"end":50})]);
        let mut reader = hound::WavReader::new(Cursor::new(wav)).unwrap();
        let samples = reader
            .samples::<i16>()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(samples.len(), 1200);
        assert!(samples[..1160].iter().all(|n| *n == 123));
        assert!(samples[1160..].iter().all(|n| *n == 0));
    }
}
