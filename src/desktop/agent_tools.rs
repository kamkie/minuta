//! The five `minuta` tools through which an agent patches a live meeting.
//!
//! The engine is synchronous and owns no meeting data. A caller lends it the
//! current state, applies the returned effects on its own thread and only then
//! answers the agent. Nothing here can hold a lock across a remote call.
use super::{
    Hint, Stage,
    assistant::{hint_from, turns},
    board::topic_key,
    conversation, hint_key, hints, merge, opportunities, tasks,
};
use crate::{
    quality::ToolCall,
    store::{MeetingTopics, TranscriptTurn},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    hash::Hasher,
};

mod board;
mod cues;
mod edits;
mod note;
mod spec;
#[cfg(test)]
pub(super) mod tests;
mod transcript;

pub(super) use board::{asked_by, ensure_ids, number, question};
pub(super) use edits::{Edit, Edits, Read};
pub(super) use note::Note;
use spec::NAMESPACE;
pub(super) use spec::{editor, functions, update};
pub(super) use transcript::{moved_quote, quoted_from, revisable};

const MAX_OPS: usize = 40;
// A retry repeats a call of the same turn. This covers dozens of the largest
// turns, so a receipt outlives every retry. Reads are repeated instead.
const MAX_RECEIPTS: usize = 4_096;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Ok,
    Stale,
    Locked,
    Invalid,
}

struct Reject {
    status: Status,
    code: &'static str,
    detail: String,
    hint_id: Option<String>,
}

impl Reject {
    fn new(status: Status, code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            status,
            code,
            detail: detail.into(),
            hint_id: None,
        }
    }
    fn invalid(code: &'static str, detail: impl Into<String>) -> Self {
        Self::new(Status::Invalid, code, detail)
    }
    fn locked(code: &'static str, detail: impl Into<String>) -> Self {
        Self::new(Status::Locked, code, detail)
    }
}

/// Fields reported for one accepted operation, including any minted ID.
type Op = Result<Value, Reject>;

fn checked(text: &str, limit: usize, field: &'static str) -> Result<String, Reject> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > limit {
        return Err(Reject::invalid(
            "text_length",
            format!("{field} needs 1-{limit} characters."),
        ));
    }
    Ok(text.to_owned())
}

fn line(text: &str, limit: usize, field: &'static str) -> Result<String, Reject> {
    let text = checked(text, limit, field)?;
    if text.chars().any(char::is_control) {
        return Err(Reject::invalid(
            "single_line",
            format!("{field} must be one line."),
        ));
    }
    Ok(text)
}

fn fingerprint(value: &impl Serialize) -> u64 {
    let mut hash = std::hash::DefaultHasher::new();
    hash.write(&serde_json::to_vec(value).unwrap_or_default());
    hash.finish()
}

/// One observed version of an item.
#[derive(Clone, Copy, PartialEq)]
struct Mark {
    content: u64,
    // The attributed speaker of a caption, None while it has none.
    speaker: Option<u64>,
}

impl From<u64> for Mark {
    fn from(content: u64) -> Self {
        Self {
            content,
            speaker: None,
        }
    }
}

impl Mark {
    /// The caption only gained its speaker.
    fn settles(self, old: Self) -> bool {
        self.content == old.content && old.speaker.is_none()
    }
}

/// Revisions of one entity. Comparing content catches edits made by the user,
/// speech recognition and other agents without hooks at every call site.
#[derive(Clone, Default)]
struct Ledger {
    rev: u64,
    // Content and the revision of its last conflicting change. Removed items
    // keep the revision of their removal, so a stale write cannot bring them
    // back.
    items: BTreeMap<String, (Option<Mark>, u64)>,
}

impl Ledger {
    fn observe<M: Into<Mark>>(&mut self, items: impl Iterator<Item = (String, M)>) {
        let next = self.rev + 1;
        let mut current = items
            .map(|(key, mark)| (key, mark.into()))
            .collect::<BTreeMap<_, Mark>>();
        let mut changed = false;
        for (key, item) in &mut self.items {
            let mark = current.remove(key);
            if item.0 != mark {
                let settled = item.0.zip(mark).is_some_and(|(old, new)| new.settles(old));
                *item = (mark, if settled { item.1 } else { next });
                changed = true;
            }
        }
        for (key, mark) in current {
            self.items.insert(key, (Some(mark), next));
            changed = true;
        }
        if changed {
            self.rev = next;
        }
    }

