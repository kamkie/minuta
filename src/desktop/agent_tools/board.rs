//! Topic, fact and question operations. Evidence rules and storage come from
//! conversation::merge, so both Astra Live protocols build the same board.
use super::{
    Ledger, Meeting, Op, Reject, Status, checked, conversation, fingerprint, hint_key, line, merge,
    tasks, topic_key,
};
use crate::desktop::merge::Moved;
use crate::store::{
    AnswerState, Highlight, Kind, MeetingTopics, SpokenQuestion, Topic, TopicStatus,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// A structural size limit. It says nothing about what the facts mean.
pub(super) const SPLIT_FACTS: usize = 12;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(super) enum BoardOp {
    CreateTopic {
        title: String,
        summary: Option<String>,
    },
    UpdateTopic {
        topic_id: String,
        title: Option<String>,
        status: Option<TopicStatus>,
        summary: Option<String>,
    },
    SplitTopic {
        source_topic_id: String,
        topics: Vec<Part>,
    },
    MergeTopics {
        source_topic_ids: Vec<String>,
        target_topic_id: String,
        combined_title: Option<String>,
    },
    AddFact {
        topic_id: String,
        replaces_entry_id: Option<String>,
        kind: Kind,
        text: String,
        turn_id: u64,
        quote: String,
        owner: Option<String>,
        deadline: Option<String>,
        follow_up_question_id: Option<String>,
    },
    OpenQuestion {
        topic_id: String,
        text: String,
        intent: String,
        turn_ids: Vec<u64>,
        known: Option<String>,
        gaps: Option<Vec<String>>,
    },
    ReviseSource {
        topic_id: String,
        turn_id: u64,
        quote: String,
        question_id: Option<String>,
        entry_id: Option<String>,
        text: Option<String>,
        #[serde(default)]
        reanchor: bool,
        #[serde(default)]
        retract: bool,
    },
    UpdateQuestion {
        question_id: String,
        state: AnswerState,
        known: Option<String>,
        gaps: Option<Vec<String>>,
        answer: Option<String>,
        answer_turn_id: Option<u64>,
        answer_quote: Option<String>,
        speaker_independent: Option<bool>,
    },
}

/// One of the topics that replace a split one.
#[derive(Deserialize)]
pub(super) struct Part {
    title: String,
    summary: Option<String>,
    entry_ids: Vec<String>,
}

/// What an operation did beyond its receipt.
#[derive(Default)]
pub(super) struct Effects {
    /// The topic before the user changed its status.
    pub undo: Option<Topic>,
    pub moved: Vec<Moved>,
}

impl BoardOp {
    /// Whether the operation writes a summary, going by its own fields only.
    pub fn summarizes(&self) -> bool {
        match self {
            Self::CreateTopic { summary, .. } | Self::UpdateTopic { summary, .. } => {
                summary.is_some()
            }
            _ => false,
        }
    }
}

/// Names that the board operations of one call give to their new items. Later
/// calls of the same turn may use them too.
#[derive(Clone, Default)]
pub(super) struct Refs {
    known: BTreeMap<String, String>,
    // An entry ID means something only within its topic.
    facts: BTreeMap<String, (String, String)>,
    // Names whose item was refused, or could mean two things.
    unclear: BTreeSet<String>,
}

impl Refs {
    /// Replace names announced by earlier operations with the assigned IDs.
    pub fn resolve(&self, op: &mut Value, board: &MeetingTopics) -> Result<(), Reject> {
        let swap = |value: &mut Value| {
            let Some(name) = value.as_str() else {
                return Ok(());
            };
            if self.unclear.contains(name) {
                return Err(Reject::invalid(
                    "unclear_ref",
                    "The ref of this item was refused. Repeat both with a new ref.",
                ));
            }
            if let Some(id) = self.known.get(name) {
                *value = json!(id);
            }
            Ok(())
        };
        for (key, value) in fields(op) {
            if key.ends_with("_id") {
                swap(value)?;
            } else if key.ends_with("_ids") || key == "merge_targets" {
                let mut items = value.as_array_mut().into_iter().flatten();
                items.try_for_each(swap)?;
            }
        }
        let Some(owner) = op["topic_id"].as_str().or(op["source_topic_id"].as_str()) else {
            return Ok(());
        };
        let owner = merge::canonical(board, owner.trim()).to_owned();
        let swap = |value: &mut Value| {
            let Some((home, entry)) = value.as_str().and_then(|name| self.facts.get(name)) else {
                return Ok(());
            };
            // After a split or a removal the name must not reach whatever
            // else the topic holds.
            let held = *home == owner
                && topic(board, home).is_ok_and(|at| {
                    let facts = &board.topics[at].related;
                    facts.iter().any(|h| h.entry_id == *entry)
                });
            if !held {
                return Err(Reject::invalid(
                    "moved_ref",
                    "This topic does not hold the fact with this ref. Use the fact's current topic and entry ID.",
                ));
            }
            *value = json!(entry);
            Ok(())
        };
        for (key, value) in fields(op) {
            if key.ends_with("_id") {
                swap(value)?;
            } else if key == "entry_ids" {
                let mut items = value.as_array_mut().into_iter().flatten();
                items.try_for_each(swap)?;
            }
        }
        Ok(())
    }

    /// Names keep their fact when a merge or a split moves it.
    pub fn follow(&mut self, moved: &[Moved]) {
        for place in self.facts.values_mut() {
            if let Some([_, now]) = moved.iter().find(|[before, _]| before == place) {
                place.clone_from(now);
            }
        }
    }

    /// Refuse a name that already means something else. It stays unusable
    /// until its item exists.
    pub fn reserve(&mut self, name: &str, board: &MeetingTopics) -> Result<(), Reject> {
        let taken = topic(board, name).is_ok()
            || question(board, name).is_some()
            || board
                .topics
                .iter()
                .flat_map(|t| &t.related)
                .any(|h| h.entry_id == name);
        let first = self.unclear.insert(name.to_owned());
        let named = self.known.contains_key(name) || self.facts.contains_key(name);
        if !taken && first && !named {
            return Ok(());
        }
        Err(if taken {
            Reject::invalid("reserved_ref", "This ref is the ID of an existing item.")
        } else {
            Reject::invalid("duplicate_ref", "Give each new item its own ref.")
        })
    }

    pub fn name(&mut self, name: &str, id: &str) {
        self.known.insert(name.to_owned(), id.to_owned());
        self.unclear.remove(name);
    }

    pub fn name_fact(&mut self, name: &str, topic: &str, entry: &str) {
        self.facts
            .insert(name.to_owned(), (topic.to_owned(), entry.to_owned()));
        self.unclear.remove(name);
    }
}

/// The fields of an operation and of the topics it lists.
fn fields(op: &mut Value) -> impl Iterator<Item = (&String, &mut Value)> {
    let (lists, plain): (Vec<_>, Vec<_>) = op
        .as_object_mut()
        .into_iter()
        .flatten()
        .partition(|(key, _)| *key == "topics");
    let listed = lists
        .into_iter()
        .filter_map(|(_, list)| list.as_array_mut());
    let listed = listed.flatten().filter_map(Value::as_object_mut).flatten();
    plain.into_iter().chain(listed)
}

pub(super) fn fact_count(topic: &Topic) -> usize {
    topic
        .related
        .iter()
        .filter(|h| h.kind != Kind::Question)
        .count()
}

/// Give every question and fact a permanent address, including those saved
/// before they had one.
pub(in crate::desktop) fn ensure_ids(board: &mut MeetingTopics) {
    for topic in &mut board.topics {
        for i in 0..topic.related.len() {
            if !topic.related[i].entry_id.is_empty() {
                continue;
            }
            let h = &topic.related[i];
            let mut next = topic.fields.get("next_entry").and_then(Value::as_u64);
            let id = loop {
                let slot = next.unwrap_or_default();
                next = Some(slot + 1);
                let id = format!("e{}-{slot}", h.turn_id);
                if !topic.related.iter().any(|h| h.entry_id == id) {
                    break id;
                }
            };
            if h.has_task() {
                // Its result is stored under the ID it had by position.
                let task = tasks::task_id(topic, h, i);
                topic.fields.entry("task_origins").or_insert(json!({}))[&id] = json!(task);
            }
            topic.fields.insert("next_entry".into(), json!(next));
            topic.related[i].entry_id = id;
        }
    }
    number(
        &mut board.memory,
        board.topics.iter_mut().flat_map(|t| &mut t.questions),
    );
}

pub(in crate::desktop) fn number<'a>(
    memory: &mut Value,
    questions: impl Iterator<Item = &'a mut SpokenQuestion>,
) {
    let missing = |q: &SpokenQuestion| q.question_id.is_empty();
    let mut questions = questions.filter(|q| missing(q)).peekable();
    if questions.peek().is_none() {
        return;
    }
    if !memory.is_object() {
        *memory = json!({});
    }
    let mut next = memory["next_question"].as_u64().unwrap_or(1);
    for q in questions {
        q.question_id = format!("q-{next}");
        next += 1;
    }
    memory["next_question"] = json!(next);
}

/// Follow a question that a merge folded into an identical one.
pub(in crate::desktop) fn question(board: &MeetingTopics, id: &str) -> Option<(usize, usize)> {
    let mut id = id.trim().to_owned();
    for _ in 0..32 {
        for (i, topic) in board.topics.iter().enumerate() {
            if let Some(j) = topic.questions.iter().position(|q| q.question_id == id) {
                return Some((i, j));
            }
        }
        id = board.memory["question_aliases"][&id].as_str()?.to_owned();
    }
    None
}

pub(super) fn topic(board: &MeetingTopics, id: &str) -> Result<usize, Reject> {
    let id = merge::canonical(board, id.trim());
    board
        .topics
        .iter()
        .position(|t| !id.is_empty() && topic_key(t) == id)
        .ok_or_else(|| Reject::invalid("unknown_topic", "Use a current topic ID."))
}

fn topic_item(id: &str) -> String {
    format!("topic:{id}")
}
/// A rename or a new status leaves the summary as it was.
pub(super) fn summary_item(id: &str) -> String {
    format!("summary:{id}")
}
fn fact_item(topic: &str, entry: &str) -> String {
    format!("fact:{topic}/{entry}")
}
fn question_item(id: &str) -> String {
    format!("question:{id}")
}

pub(super) fn items(board: &MeetingTopics) -> impl Iterator<Item = (String, u64)> {
    board.topics.iter().flat_map(|t| {
        let id = topic_key(t);
        let meta = fingerprint(&(
            &t.title,
            &t.status,
            t.fields.get("manual"),
            t.fields.get("summary"),
        ));
        let facts = t
            .related
            .iter()
            .filter(|h| h.kind != Kind::Question)
            .map(|h| {
                (
                    fact_item(&id, &h.entry_id),
                    fingerprint(&(
                        &h.text,
                        h.kind,
                        &h.owner,
                        &h.deadline,
                        h.turn_id,
                        &h.quote,
                        &h.follow_up,
                    )),
                )
            });
        // Positions move when a late caption arrives. The cited words do not.
        let cited = |proof: &Value| json!([proof["turn_id"], proof["quote"]]);
        let questions = t.questions.iter().map(|q| {
            let sources = q.sources.iter().map(cited).collect::<Vec<_>>();
            let answer = q.answer.as_ref().map(cited);
            (
                question_item(&q.question_id),
                fingerprint(&(&q.text, q.state, &q.known, &q.gaps, sources, answer)),
            )
        });
        let summary = fingerprint(&t.fields.get("summary"));
        [(topic_item(&id), meta), (summary_item(&id), summary)]
            .into_iter()
            .chain(facts)
            .chain(questions)
            .collect::<Vec<_>>()
    })
}

pub(super) fn closed_by_user(topic: &Topic) -> bool {
    !conversation::open(topic) && topic.fields.get("manual") == Some(&json!(true))
}