    /// An operation conflicts only when its own target moved since base_rev.
    fn fresh(&self, key: &str, base: u64) -> Result<(), Reject> {
        match self.items.get(key) {
            Some((_, rev)) if *rev > base => Err(Reject::new(
                Status::Stale,
                "target_changed",
                format!("Changed at revision {rev}. Check its current state before retrying."),
            )),
            _ => Ok(()),
        }
    }
}

/// Current meeting state, lent for the duration of one call.
pub(super) struct Meeting<'a> {
    pub topics: &'a mut MeetingTopics,
    pub transcript: &'a str,
    pub rows: &'a [TranscriptTurn],
    pub voice_choices: &'a Value,
    /// The user's own notes, or None with automatic live notes turned off.
    pub notes: Option<&'a str>,
    pub hints: &'a mut Vec<Hint>,
    /// Ranking context of the current update. None keeps hints silent.
    pub run: Option<&'a mut hints::HintRun>,
    /// The user is reading a card.
    pub hold: bool,
    /// Captions accept corrections.
    pub writable: bool,
    /// New cards help only while the meeting is being recorded.
    pub recording: bool,
    pub private_command: bool,
    pub ms: u64,
}

/// Effects for the caller to apply before publishing the receipt.
#[derive(Default)]
pub(super) struct Outcome {
    pub reply: Value,
    /// Topics or hints changed and need saving.
    pub board: bool,
    pub undo_status: Vec<crate::store::Topic>,
    pub note: bool,
    /// One atomic replacement set, including emptied source rows.
    pub transcript_changes: Vec<TranscriptTurn>,
    /// How those changes affect what somebody read before.
    pub edits: Vec<Edit>,
}

type CallId = (String, String, String);

#[derive(Clone, Default)]
struct Receipts {
    replies: BTreeMap<CallId, Value>,
    order: VecDeque<CallId>,
}

impl Receipts {
    fn insert(&mut self, id: CallId, reply: Value) {
        if self.replies.insert(id.clone(), reply).is_none() {
            self.order.push_back(id);
        }
        if self.order.len() > MAX_RECEIPTS
            && let Some(old) = self.order.pop_front()
        {
            self.replies.remove(&old);
        }
    }
}

/// Clone before a call and discard the copy if its effects cannot be saved.
#[derive(Clone, Default)]
pub(super) struct Engine {
    transcript: Ledger,
    board: Ledger,
    notes: Ledger,
    hints: Ledger,
    receipts: Receipts,
    // Names from the last board call, valid within its turn.
    refs: board::Refs,
    refs_turn: (String, String),
    // Only the current reply's successful edits can supply new answer quotes.
    corrected: BTreeMap<u64, String>,
    // Caption versions the agent has already received.
    delivered: BTreeMap<u64, u64>,
    /// This call comes from the separate audio lane, so the board agent has to
    /// hear about its changes.
    pub separate_editor: bool,
    pub note: Note,
    /// Accepted calls and rejected operations, for logs and replays.
    pub calls: BTreeMap<&'static str, usize>,
    pub rejected: BTreeMap<&'static str, usize>,
}