fn owned_title(topic: &Topic) -> bool {
    topic.fields.get("automatic_title") != Some(&json!(true))
}

/// A split removes the topic, so one the user added or closed stays whole.
pub(super) fn splittable(topic: &Topic) -> bool {
    !owned_title(topic) && !closed_by_user(topic)
}

fn guard_open(topic: &Topic) -> Result<(), Reject> {
    if closed_by_user(topic) {
        return Err(Reject::locked(
            "closed_by_user",
            "The user closed or deferred this topic.",
        ));
    }
    Ok(())
}

fn free_title(board: &MeetingTopics, title: &str, except: Option<usize>) -> Result<(), Reject> {
    if conversation::removed(&board.memory, title) {
        return Err(Reject::locked(
            "removed_by_user",
            "The user deleted this topic.",
        ));
    }
    let key = hint_key(title);
    if board
        .topics
        .iter()
        .enumerate()
        .any(|(i, t)| Some(i) != except && hint_key(&t.title) == key)
    {
        return Err(Reject::invalid(
            "duplicate_title",
            "Another topic has this title.",
        ));
    }
    Ok(())
}

fn set_summary(topic: &mut Topic, text: &str) -> Result<(), Reject> {
    if text.trim().is_empty() {
        topic.fields.remove("summary");
    } else {
        let text = checked(text, 600, "summary")?;
        topic.fields.insert("summary".into(), json!(text));
    }
    Ok(())
}

fn create(
    board: &mut MeetingTopics,
    title: String,
    summary: Option<&str>,
) -> Result<usize, Reject> {
    let mut topic = Topic {
        title,
        status: TopicStatus::Open,
        related: vec![],
        questions: vec![],
        detail: String::new(),
        quote: String::new(),
        fields: Default::default(),
    };
    topic.fields.insert(
        "id".into(),
        json!(conversation::new_id(&board.topics, &board.memory)),
    );
    topic.fields.insert("automatic_title".into(), json!(true));
    if let Some(text) = summary {
        set_summary(&mut topic, text)?;
    }
    board.topics.push(topic);
    Ok(board.topics.len() - 1)
}

fn evidence<'a>(
    m: &Meeting,
    turns: &'a [Value],
    turn_id: u64,
    quote: Option<&str>,
) -> Result<&'a Value, Reject> {
    let at = turns
        .iter()
        .position(|t| t["turn_id"] == turn_id)
        .ok_or_else(|| Reject::invalid("unknown_turn", ""))?;
    let turn = &turns[at];
    if turn["muted"] == true {
        return Err(Reject::locked("muted_turn", ""));
    }
    let Some(quote) = quote else { return Ok(turn) };
    if hint_key(quote).is_empty()
        || quote.chars().count() > 600
        || !turn["text"].as_str().is_some_and(|s| s.contains(quote))
    {
        return Err(Reject::invalid(
            "quote_not_found",
            "Copy a contiguous substring of the turn's text field, not display_text.",
        ));
    }
    if m.rows[at]
        .manual_edit
        .as_ref()
        .is_some_and(|text| !text.contains(quote))
    {
        return Err(Reject::invalid(
            "quote_contradicts_edit",
            "The user changed these words. Quote a part that the edit kept.",
        ));
    }
    Ok(turn)
}

fn propose(m: &Meeting, board: &mut MeetingTopics, turns: &[Value], change: Value) {
    let before = board.topics.clone();
    conversation::merge(
        board,
        &before,
        turns,
        0..turns.len(),
        &json!({"changes":[change]}),
        Some(m.notes.unwrap_or_default()),
    );
}

fn rejected() -> Reject {
    Reject::invalid(
        "not_accepted",
        "The change does not follow from this evidence and the current board.",
    )
}

// A topic created by title gets its first evidence with its first entry.
fn anchor(topic: &mut Topic, kind: Kind, turn: &Value, quote: &str) {
    if topic.fields.contains_key("evidence") {
        return;
    }
    topic
        .fields
        .insert("evidence".into(), conversation::evidence(turn, quote));
    topic.fields.insert("kind".into(), json!(kind));
    topic.quote = quote.to_owned();
}

fn gaps(list: Option<Vec<String>>) -> Result<Option<Vec<String>>, Reject> {
    list.map(|items| {
        items
            .iter()
            .filter(|s| !s.trim().is_empty())
            .map(|s| checked(s, 240, "gaps"))
            .collect()
    })
    .transpose()
}

pub(super) fn apply(
    m: &Meeting,
    board: &mut MeetingTopics,
    turns: &[Value],
    ledger: &Ledger,
    base: u64,
    op: BoardOp,
    effects: &mut Effects,
) -> Op {
    match op {
        BoardOp::CreateTopic { title, summary } => {
            let title = line(&title, 180, "title")?;
            let key = hint_key(&title);
            if conversation::removed(&board.memory, &title) {
                return Err(Reject::locked(
                    "removed_by_user",
                    "The user deleted this topic.",
                ));
            }
            let alias = merge::alias(&board.memory, &key);
            if let Some(i) = board.topics.iter().position(|t| {
                hint_key(&t.title) == key || alias.as_ref().is_some_and(|id| topic_key(t) == *id)
            }) {
                return Ok(json!({"topic_id":topic_key(&board.topics[i]),"existing":true}));
            }
            let at = create(board, title, summary.as_deref())?;
            Ok(json!({"topic_id":topic_key(&board.topics[at])}))
        }
        BoardOp::UpdateTopic {
            topic_id,
            title,
            status,
            summary,
        } => {
            let at = topic(board, &topic_id)?;
            let id = topic_key(&board.topics[at]);
            ledger.fresh(&topic_item(&id), base)?;
            if title.is_none() && status.is_none() && summary.is_none() {
                return Err(Reject::invalid("empty_update", ""));
            }
            if let Some(title) = title {
                let title = line(&title, 180, "title")?;
                if title != board.topics[at].title {
                    if owned_title(&board.topics[at]) {
                        return Err(Reject::locked("user_title", "The user named this topic."));
                    }
                    free_title(board, &title, Some(at))?;
                    board.topics[at].title = title;
                }
            }
            if m.private_command
                && let Some(status) = status
            {
                use crate::desktop::A;
                let action = match status {
                    TopicStatus::Open => A::Reopen(at),
                    TopicStatus::Covered => A::Cover(at),
                    TopicStatus::Deferred => A::Later(at),
                };
                effects.undo = action.set_topic_status(board);
            } else if let Some(status) = status
                && json!(status) != json!(board.topics[at].status)
            {
                let item = &mut board.topics[at];
                if item.fields.get("manual") == Some(&json!(true)) {
                    return Err(Reject::locked("user_status", "The user set this status."));
                }
                if !matches!(status, TopicStatus::Open)
                    && item.questions.iter().any(SpokenQuestion::pending)
                {
                    return Err(Reject::invalid(
                        "questions_pending",
                        "Settle or defer the topic's open questions first.",
                    ));
                }
                if matches!(status, TopicStatus::Covered)
                    && item
                        .questions
                        .iter()
                        .any(|q| q.state == AnswerState::Deferred)
                {
                    return Err(Reject::invalid(
                        "questions_deferred",
                        "Answer the topic's deferred questions first, or leave the topic deferred.",
                    ));
                }
                if matches!(status, TopicStatus::Open) {
                    item.fields.remove("manual");
                } else {
                    // Automatic closures stay revisable by later evidence.
                    item.fields.insert("manual".into(), json!(false));
                }
                item.fields.insert("progress".into(), json!(status));
                item.status = status;
            }
            if let Some(text) = summary {
                set_summary(&mut board.topics[at], &text)?;
            }
            Ok(json!({"topic_id":id}))
        }
        BoardOp::SplitTopic {
            source_topic_id,
            topics,
        } => {
            let (reply, moved) = split(m, board, turns, ledger, base, &source_topic_id, topics)?;
            effects.moved = moved;
            Ok(reply)
        }
        BoardOp::MergeTopics {
            source_topic_ids,
            target_topic_id,
            combined_title,
        } => join(
            board,
            ledger,
            base,
            &source_topic_ids,
            &target_topic_id,
            combined_title.as_deref(),
            &mut effects.moved,
        ),
        BoardOp::AddFact {
            topic_id,
            replaces_entry_id,
            kind,
            text,
            turn_id,
            quote,
            owner,
            deadline,
            follow_up_question_id,
        } => {
            let at = topic(board, &topic_id)?;
            let id = topic_key(&board.topics[at]);
            guard_open(&board.topics[at])?;
            if matches!(kind, Kind::Question | Kind::Deferred) {
                return Err(Reject::invalid(
                    "fact_kind",
                    "Use open_question for questions and update_topic to defer a subject.",
                ));
            }
            let text = checked(&text, 480, "text")?;
            let quote = quote.trim();
            let turn = evidence(m, turns, turn_id, Some(quote))?;
            let Some(manual) = m.notes else {
                return Err(Reject::locked(
                    "live_notes_off",
                    "The user turned live notes off.",
                ));
            };
            if conversation::duplicates_note(&text, manual) {
                return Err(Reject::locked(
                    "in_user_notes",
                    "The user's notes already contain this.",
                ));
            }
            if conversation::removed(&board.memory, &text) {
                return Err(Reject::locked("removed_by_user", ""));
            }
            let mut change = json!({"id":id,"kind":kind,"text":text,"turn_id":turn_id,"quote":quote,
                "owner":owner,"deadline":deadline});
            let linked = follow_up_question_id.and_then(|q| question(board, &q));
            if let Some((i, n)) = linked.filter(|(i, _)| *i == at) {
                change["follow_up"] = json!(board.topics[i].questions[n].intent);
            }
            let target = replaces_entry_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(entry) = target {
                if !board.topics[at].related.iter().any(|h| h.entry_id == entry) {
                    return Err(Reject::invalid("unknown_entry", ""));
                }
                ledger.fresh(&fact_item(&id, entry), base)?;
                change["replaces_id"] = json!(entry);
            }
            // A split can have moved the question to another topic. A revision
            // that names it again keeps the link.
            let kept = linked.filter(|(i, _)| *i != at && kind == Kind::Action);
            let kept = kept.and_then(|_| {
                let old = board.topics[at].related.iter().find(|h| match target {
                    Some(entry) => h.entry_id == entry,
                    None => hint_key(&h.text) == hint_key(&text),
                });
                let old = old.map(|h| h.follow_up.clone())?;
                (question(board, &old) == linked).then_some(old)
            });
            propose(m, board, turns, change);
            let item = &mut board.topics[at];
            let entry = item
                .related
                .iter_mut()
                // Another entry can already say the same in the same words.
                .filter(|h| target.is_none_or(|id| h.entry_id == id))
                .find(|h| h.turn_id == turn_id && h.text == text && h.quote == quote)
                .map(|h| {
                    if let Some(kept) = kept {
                        h.follow_up = kept;
                    }
                    (h.entry_id.clone(), h.follow_up.clone())
                })
                .ok_or_else(rejected)?;
            anchor(item, kind, turn, quote);
            let (entry, follow_up) = entry;
            let mut reply = json!({"topic_id":id,"entry_id":entry});
            if !follow_up.is_empty() {
                reply["follow_up_question_id"] = json!(follow_up);
            }
            Ok(reply)
        }
        BoardOp::OpenQuestion {
            topic_id,
            text,
            intent,
            turn_ids,
            known,
            gaps: missing,
        } => {
            let at = topic(board, &topic_id)?;
            let id = topic_key(&board.topics[at]);
            guard_open(&board.topics[at])?;
            let text = checked(&text, 480, "text")?;
            let intent = line(&intent, 180, "intent")?;
            let known = known
                .filter(|s| !s.trim().is_empty())
                .map(|s| checked(&s, 600, "known"))
                .transpose()?;
            let missing = gaps(missing)?;
            // The latest source completes the question and anchors its evidence.
            let mut last: Option<&Value> = None;
            for turn_id in &turn_ids {
                let turn = evidence(m, turns, *turn_id, None)?;
                if last.is_none_or(|t| t["index"].as_u64() < turn["index"].as_u64()) {
                    last = Some(turn);
                }
            }
            let turn = last.ok_or_else(|| {
                Reject::invalid("evidence_required", "turn_ids must name the asking turns.")
            })?;
            let quote: String = turn["text"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .chars()
                .take(600)
                .collect();
            let quote = quote.trim();
            let existing = board.topics[at]
                .questions
                .iter()
                .any(|q| q.intent == intent);
            propose(
                m,
                board,
                turns,
                json!({"id":id,"kind":"question","question_text":text,"intent":intent,
                    "question_turn_ids":turn_ids,"turn_id":turn["turn_id"],"quote":quote}),
            );
            ensure_ids(board);
            let item = &mut board.topics[at];
            let q = item
                .questions
                .iter_mut()
                .find(|q| q.intent == intent)
                .ok_or_else(rejected)?;
            if q.state == AnswerState::Open {
                if let Some(known) = known {
                    q.known = known;
                }
                if let Some(missing) = missing {
                    q.gaps = missing;
                }
            }
            let mut reply = json!({"topic_id":id,"question_id":q.question_id,"state":q.state});
            if existing {
                reply["existing"] = json!(true);
            }
            anchor(item, Kind::Question, turn, quote);
            Ok(reply)
        }
        BoardOp::ReviseSource {
            topic_id,
            turn_id,
            quote,
            question_id,
            entry_id,
            text,
            reanchor,
            retract,
        } => {
            if [reanchor, retract, text.is_some()]
                .into_iter()
                .filter(|v| *v)
                .count()
                != 1
            {
                return Err(Reject::invalid(
                    "revision_required",
                    "Choose reanchor, replacement text or explicit retraction.",
                ));
            }
            let at = topic(board, &topic_id)?;
            guard_open(&board.topics[at])?;
            let turn = evidence(m, turns, turn_id, None)?;
            let row = m
                .rows
                .iter()
                .find(|r| r.turn_id == turn_id)
                .ok_or_else(rejected)?;
            let quote = quote.trim();
            if row.hidden()
                || row.private_audio
                || quote.is_empty()
                || quote.chars().count() > 600
                || !row.visible().contains(quote)
            {
                return Err(Reject::invalid(
                    "revised_quote_required",
                    "Quote the current visible caption.",
                ));
            }
            let text = text.map(|t| checked(&t, 480, "text")).transpose()?;
            if text
                .as_deref()
                .is_some_and(|t| conversation::removed(&board.memory, t))
            {
                return Err(Reject::locked("removed_by_user", ""));
            }
            let item = &mut board.topics[at];
            let id = topic_key(item);
            let revised = |old: &str| {
                if old.is_empty() || row.visible().contains(old) || !row.supports(old) {
                    return Err(Reject::invalid(
                        "source_unchanged",
                        "The original quote still stands or is not from this turn.",
                    ));
                }
                Ok(())
            };
            let mut changed = retract;
            let old = match (&question_id, &entry_id) {
                (Some(key), None) => {
                    ledger.fresh(&question_item(key), base)?;
                    let n = item
                        .questions
                        .iter()
                        .position(|q| q.question_id == *key && q.pending())
                        .ok_or_else(|| Reject::invalid("unknown_open_question", ""))?;
                    let q = &mut item.questions[n];
                    let source = q
                        .sources
                        .iter_mut()
                        .find(|s| s["turn_id"] == turn_id)
                        .ok_or_else(rejected)?;
                    let old = source["quote"].as_str().ok_or_else(rejected)?.to_owned();
                    revised(&old)?;
                    // Keep the board entry that mirrors the spoken question in sync.
                    item.related.retain_mut(|h| {
                        if h.kind != Kind::Question || h.text != q.text {
                            return true;
                        }
                        if retract {
                            return false;
                        }
                        if let Some(replacement) = &text {
                            h.text.clone_from(replacement);
                        }
                        if h.turn_id == turn_id {
                            h.quote = quote.into();
                        }
                        true
                    });
                    if retract {
                        item.questions.remove(n);
                    } else {
                        source["quote"] = json!(quote);
                        if let Some(text) = &text
                            && q.text != *text
                        {
                            changed = true;
                            q.text.clone_from(text);
                            q.state = AnswerState::Open;
                            q.answer = None;
                            q.gaps.clear();
                            q.known.clear();
                        }
                    }
                    old
                }
                (None, Some(key)) => {
                    ledger.fresh(&fact_item(&id, key), base)?;
                    let n = item
                        .related
                        .iter()
                        .position(|h| {
                            h.entry_id == *key && h.turn_id == turn_id && h.kind != Kind::Question
                        })
                        .ok_or_else(rejected)?;
                    let fact = &mut item.related[n];
                    revised(&fact.quote)?;
                    let old = fact.quote.clone();
                    if retract {
                        // Other readings of this caption need their words in it.
                        fact.superseded
                            .retain(|h| h.turn_id != turn_id || row.visible().contains(&h.quote));
                        // The user can have edited another caption since.
                        let stands = |h: &crate::store::Highlight| {
                            evidence(m, turns, h.turn_id, None).is_ok() && h.stands(m.rows)
                        };
                        if !fact.withdraw(stands) {
                            item.related.remove(n);
                        }
                    } else {
                        if let Some(text) = &text {
                            changed = fact.text != *text;
                            fact.text.clone_from(text);
                            // Another meaning can be another commitment.
                            if changed {
                                fact.follow_up.clear();
                            }
                        }
                        fact.quote = quote.to_owned();
                    }
                    old
                }
                _ => {
                    return Err(Reject::invalid(
                        "one_target_required",
                        "Supply question_id or entry_id.",
                    ));
                }
            };
            conversation::revise_source(item, turn, &old, (!retract).then_some(quote), changed);
            Ok(
                json!({"topic_id":id,"question_id":question_id,"entry_id":entry_id,"retracted":retract,"reanchored":!changed}),
            )
        }
        BoardOp::UpdateQuestion {
            question_id,
            state,
            known,
            gaps: missing,
            answer,
            answer_turn_id,
            answer_quote,
            speaker_independent,
        } => {
            let (at, n) = question(board, &question_id)
                .ok_or_else(|| Reject::invalid("unknown_question", "Use a current question ID."))?;
            guard_open(&board.topics[at])?;
            let q = &board.topics[at].questions[n];
            let id = q.question_id.clone();
            ledger.fresh(&question_item(&id), base)?;
            let text = |value: Option<String>, name| {
                value
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| checked(&s, 600, name))
                    .transpose()
            };
            let known = text(known, "known")?;
            let answer = text(answer, "answer")?;
            let missing = gaps(missing)?;
            let owner = topic_key(&board.topics[at]);
            let reply = json!({"topic_id":owner,"question_id":id,"state":state});
            if state == AnswerState::Open {
                // Reopening withdraws the answer. Its evidence stays in history.
                let item = &mut board.topics[at];
                let q = &mut item.questions[n];
                q.state = state;
                q.answer = None;
                q.known = known.unwrap_or_default();
                q.gaps = missing.unwrap_or_default();
                conversation::sync_questions(item);
                return Ok(reply);
            }
            let resolved = !matches!(
                state,
                AnswerState::Partial | AnswerState::Tentative | AnswerState::Unknown
            );
            let known = answer.or(known).unwrap_or_default();
            let missing = missing.unwrap_or_default();
            if known.is_empty() && state != AnswerState::Partial {
                return Err(Reject::invalid("answer_required", "Give answer or known."));
            }
            if state == AnswerState::Partial && missing.is_empty() {
                return Err(Reject::invalid(
                    "gaps_required",
                    "Name what is still missing.",
                ));
            }
            if resolved && !missing.is_empty() {
                return Err(Reject::invalid(
                    "gaps_remain",
                    "Use partial while gaps remain.",
                ));
            }
            let (Some(turn_id), Some(quote)) = (answer_turn_id, answer_quote) else {
                return Err(Reject::invalid(
                    "evidence_required",
                    "Give answer_turn_id and answer_quote.",
                ));
            };
            let quote = quote.trim();
            let turn = evidence(m, turns, turn_id, Some(quote))?;
            let independent = speaker_independent == Some(true);
            if resolved
                && !independent
                && turn["speaker"].as_str().is_some_and(|s| s.ends_with("(?)"))
            {
                return Err(Reject::invalid(
                    "speaker_unconfirmed",
                    "The speaker label is provisional. Set speaker_independent only if the answer holds whoever said it.",
                ));
            }
            let old = board.topics[at].clone();
            let mut change = json!({"id":owner,"kind":"observation","intent":old.questions[n].intent,
                "state":state,"known":known,"gaps":missing,"turn_id":turn_id,"quote":quote,
                "speaker_independent":independent});
            if state == AnswerState::Deferred {
                change["kind"] = json!(Kind::Deferred);
            }
            propose(m, board, turns, change);
            let item = &mut board.topics[at];
            let accepted = item.questions.iter().any(|q| {
                q.question_id == id
                    && q.state == state
                    && q.answer
                        .as_ref()
                        .is_some_and(|a| a["turn_id"] == turn_id && a["quote"] == quote)
            });
            if !accepted {
                return Err(rejected());
            }
            // Settling one question leaves the subject under update_topic. A topic
            // parked for its questions is covered once the last one has an answer.
            if !matches!(old.status, TopicStatus::Deferred) {
                item.status = old.status;
                for key in [MANUAL, PROGRESS] {
                    match old.fields.get(key) {
                        Some(value) => item.fields.insert(key.into(), value.clone()),
                        None => item.fields.remove(key),
                    };
                }
            }
            if !item.questions.iter().any(SpokenQuestion::pending) {
                item.fields.insert(PROGRESS.into(), json!(item.status));
            }
            conversation::sync_questions(item);
            Ok(reply)
        }
    }
}