#[derive(Deserialize)]
struct Batch {
    base_rev: u64,
    ops: Vec<Value>,
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum View {
    Summary,
    Topics,
    Questions,
    Note,
    Turns,
    Hints,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Query {
    what: Option<Vec<View>>,
    from_turn_id: Option<u64>,
    limit: Option<usize>,
    topic_id: Option<String>,
}

fn failure(code: &str, message: impl Into<String>) -> Value {
    json!({"status":"error","code":code,"message":message.into()})
}

impl Engine {
    fn observe(&mut self, m: &Meeting) {
        self.transcript.observe(
            m.rows
                .iter()
                .zip(m.transcript.lines())
                .map(|(r, l)| (transcript::key(r.turn_id), transcript::mark(r, l))),
        );
        self.board.observe(board::items(m.topics));
        self.hints.observe(cues::items(m.topics, m.hints));
        self.notes.observe(self.note.items());
    }

    fn revisions(&self) -> Value {
        json!({"transcript_rev":self.transcript.rev,"board_rev":self.board.rev,
            "note_rev":self.notes.rev,"hint_rev":self.hints.rev})
    }

    /// Compact orientation for a new batch. Content stays behind get_state.
    pub fn header(&mut self, m: &mut Meeting) -> Value {
        ensure_ids(m.topics);
        self.observe(m);
        let mut state = self.revisions();
        state["topics"] = m
            .topics
            .topics
            .iter()
            .map(|t| json!({"topic_id":topic_key(t),"fact_count":board::fact_count(t)}))
            .collect();
        state["open_question_ids"] = m
            .topics
            .topics
            .iter()
            .flat_map(|t| &t.questions)
            .filter(|q| q.pending())
            .map(|q| json!(q.question_id))
            .collect();
        state["active_hint_ids"] = cues::active(m.topics, m.hints)
            .into_iter()
            .map(|h| h["hint_id"].clone())
            .collect();
        state
    }

    /// Orientation for an agent that has no get_state tool. IDs come with the
    /// titles they belong to, facts and section text stay out.
    pub fn briefing(&mut self, m: &mut Meeting) -> Value {
        let mut state = self.header(m);
        for (row, topic) in state["topics"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .zip(&m.topics.topics)
        {
            row["title"] = json!(topic.title);
            row["status"] = json!(topic.status);
        }
        let questions = m.topics.topics.iter().flat_map(|t| {
            t.questions
                .iter()
                .filter(|q| q.pending())
                .map(|q| json!({"question_id":q.question_id,"topic_id":topic_key(t),"text":q.text}))
        });
        state["open_questions"] = questions.collect();
        // A parked question can still be answered.
        let parked = m
            .topics
            .topics
            .iter()
            .filter(|t| !board::closed_by_user(t))
            .flat_map(|t| t.questions.iter().map(move |q| (t, q)))
            .filter(|(_, q)| q.state == crate::store::AnswerState::Deferred)
            .map(
                |(t, q)| json!({"question_id":q.question_id,"topic_id":topic_key(t),"text":q.text}),
            )
            .collect::<Vec<_>>();
        if !parked.is_empty() {
            state["deferred_questions"] = json!(parked);
        }
        let revised = m
            .rows
            .iter()
            .zip(m.transcript.lines())
            .filter(|(r, line)| {
                !r.hidden()
                    && !r.private_audio
                    && !crate::live::muted_line(line)
                    && (r.raw_text != r.visible() || !r.prior_evidence.is_empty())
            })
            .map(|(r, _)| (r.turn_id, r))
            .collect::<BTreeMap<_, _>>();
        let mut sources = Vec::new();
        for topic in &m.topics.topics {
            for q in topic.questions.iter().filter(|q| q.pending()) {
                for proof in &q.sources {
                    if let Some(row) = proof["turn_id"].as_u64().and_then(|id| revised.get(&id))
                        && proof["quote"]
                            .as_str()
                            .is_some_and(|s| !row.visible().contains(s))
                    {
                        sources.push(json!({"topic_id":topic_key(topic),"question_id":q.question_id,"turn_id":row.turn_id,"caption":row.visible(),"text":q.text}));
                    }
                }
            }
            for fact in topic
                .related
                .iter()
                .filter(|h| h.kind != crate::store::Kind::Question)
            {
                if let Some(row) = revised
                    .get(&fact.turn_id)
                    .filter(|r| !r.visible().contains(&fact.quote))
                {
                    sources.push(json!({"topic_id":topic_key(topic),"entry_id":fact.entry_id,"turn_id":fact.turn_id,"caption":row.visible(),"text":fact.text}));
                }
            }
        }
        if !sources.is_empty() {
            state["revised_sources"] = json!(sources);
        }
        state["hints"] = cues::active(m.topics, m.hints)
            .into_iter()
            .map(|h| json!({"hint_id":h["hint_id"],"text":h["text"]}))
            .collect();
        state["note"] = self.note.state(false);
        if let Some(state) = state.as_object_mut() {
            state.remove("open_question_ids");
            state.remove("active_hint_ids");
        }
        state
    }

    /// Captions already delivered to the agent that somebody else changed.
    pub fn edited(&self, transcript: &str, rows: &[TranscriptTurn]) -> Vec<Value> {
        let current = turns(transcript, rows, 0);
        rows.iter()
            .zip(transcript.lines())
            .zip(current)
            .filter(|((row, line), _)| {
                !row.hidden()
                    && self
                        .delivered
                        .get(&row.turn_id)
                        .is_some_and(|hash| *hash != transcript::hash(row, line))
            })
            .map(|(_, turn)| turn)
            .collect()
    }

    /// Record the captions of an accepted batch.
    pub fn deliver(&mut self, transcript: &str, rows: &[TranscriptTurn]) {
        for (row, line) in rows.iter().zip(transcript.lines()) {
            self.delivered
                .insert(row.turn_id, transcript::hash(row, line));
        }
    }

    /// Execute one tool call. A replayed call returns its first receipt.
    pub fn call(&mut self, m: &mut Meeting, call: &ToolCall) -> Outcome {
        let id = (
            call.thread_id.clone(),
            call.turn_id.clone(),
            call.call_id.clone(),
        );
        if let Some(reply) = self.receipts.replies.get(&id) {
            return Outcome {
                reply: reply.clone(),
                ..Default::default()
            };
        }
        ensure_ids(m.topics);
        self.observe(m);
        let mut out = Outcome::default();
        // The separate audio lane can patch captions between board_ops and
        // hint_ops. Its turn belongs to the editor, not the board agent.
        let turn = (call.thread_id.clone(), call.turn_id.clone());
        if !self.separate_editor && self.refs_turn != turn {
            self.refs = Default::default();
            self.corrected.clear();
            self.refs_turn = turn;
        }
        // An isolated thread calls the same tools without a namespace.
        let known = match call.namespace.as_deref() {
            _ if self.separate_editor && call.tool != spec::TRANSCRIPT => None,
            None | Some(NAMESPACE) => spec::name(&call.tool),
            Some(_) => None,
        };
        out.reply = match known {
            Some(spec::GET_STATE) => self.state(m, &call.arguments),
            Some(spec::BOARD) => self.board_apply(m, &call.arguments, &mut out),
            Some(spec::NOTE) => self.note_patch(&call.arguments, &mut out),
            Some(spec::TRANSCRIPT) => self.transcript_patch(m, &call.arguments, &mut out),
            Some(spec::HINT) => self.hint(m, &call.arguments, &mut out),
            _ => failure("unknown_tool", "Use one of the minuta tools."),
        };
        if let Some(name) = known {
            *self.calls.entry(name).or_default() += 1;
        }
        // Reads change nothing and must not displace a write's receipt.
        if known != Some(spec::GET_STATE) {
            self.receipts.insert(id, out.reply.clone());
        }
        out
    }

    // One bad, stale or protected operation leaves its siblings intact.
    fn batch<T: DeserializeOwned>(
        &mut self,
        args: &Value,
        rev: u64,
        mut apply: impl FnMut(&mut Self, u64, T) -> Op,
    ) -> Result<Vec<Value>, Value> {
        let batch = Batch::deserialize(args)
            .map_err(|e| failure("invalid_params", format!("Expected base_rev and ops: {e}")))?;
        if batch.ops.is_empty() || batch.ops.len() > MAX_OPS {
            return Err(failure(
                "op_count",
                format!("Send 1-{MAX_OPS} operations in one call."),
            ));
        }
        if batch.base_rev > rev {
            return Err(failure(
                "future_revision",
                format!("The current revision is {rev}."),
            ));
        }
        let mut results = Vec::new();
        for (index, op) in batch.ops.into_iter().enumerate() {
            let mut row = json!({"index":index,"op":op["op"]});
            let result = T::deserialize(op)
                .map_err(|e| Reject::invalid("invalid_params", e.to_string()))
                .and_then(|op| apply(self, batch.base_rev, op));
            match result {
                Ok(fields) => {
                    row["status"] = json!(Status::Ok);
                    if let (Some(row), Value::Object(fields)) = (row.as_object_mut(), fields) {
                        row.extend(fields);
                    }
                }
                Err(error) => {
                    *self.rejected.entry(error.code).or_default() += 1;
                    row["status"] = json!(error.status);
                    row["code"] = json!(error.code);
                    if !error.detail.is_empty() {
                        row["message"] = json!(error.detail);
                    }
                    if let Some(id) = error.hint_id {
                        row["hint_id"] = json!(id);
                    }
                }
            }
            results.push(row);
        }
        Ok(results)
    }

    fn receipt(results: Vec<Value>, rev: u64) -> Value {
        let accepted = accepted(&results);
        let status = if accepted == results.len() {
            "ok"
        } else if accepted > 0 {
            "partial"
        } else {
            "rejected"
        };
        json!({"status":status,"new_rev":rev,"results":results})
    }

    fn anchor_answer(&self, m: &Meeting, op: &mut Value, id: &str, key: &str) {
        if let Some(turn) = op[id].as_u64()
            && let Some(text) = self.corrected.get(&turn)
            && let Some(row) = m
                .rows
                .iter()
                .find(|r| r.turn_id == turn && r.visible() == text)
        {
            super::citations::anchor_answer(row, &mut op[key]);
        }
    }

    fn board_apply(&mut self, m: &mut Meeting, args: &Value, out: &mut Outcome) -> Value {
        let mut turns = turns(m.transcript, m.rows, 0);
        conversation::trace_joins(&mut turns, m.rows);
        let mut current = m.topics.clone();
        let mut hints = m.hints.clone();
        // A structured update cannot wait for new IDs. It names a new item with
        // ref and uses that name in later operations.
        let mut refs = board::Refs::default();
        let mut rewritten = BTreeSet::new();
        let mut replaced = BTreeSet::new();
        let results = self.batch(args, self.board.rev, |engine, base, mut op: Value| {
            refs.resolve(&mut op, &current)?;
            engine.anchor_answer(m, &mut op, "answer_turn_id", "answer_quote");
            // A split names each of its new topics.
            let single = std::slice::from_ref(&op);
            let named = op["topics"].as_array().map_or(single, Vec::as_slice);
            let names = named
                .iter()
                .map(|item| item["ref"].as_str().map(str::to_owned))
                .collect::<Vec<_>>();
            for name in names.iter().flatten() {
                refs.reserve(name, &current)?;
            }
            let adds = op["op"] == "add_fact";
            let op = board::BoardOp::deserialize(op)
                .map_err(|e| Reject::invalid("invalid_params", e.to_string()))?;
            let summarizes = op.summarizes();
            // A later check can fail after an earlier field was staged.
            let mut next = current.clone();
            let mut effects = board::Effects::default();
            let mut result =
                board::apply(m, &mut next, &turns, &engine.board, base, op, &mut effects)?;
            tasks::sync_follow_ups(&mut next);
            // Equal wording or a shared intent can change or displace an
            // existing item that the operation did not name.
            let before = board::items(&current).collect::<BTreeMap<_, _>>();
            let after = board::items(&next).collect::<BTreeMap<_, _>>();
            for (key, hash) in &before {
                let kept = match after.get(key) {
                    Some(now) => now == hash,
                    // A split or merge moves a fact without changing it.
                    None => after
                        .iter()
                        .any(|(new, now)| now == hash && !before.contains_key(new)),
                };
                if !kept {
                    engine.board.fresh(key, base)?;
                }
            }
            out.undo_status.extend(effects.undo);
            refs.follow(&effects.moved);
            if adds {
                replaced.extend(conversation::replaced_facts(&current.topics, &next.topics));
            }
            current = next;
            // The next operation can remove the saved pin that a card follows.
            hints.iter_mut().for_each(|h| h.follow(&current));
            if summarizes
                && result["existing"] != true
                && let Some(id) = result["topic_id"].as_str()
            {
                rewritten.insert(id.to_owned());
            }
            let single = result["topics"].is_null();
            for (n, name) in names.into_iter().enumerate() {
                let item = if single {
                    &mut result
                } else {
                    &mut result["topics"][n]
                };
                let id = |key: &str| item[key].as_str();
                // A summary written with a split already knows this batch.
                if !single && let Some(id) = id("topic_id") {
                    rewritten.insert(id.to_owned());
                }
                let Some(name) = name else { continue };
                if let (Some(topic), Some(entry)) = (id("topic_id"), id("entry_id")) {
                    refs.name_fact(&name, topic, entry);
                } else if let Some(id) = id("question_id").or(id("topic_id")) {
                    refs.name(&name, id);
                }
                item["ref"] = json!(name);
            }
            Ok(result)
        });
        let mut results = match results {
            Ok(results) => results,
            Err(reply) => return reply,
        };
        self.refs = refs;
        // The order of operations in one call does not matter. A summary that
        // changed after this batch was prepared is newer than the batch.
        let base = args["base_rev"].as_u64().unwrap_or_default();
        let mut retired = BTreeSet::new();
        for topic in &mut current.topics {
            let id = topic_key(topic);
            if replaced.contains(&id)
                && !rewritten.contains(&id)
                && self.board.fresh(&board::summary_item(&id), base).is_ok()
                && topic.fields.remove("summary").is_some()
            {
                retired.insert(id);
            }
        }
        for row in results
            .iter_mut()
            .filter(|r| r["status"] == json!(Status::Ok))
        {
            let Some(id) = row["topic_id"].as_str() else {
                continue;
            };
            if row["op"] == "add_fact" && retired.contains(id) {
                row["summary"] = json!("removed");
            } else if (row["op"] == "update_question"
                || row["op"] == "add_fact" && replaced.contains(id))
                && !rewritten.contains(id)
                && current
                    .topics
                    .iter()
                    .any(|t| topic_key(t) == id && t.fields.contains_key("summary"))
            {
                // Only the agent can tell if this summary still holds.
                row["summary"] = json!("unchanged");
            }
        }
        if accepted(&results) > 0 {
            *m.topics = current;
            *m.hints = hints;
            out.board = true;
            self.observe(m);
        }
        let mut reply = Self::receipt(results, self.board.rev);
        let mut large = Vec::new();
        reply["topics"] = m
            .topics
            .topics
            .iter()
            .map(|t| {
                let count = board::fact_count(t);
                if count > board::SPLIT_FACTS && board::splittable(t) {
                    large.push(topic_key(t));
                }
                json!({"topic_id":topic_key(t),"fact_count":count})
            })
            .collect();
        if !large.is_empty() {
            reply["split_recommended"] = json!(large);
            reply["notice"] = json!(format!(
                "These topics hold more than {} facts. If one covers separate subjects, replace it with split_topic.",
                board::SPLIT_FACTS
            ));
        }
        reply
    }

    fn note_patch(&mut self, args: &Value, out: &mut Outcome) -> Value {
        let results = self.batch(args, self.notes.rev, |engine, base, op: note::NoteOp| {
            for key in op.targets(&engine.note) {
                engine.notes.fresh(&key, base)?;
            }
            engine.note.apply(op)
        });
        let results = match results {
            Ok(results) => results,
            Err(reply) => return reply,
        };
        out.note = accepted(&results) > 0;
        self.notes.observe(self.note.items());
        let mut reply = Self::receipt(results, self.notes.rev);
        reply["section_ids"] = json!(self.note.section_ids(note::Layer::Note));
        reply["detail_section_ids"] = json!(self.note.section_ids(note::Layer::Details));
        reply
    }

    fn transcript_patch(&mut self, m: &mut Meeting, args: &Value, out: &mut Outcome) -> Value {
        let mut rows = m.rows.to_vec();
        let results = self.batch(
            args,
            self.transcript.rev,
            |engine, base, op: transcript::TranscriptOp| {
                let ledger = &engine.transcript;
                transcript::apply(m, &mut rows, op, ledger, base, &mut out.edits)
            },
        );
        let results = match results {
            Ok(results) => results,
            Err(reply) => return reply,
        };
        if !self.separate_editor {
            // The agent takes its own corrections into account.
            out.edits.iter_mut().for_each(Edit::acknowledge);
        }
        out.transcript_changes = rows
            .iter()
            .zip(m.rows)
            .filter(|(new, old)| new != old)
            .map(|(new, _)| new.clone())
            .collect();
        if !out.transcript_changes.is_empty() {
            if !self.separate_editor {
                for row in &out.transcript_changes {
                    self.corrected.insert(row.turn_id, row.visible().to_owned());
                }
            }
            let lines = rows
                .iter()
                .zip(m.rows)
                .zip(m.transcript.lines())
                .map(|((row, old), line)| {
                    if row.attributes(old)
                        && let Some(next) = row.patched_line(old, line)
                    {
                        return std::borrow::Cow::Owned(next);
                    }
                    std::borrow::Cow::Borrowed(line)
                })
                .collect::<Vec<_>>();
            self.transcript.observe(
                rows.iter()
                    .zip(&lines)
                    .map(|(r, l)| (transcript::key(r.turn_id), transcript::mark(r, l))),
            );
            // The agent knows its own wording.
            for (row, line) in rows.iter().zip(&lines) {
                if !self.separate_editor
                    && out
                        .transcript_changes
                        .iter()
                        .any(|r| r.turn_id == row.turn_id)
                    && let Some(seen) = self.delivered.get_mut(&row.turn_id)
                {
                    *seen = transcript::hash(row, line);
                }
            }
        }
        Self::receipt(results, self.transcript.rev)
    }

    /// Dry-run the board on a copy so refs, locks and evidence checks agree
    /// with final application. Only new preview cards leave this copy.
    pub fn preview(&mut self, m: &mut Meeting, prefix: &Value) {
        self.observe(m);
        self.refs = Default::default();
        self.corrected.clear();
        let base = &prefix["base"];
        if base["board_rev"] != self.board.rev || base["hint_rev"] != self.hints.rev {
            return;
        }
        if prefix["board_ops"]
            .as_array()
            .is_some_and(|ops| !ops.is_empty())
        {
            let args = json!({"base_rev":self.board.rev,"ops":prefix["board_ops"]});
            self.board_apply(m, &args, &mut Outcome::default());
        }
        for mut op in prefix["hint_ops"].as_array().into_iter().flatten().cloned() {
            if op["op"] == "show"
                && self.refs.resolve(&mut op, m.topics).is_ok()
                && let Ok(op) = cues::HintOp::deserialize(op)
            {
                let _ = cues::apply(m, &self.hints, self.hints.rev, op, true);
            }
        }
    }

    fn hint(&mut self, m: &mut Meeting, args: &Value, out: &mut Outcome) -> Value {
        let results = self.batch(args, self.hints.rev, |engine, base, mut op: Value| {
            engine.refs.resolve(&mut op, m.topics)?;
            engine.anchor_answer(m, &mut op, "turn_id", "quote");
            let op = cues::HintOp::deserialize(op)
                .map_err(|e| Reject::invalid("invalid_params", e.to_string()))?;
            cues::apply(m, &engine.hints, base, op, false)
        });
        let results = match results {
            Ok(results) => results,
            Err(reply) => return reply,
        };
        out.board = accepted(&results) > 0;
        if let Some(run) = &m.run {
            run.discard(m.hints);
        }
        self.observe(m);
        let mut reply = Self::receipt(results, self.hints.rev);
        reply["active_hint_ids"] = cues::active(m.topics, m.hints)
            .into_iter()
            .map(|h| h["hint_id"].clone())
            .collect();
        reply
    }

    fn state(&self, m: &Meeting, args: &Value) -> Value {
        let query = if args.is_null() {
            Query::default()
        } else {
            match Query::deserialize(args) {
                Ok(query) => query,
                Err(e) => return failure("invalid_params", e.to_string()),
            }
        };
        let only = match query.topic_id.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(id) => match board::topic(m.topics, id) {
                Ok(at) => Some(at),
                Err(error) => return failure(error.code, error.detail),
            },
            None => None,
        };
        let what = query.what.filter(|v| !v.is_empty()).unwrap_or_else(|| {
            let mut views = vec![View::Summary];
            if only.is_some() {
                views = vec![View::Topics, View::Questions];
            }
            if query.from_turn_id.is_some() {
                views.push(View::Turns);
            }
            views
        });
        let summary = what.contains(&View::Summary);
        let wants = |view: View| summary || what.contains(&view);
        let selected = m
            .topics
            .topics
            .iter()
            .enumerate()
            .filter(|(i, _)| only.is_none_or(|at| at == *i))
            .map(|(_, t)| t);
        let mut state = self.revisions();
        state["status"] = json!("ok");
        if wants(View::Topics) {
            state["topics"] = selected
                .clone()
                .map(|t| {
                    let mut row = json!({"topic_id":topic_key(t),"title":t.title,"status":t.status,
                        "summary":t.fields.get("summary"),"fact_count":board::fact_count(t)});
                    if t.fields.get("manual") == Some(&json!(true)) {
                        row["set_by_user"] = json!(true);
                    }
                    if only.is_some() {
                        row["facts"] = t
                            .related
                            .iter()
                            .filter(|h| board::stands_alone(t, h))
                            .map(|h| {
                                json!({"entry_id":h.entry_id,"kind":h.kind,"text":h.text,
                                    "turn_id":h.turn_id,"owner":h.owner,"deadline":h.deadline})
                            })
                            .collect();
                        row["settled_questions"] = t
                            .questions
                            .iter()
                            .filter(|q| !q.pending())
                            .map(|q| json!({"question_id":q.question_id,"text":q.text,"state":q.state}))
                            .collect();
                    }
                    row
                })
                .collect();
        }
        if wants(View::Questions) {
            state["open_questions"] = selected
                .flat_map(|t| t.questions.iter().map(move |q| (t, q)))
                .filter(|(_, q)| q.pending())
                .map(|(t, q)| {
                    let asked = q.sources.iter().filter_map(|s| s["turn_id"].as_u64());
                    // Age in turns since the question was last asked.
                    let age = asked
                        .clone()
                        .filter_map(|id| m.rows.iter().position(|r| r.turn_id == id))
                        .max()
                        .map(|at| m.rows.len() - 1 - at);
                    json!({"question_id":q.question_id,"topic_id":topic_key(t),"text":q.text,
                        "intent":q.intent,"state":q.state,"known":q.known,"gaps":q.gaps,
                        "turn_ids":asked.collect::<Vec<_>>(),"age_turns":age})
                })
                .collect();
        }
        if wants(View::Note) {
            state["note"] = self.note.state(what.contains(&View::Note));
        }
        if wants(View::Hints) {
            state["hints"] = json!(cues::active(m.topics, m.hints));
        }
        if what.contains(&View::Turns) {
            let limit = query.limit.unwrap_or(20).clamp(1, 100);
            let start = match query.from_turn_id {
                Some(id) => match m.rows.iter().position(|r| r.turn_id == id) {
                    Some(at) => at,
                    None => return failure("unknown_turn", ""),
                },
                None => m
                    .rows
                    .iter()
                    .enumerate()
                    .rev()
                    .filter(|(_, r)| !r.hidden())
                    .nth(limit - 1)
                    .map_or(0, |(i, _)| i),
            };
            let mut visible = turns(m.transcript, m.rows, start)
                .into_iter()
                .filter(|t| t["hidden"] != true);
            state["turns"] = visible.by_ref().take(limit).collect();
            state["more_turns"] = json!(visible.next().is_some());
        }
        state
    }
}

fn accepted(results: &[Value]) -> usize {
    results
        .iter()
        .filter(|r| r["status"] == json!(Status::Ok))
        .count()
}