const MANUAL: &str = "manual";
const PROGRESS: &str = "progress";

/// Every fact and question of a topic with its ID and text.
fn members(topic: &Topic) -> Vec<(&str, &str)> {
    let facts = topic
        .related
        .iter()
        .filter(|h| stands_alone(topic, h))
        .map(|h| (h.entry_id.as_str(), h.text.as_str()));
    let questions = topic
        .questions
        .iter()
        .map(|q| (q.question_id.as_str(), q.text.as_str()));
    facts.chain(questions).collect()
}
/// The question that an entry of the board repeats. The entry goes wherever
/// its question does. One with older wording is known by where it was asked.
pub(in crate::desktop) fn asked_by<'a>(
    topic: &'a Topic,
    h: &Highlight,
) -> Option<&'a SpokenQuestion> {
    if h.kind != Kind::Question {
        return None;
    }
    let asked = |q: &&SpokenQuestion| q.sources.iter().any(|s| s["turn_id"] == h.turn_id);
    let listed = |q: &SpokenQuestion| {
        let mut entries = topic.related.iter();
        entries.any(|e| (e.kind, e.turn_id, &e.text) == (h.kind, h.turn_id, &q.text))
    };
    let questions = || topic.questions.iter();
    questions()
        .find(|q| q.text == h.text)
        .or_else(|| questions().filter(asked).find(|q| !listed(q)))
        .or_else(|| questions().find(asked))
}
/// Whether a split has to place this entry by its own ID.
pub(super) fn stands_alone(topic: &Topic, h: &Highlight) -> bool {
    asked_by(topic, h).is_none()
}

/// The new topic of every item. A refusal names the items that are wrong, for
/// an agent that does not know all IDs of the topic.
fn assign(topic: &Topic, parts: &[Part]) -> Result<BTreeMap<String, usize>, Reject> {
    let members = members(topic);
    let mut homes = BTreeMap::new();
    let (mut unknown, mut repeated) = (Vec::new(), Vec::new());
    for (n, part) in parts.iter().enumerate() {
        for id in part.entry_ids.iter().map(|id| id.trim()) {
            if !members.iter().any(|(member, _)| *member == id) {
                unknown.push(id);
            } else if homes.insert(id.to_owned(), n).is_some() {
                repeated.push(id);
            }
        }
    }
    let missing = members
        .iter()
        .filter(|(id, _)| !homes.contains_key(*id))
        .map(|(id, text)| format!("{id} ({})", text.chars().take(80).collect::<String>()))
        .collect::<Vec<_>>();
    let missing = if missing.is_empty() {
        String::new()
    } else {
        format!(" Not assigned yet: {}.", missing.join("; "))
    };
    let (code, detail) = if !unknown.is_empty() {
        let ids = unknown.join(", ");
        ("unknown_entry", format!("Not in this topic: {ids}."))
    } else if !repeated.is_empty() {
        let ids = repeated.join(", ");
        ("duplicate_entry", format!("Named more than once: {ids}."))
    } else if !missing.is_empty() {
        let rule = "Every item needs one of the new topics.";
        ("unassigned_entries", rule.to_owned())
    } else if let Some(empty) = (0..parts.len()).find(|n| !homes.values().any(|home| home == n)) {
        let title = &parts[empty].title;
        ("empty_topic", format!("Give “{title}” a fact or question."))
    } else {
        return Ok(homes);
    };
    Err(Reject::invalid(code, detail + &missing))
}

/// Divide the timeline. A row goes to every topic that cites it. Context that
/// nothing cites stays with the evidence from its caption or right before it.
fn divide(item: &Topic, parts: &mut [Topic], turns: &[Value]) {
    let proofs = |t: &Topic| {
        let questions = t.questions.iter();
        let proofs = questions.flat_map(|q| q.sources.iter().chain(&q.answer));
        proofs.cloned().collect::<Vec<_>>()
    };
    let asked = parts.iter().map(proofs).collect::<Vec<_>>();
    let mut rows = merge::timeline(item).cloned().collect::<Vec<_>>();
    if let Some(last) = item.fields.get("evidence") {
        merge::cite(&mut rows, last.clone());
    }
    rows.sort_by_key(|row| row["index"].as_u64());
    let homes = |cited: &dyn Fn(&Topic, &[Value]) -> bool| {
        let homes = parts.iter().zip(&asked).enumerate();
        homes
            .filter(|(_, (t, asked))| cited(t, asked))
            .map(|(n, _)| n)
            .collect::<Vec<_>>()
    };
    let owners = rows
        .iter()
        .map(|row| {
            let exact = homes(&|t, asked| {
                let mut readings = t
                    .related
                    .iter()
                    .flat_map(|h| [h].into_iter().chain(&h.superseded));
                readings.any(|h| merge::cites(h, row))
                    || asked.iter().any(|proof| merge::same_source(proof, row))
            });
            if !exact.is_empty() {
                return exact;
            }
            homes(&|t, asked| {
                t.related.iter().any(|h| row["turn_id"] == h.turn_id)
                    || asked.iter().any(|proof| row["turn_id"] == proof["turn_id"])
            })
        })
        .collect::<Vec<_>>();
    let mut near = owners.iter().find(|homes| !homes.is_empty()).cloned();
    let mut lists = vec![Vec::new(); parts.len()];
    for (row, owners) in rows.iter().zip(owners) {
        if !owners.is_empty() {
            near = Some(owners);
        }
        for n in near.as_deref().unwrap_or(&[0]) {
            merge::cite(&mut lists[*n], row.clone());
        }
    }
    for ((part, mut list), asked) in parts.iter_mut().zip(lists).zip(asked) {
        // Every item keeps its own evidence, also if the old topic listed
        // other words from that caption only.
        let facts = part.related.iter().filter(|h| h.kind != Kind::Question);
        for h in facts.flat_map(|h| std::iter::once(h).chain(&h.superseded)) {
            if !list.iter().any(|row| merge::cites(h, row))
                && let Some(turn) = turns
                    .iter()
                    .find(|t| t["turn_id"] == h.turn_id && t["muted"] != true)
            {
                list.push(conversation::evidence(turn, &h.quote));
            }
        }
        for proof in asked {
            if !list.iter().any(|row| row["turn_id"] == proof["turn_id"]) {
                let quote = proof["quote"].as_str().unwrap_or_default();
                let mut row = conversation::evidence(&proof, quote);
                if proof["said"].is_object() {
                    row["said"] = proof["said"].clone();
                }
                list.push(row);
            }
        }
        list.sort_by_key(|row| row["index"].as_u64());
        part.fields.insert("timeline".into(), json!(list));
    }
}

/// The running account of a topic goes with the evidence it came from. The
/// other new topics start from their own latest evidence.
fn hand_over(item: &Topic, parts: &mut [Topic]) {
    let intent = item.fields.get("intent");
    let proof = item.fields.get("evidence");
    let asks = |t: &Topic| t.questions.iter().any(|q| intent == Some(&json!(q.intent)));
    let holds = |t: &Topic| {
        proof.is_some_and(|proof| merge::timeline(t).any(|row| merge::same_source(row, proof)))
    };
    let owner = parts
        .iter()
        .position(|t| holds(t) && asks(t))
        .or_else(|| parts.iter().position(holds))
        .or_else(|| parts.iter().position(asks))
        .unwrap_or_default();
    for (n, part) in parts.iter_mut().enumerate() {
        let cited = |row: &&Value| {
            part.related.iter().any(|h| merge::cites(h, row))
                || part
                    .questions
                    .iter()
                    .flat_map(|q| q.sources.iter().chain(&q.answer))
                    .any(|proof| row["turn_id"] == proof["turn_id"])
        };
        let latest = merge::timeline(part).filter(cited).last().cloned();
        if let Some(latest) = latest {
            part.quote = latest["quote"].as_str().unwrap_or_default().into();
            part.fields.insert("evidence".into(), latest);
            let kind = part.related.last().map_or(Kind::Question, |h| h.kind);
            part.fields.insert("kind".into(), json!(kind));
        }
        if n == owner {
            merge::take_account(part, item);
        }
    }
}

/// Replace a topic with new ones that share out everything it holds.
fn split(
    m: &Meeting,
    board: &mut MeetingTopics,
    turns: &[Value],
    ledger: &Ledger,
    base: u64,
    source: &str,
    parts: Vec<Part>,
) -> Result<(Value, Vec<Moved>), Reject> {
    let at = topic(board, source)?;
    let from = topic_key(&board.topics[at]);
    guard_open(&board.topics[at])?;
    if owned_title(&board.topics[at]) && !m.private_command {
        return Err(Reject::locked(
            "user_topic",
            "The user added this topic. Leave it in place.",
        ));
    }
    ledger.fresh(&topic_item(&from), base)?;
    if parts.len() < 2 {
        return Err(Reject::invalid(
            "two_topics_required",
            "Name at least two new topics. Use update_topic to rename this one.",
        ));
    }
    let homes = assign(&board.topics[at], &parts)?;
    for id in homes.keys() {
        let fact = board.topics[at].related.iter().any(|h| h.entry_id == *id);
        let key = if fact {
            fact_item(&from, id)
        } else {
            question_item(id)
        };
        ledger.fresh(&key, base)?;
    }
    let first = board.topics.len();
    for part in parts {
        let title = line(&part.title, 180, "title")?;
        // The old title is free again.
        free_title(board, &title, Some(at))?;
        create(board, title, part.summary.as_deref())?;
    }
    let mut parts = board.topics.split_off(first);
    let item = board.topics[at].clone();
    let mut moved = Vec::new();
    for q in &item.questions {
        parts[homes[&q.question_id]].questions.push(q.clone());
    }
    for (i, h) in item.related.iter().enumerate() {
        let home = asked_by(&item, h).map_or(&h.entry_id, |q| &q.question_id);
        let part = &mut parts[homes[home]];
        let address = |topic: &str| (topic.to_owned(), h.entry_id.clone());
        moved.push([address(&from), address(&topic_key(part))]);
        if h.has_task() {
            // A completed task keeps its result under the original task ID.
            part.fields.entry("task_origins").or_insert(json!({}))[&h.entry_id] =
                json!(tasks::task_id(&item, h, i));
        }
        part.related.push(h.clone());
    }
    divide(&item, &mut parts, turns);
    hand_over(&item, &mut parts);
    for part in &mut parts {
        for key in ["next_entry", MANUAL] {
            if let Some(value) = item.fields.get(key) {
                part.fields.insert(key.into(), value.clone());
            }
        }
        // A topic parked for a question leaves its other subjects as they are.
        part.status = match item.status {
            TopicStatus::Deferred if merge::parked(&item) && !merge::parked(part) => {
                if part.questions.is_empty() {
                    TopicStatus::Open
                } else {
                    TopicStatus::Covered
                }
            }
            _ => item.status.clone(),
        };
        if conversation::open(part) && !conversation::open(&item) {
            part.fields.remove(MANUAL);
        }
        conversation::sync_questions(part);
        if !part.questions.iter().any(SpokenQuestion::pending) {
            part.fields.insert(PROGRESS.into(), json!(part.status));
        }
    }
    let made = parts
        .iter()
        .map(|t| json!({"topic_id":topic_key(t),"title":t.title,"fact_count":fact_count(t)}))
        .collect::<Vec<_>>();
    merge::replace(board, at, parts);
    Ok((json!({"removed_topic_id":from,"topics":made}), moved))
}

fn join(
    board: &mut MeetingTopics,
    ledger: &Ledger,
    base: u64,
    sources: &[String],
    target: &str,
    title: Option<&str>,
    moved: &mut Vec<Moved>,
) -> Op {
    let at = topic(board, target)?;
    let to = topic_key(&board.topics[at]);
    guard_open(&board.topics[at])?;
    ledger.fresh(&topic_item(&to), base)?;
    let mut from = Vec::new();
    for id in sources {
        let i = topic(board, id)?;
        let id = topic_key(&board.topics[i]);
        if id == to || from.contains(&id) {
            continue;
        }
        let source = &board.topics[i];
        if owned_title(source) || source.fields.get("manual") == Some(&json!(true)) {
            return Err(Reject::locked(
                "user_topic",
                "The user added or closed this topic. Use it as the target instead.",
            ));
        }
        if board.memory["declined_merges"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|pair| *pair == json!([id, to]) || *pair == json!([to, id]))
        {
            return Err(Reject::locked(
                "declined_by_user",
                "The user declined this merge.",
            ));
        }
        ledger.fresh(&topic_item(&id), base)?;
        from.push(id);
    }
    if from.is_empty() {
        return Err(Reject::invalid("nothing_to_merge", ""));
    }
    for id in &from {
        moved.extend(
            merge::combine(board, id, &to)
                .map_err(|_| Reject::new(Status::Stale, "topics_changed", ""))?,
        );
    }
    let at = topic(board, &to)?;
    if let Some(title) = title.filter(|s| !s.trim().is_empty()) {
        let title = line(title, 180, "combined_title")?;
        if title != board.topics[at].title {
            if owned_title(&board.topics[at]) {
                return Err(Reject::locked(
                    "user_title",
                    "The user named the target topic. Omit combined_title.",
                ));
            }
            free_title(board, &title, Some(at))?;
            merge::retitle(board, at, title);
        }
    }
    let questions = board.topics[at]
        .questions
        .iter()
        .map(|q| q.question_id.clone())
        .collect::<Vec<_>>();
    Ok(json!({"topic_id":to,"merged_topic_ids":from,"question_ids":questions}))
}
