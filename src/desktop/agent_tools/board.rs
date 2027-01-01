//! Topic, fact and question operations. Evidence rules and storage come from
//! conversation::merge, so both Astra Live protocols build the same board.
use super::{
    Ledger, Meeting, Op, Reject, Status, checked, conversation, fingerprint, hint_key, line, merge,
    tasks, topic_key,
};
use crate::store::{AnswerState, Kind, MeetingTopics, SpokenQuestion, Topic, TopicStatus};
use serde::Deserialize;
use serde_json::{Value, json};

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
        new_title: String,
        new_summary: Option<String>,
        move_entry_ids: Vec<String>,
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

/// Names that the board operations of one call give to their new items. Later
/// calls of the same turn may use them too.
#[derive(Clone, Default)]
pub(super) struct Refs {
    known: std::collections::BTreeMap<String, String>,
    // Names whose item was refused, or could mean two things.
    unclear: std::collections::BTreeSet<String>,
}

impl Refs {
    /// Replace names announced by earlier operations with the assigned IDs.
    pub fn resolve(&self, op: &mut Value) -> Result<(), Reject> {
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
        let fields = op.as_object_mut().into_iter().flatten();
        for (key, value) in fields {
            if key.ends_with("_id") {
                swap(value)?;
            } else if key.ends_with("_ids") || key == "merge_targets" {
                value
                    .as_array_mut()
                    .into_iter()
                    .flatten()
                    .try_for_each(swap)?;
            }
        }
        Ok(())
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
        if !taken && first && !self.known.contains_key(name) {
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
}

pub(super) fn fact_count(topic: &Topic) -> usize {
    topic
        .related
        .iter()
        .filter(|h| h.kind != Kind::Question)
        .count()
}

/// Give every question a permanent address, including those saved earlier.
pub(in crate::desktop) fn ensure_ids(board: &mut MeetingTopics) {
    let missing = |q: &SpokenQuestion| q.question_id.is_empty();
    if !board.topics.iter().flat_map(|t| &t.questions).any(missing) {
        return;
    }
    if !board.memory.is_object() {
        board.memory = json!({});
    }
    let mut next = board.memory["next_question"].as_u64().unwrap_or(1);
    for q in board
        .topics
        .iter_mut()
        .flat_map(|t| &mut t.questions)
        .filter(|q| missing(q))
    {
        q.question_id = format!("q-{next}");
        next += 1;
    }
    board.memory["next_question"] = json!(next);
}

/// Follow a question that a merge folded into an identical one.
fn question(board: &MeetingTopics, id: &str) -> Option<(usize, usize)> {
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
fn summary_item(id: &str) -> String {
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
        let meta = fingerprint(&(&t.title, &t.status, t.fields.get("manual")));
        let summary = fingerprint(&t.fields.get("summary"));
        let facts = t
            .related
            .iter()
            .filter(|h| h.kind != Kind::Question)
            .map(|h| {
                (
                    fact_item(&id, &h.entry_id),
                    fingerprint(&(&h.text, h.kind, &h.owner, &h.deadline, h.turn_id, &h.quote)),
                )
            });
        // Positions move when a late caption arrives. The cited words do not.
        let cited = |proof: &Value| json!([proof["turn_id"], proof["quote"]]);
        let questions = t.questions.iter().map(|q| {
            let sources = q.sources.iter().map(cited).collect::<Vec<_>>();
            let answer = q.answer.as_ref().map(cited);
            (
                question_item(&q.question_id),
                fingerprint(&(
                    &q.text,
                    q.state,
                    &q.known,
                    &q.gaps,
                    sources,
                    answer,
                    q.withdrawal_rev,
                )),
            )
        });
        [(topic_item(&id), meta), (summary_item(&id), summary)]
            .into_iter()
            .chain(facts)
            .chain(questions)
            .collect::<Vec<_>>()
    })
}

fn closed_by_user(topic: &Topic) -> bool {
    !conversation::open(topic) && topic.fields.get("manual") == Some(&json!(true))
}

fn owned_title(topic: &Topic) -> bool {
    topic.fields.get("automatic_title") != Some(&json!(true))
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

fn answer_source<'a>(m: &'a Meeting, turn_id: u64, quote: &'a str) -> Result<&'a str, Reject> {
    let mut sources = m.rows.iter().filter(|row| row.turn_id == turn_id);
    let row = sources
        .next()
        .ok_or_else(|| Reject::invalid("unknown_turn", ""))?;
    if sources.next().is_some() || row.private_audio || row.hidden() {
        return Err(Reject::locked("unavailable_source", ""));
    }
    if row.evidence_text().contains(quote) {
        if crate::desktop::citations::answer_moved(row, quote) {
            return Err(Reject::invalid(
                "ambiguous_quote",
                "Quote a longer, unique passage.",
            ));
        }
        return Ok(quote);
    }
    Ok(crate::desktop::citations::original_answer(row, quote).unwrap_or(quote))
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
    undo: &mut Option<Topic>,
) -> Op {
    // Preserve summaries refreshed either concurrently or earlier in this batch.
    let can_clear_summary = |item: &Topic, id: &str| {
        item.fields.contains_key("summary")
            && ledger.fresh(&summary_item(id), base).is_ok()
            && topic(m.topics, id).is_ok_and(|i| {
                m.topics.topics[i].fields.get("summary") == item.fields.get("summary")
            })
    };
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
                *undo = action.set_topic_status(board);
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
                ledger.fresh(&summary_item(&id), base)?;
                set_summary(&mut board.topics[at], &text)?;
            }
            Ok(json!({"topic_id":id}))
        }
        BoardOp::SplitTopic {
            source_topic_id,
            new_title,
            new_summary,
            move_entry_ids,
        } => split(
            board,
            ledger,
            base,
            &source_topic_id,
            &new_title,
            new_summary.as_deref(),
            &move_entry_ids,
        ),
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
            let requested = replaces_entry_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(entry) = requested {
                let item = &board.topics[at];
                let old = item
                    .related
                    .iter()
                    .find(|h| h.entry_id == entry)
                    .ok_or_else(|| Reject::invalid("unknown_entry", ""))?;
                ledger.fresh(&fact_item(&id, entry), base)?;
                if old.turn_id != turn_id && old.text != text && can_clear_summary(item, &id) {
                    change["summary"] = json!("");
                }
                change["replaces_id"] = json!(entry);
            } else if crate::desktop::board::target(&board.topics[at].related, "", "", &text)
                .is_err()
            {
                return Err(rejected());
            }
            propose(m, board, turns, change);
            let item = &mut board.topics[at];
            let entry = item
                .related
                .iter()
                .find(|h| {
                    requested.is_none_or(|id| h.entry_id == id)
                        && h.turn_id == turn_id
                        && h.text == text
                        && h.quote == quote
                })
                .map(|h| h.entry_id.clone())
                .ok_or_else(rejected)?;
            anchor(item, kind, turn, quote);
            Ok(json!({"topic_id":id,"entry_id":entry}))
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
                .find(|q| q.intent == intent);
            let withdrawn = existing.is_some_and(|q| q.answer.is_some())
                && can_clear_summary(&board.topics[at], &id);
            let existing = existing.is_some();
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
                if withdrawn {
                    item.fields.remove("summary");
                }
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
                    if text.as_ref().is_some_and(|t| *t != item.questions[n].text) {
                        merge::history::withdraw_answer(item, n);
                    }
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
                            q.withdraw();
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
                    revised(&item.related[n].quote)?;
                    if !reanchor {
                        conversation::deferral::forget(&mut board.memory, item, n);
                    }
                    let fact = &mut item.related[n];
                    let old = fact.quote.clone();
                    if retract {
                        item.related.remove(n);
                    } else {
                        if let Some(text) = &text {
                            changed = fact.text != *text;
                            fact.text.clone_from(text);
                        }
                        fact.quote = quote.to_owned();
                        if reanchor && fact.kind == Kind::Action {
                            merge::revise_action(&mut board.memory, item, n, Some(&old));
                            conversation::deferral::record(
                                &mut board.memory,
                                item,
                                &conversation::evidence(turn, quote),
                                false,
                            );
                        }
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
                if item.questions[n].answer.is_some() && can_clear_summary(item, &owner) {
                    item.fields.remove("summary");
                }
                merge::history::withdraw_answer(item, n);
                let q = &mut item.questions[n];
                if q.answer.is_some() {
                    q.withdraw();
                }
                q.state = state;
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
            let quote = answer_source(m, turn_id, quote.trim())?;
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
            let prior = &old.questions[n];
            // A correction may cite another passage of this very caption.
            // Expanding or narrowing the same quotation is still a rewording.
            if prior.answer.as_ref().is_some_and(|a| {
                a["turn_id"] != turn_id
                    || a["quote"]
                        .as_str()
                        .is_some_and(|old| !old.contains(quote) && !quote.contains(old))
            }) && (prior.state != state || prior.known != known || prior.gaps != missing)
                && can_clear_summary(&old, &owner)
            {
                change["summary"] = json!("");
            }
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
            // Settling one question leaves the subject under update_topic.
            item.status = old.status;
            for key in [MANUAL, PROGRESS] {
                match old.fields.get(key) {
                    Some(value) => item.fields.insert(key.into(), value.clone()),
                    None => item.fields.remove(key),
                };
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

fn split(
    board: &mut MeetingTopics,
    ledger: &Ledger,
    base: u64,
    source: &str,
    title: &str,
    summary: Option<&str>,
    ids: &[String],
) -> Op {
    let at = topic(board, source)?;
    let from = topic_key(&board.topics[at]);
    guard_open(&board.topics[at])?;
    ledger.fresh(&topic_item(&from), base)?;
    let title = line(title, 180, "new_title")?;
    free_title(board, &title, None)?;
    if ids.is_empty() {
        return Err(Reject::invalid("nothing_to_move", ""));
    }
    for id in ids {
        let item = &board.topics[at];
        let key = if !id.is_empty() && item.related.iter().any(|h| h.entry_id == *id) {
            fact_item(&from, id)
        } else if item.questions.iter().any(|q| q.question_id == *id) {
            question_item(id)
        } else {
            return Err(Reject::invalid(
                "unknown_entry",
                "move_entry_ids must belong to the source topic.",
            ));
        };
        ledger.fresh(&key, base)?;
    }
    let new = create(board, title, summary)?;
    let mut target = board.topics.remove(new);
    let item = &mut board.topics[at];
    conversation::deferral::clear_candidates(item);
    let owner = merge::history::card_owner(item);
    let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut item.questions)
        .into_iter()
        .partition(|q| ids.contains(&q.question_id));
    item.questions = kept;
    let mut stay = Vec::new();
    let mut moved = Vec::new();
    for (i, h) in std::mem::take(&mut item.related).into_iter().enumerate() {
        // The board also lists a question among the topic's entries.
        let asked = h.kind == Kind::Question && gone.iter().any(|q| q.text == h.text);
        if !asked && !ids.contains(&h.entry_id) {
            stay.push(h);
            continue;
        }
        if h.kind == Kind::Action {
            // A completed task keeps its result under the original task ID.
            let id = tasks::task_id(item, &h, i);
            target.fields.entry("task_origins").or_insert(json!({}))[&h.entry_id] = json!(id);
        }
        moved.push(h.entry_id.clone());
        target.related.push(h);
    }
    item.related = stay;
    target.questions = gone;
    if fact_count(item) == 0 && item.questions.is_empty() {
        return Err(Reject::invalid(
            "nothing_left",
            "Rename the topic instead of moving every entry.",
        ));
    }
    if let Some(next) = item.fields.get("next_entry") {
        target.fields.insert("next_entry".into(), next.clone());
    }
    merge::history::split(item, &mut target, owner);
    conversation::deferral::prune(item);
    conversation::deferral::prune(&mut target);
    conversation::sync_questions(&mut target);
    let to = topic_key(&target);
    let (count, left) = (fact_count(&target), fact_count(item));
    let asked = target
        .questions
        .iter()
        .map(merge::asked)
        .collect::<Vec<_>>();
    board.topics.push(target);
    // Undoing an earlier merge must leave these entries here.
    merge::moved_out(&mut board.memory, &from, &moved, &asked);
    Ok(
        json!({"topic_id":to,"source_topic_id":from,"moved":ids.len(),
        "fact_count":count,"source_fact_count":left}),
    )
}

fn join(
    board: &mut MeetingTopics,
    ledger: &Ledger,
    base: u64,
    sources: &[String],
    target: &str,
    title: Option<&str>,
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
        separate_intents(board, id, &to)?;
        let source = board.topics[topic(board, id)?].questions.clone();
        merge::combine(board, id, &to)
            .map_err(|_| Reject::new(Status::Stale, "topics_changed", ""))?;
        // An identical question keeps the better-settled of both accounts.
        for q in source.iter().filter(|q| !q.pending()) {
            if let Some((i, j)) = question(board, &q.question_id)
                && board.topics[i].questions[j].pending()
            {
                let kept = &mut board.topics[i].questions[j];
                kept.state = q.state;
                kept.known.clone_from(&q.known);
                kept.gaps.clone_from(&q.gaps);
                kept.answer.clone_from(&q.answer);
                kept.follow_up.clone_from(&q.follow_up);
                // Remember an adopted link separately from the destination's
                // pre-merge snapshot so Undo can recognise later revocation.
                if let Some(task) = &q.follow_up
                    && let Some(entry) = board.memory["merges"]
                        .as_array_mut()
                        .and_then(|rows| rows.last_mut())
                {
                    entry["adopted_follow_ups"][&q.question_id] = json!(task);
                }
            }
        }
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
            let old = std::mem::replace(&mut board.topics[at].title, title.clone());
            if let Some(entry) = board.memory["merges"]
                .as_array_mut()
                .and_then(|rows| rows.last_mut())
            {
                entry["previous_title"] = json!(old);
                entry["new_title"] = json!(title);
            }
        }
    }
    let questions = board.topics[at]
        .questions
        .iter()
        .map(|q| q.question_id.clone())
        .collect::<Vec<_>>();
    Ok(json!({"topic_id":to,"merged_topic_ids":from,"question_ids":questions}))
}

// combine() matches questions by intent. Distinct wording under one intent is
// two questions, and each keeps its own address.
fn separate_intents(board: &mut MeetingTopics, from: &str, to: &str) -> Result<(), Reject> {
    let target = board.topics[topic(board, to)?].questions.clone();
    let at = topic(board, from)?;
    let mut renamed = Vec::new();
    let source = &mut board.topics[at];
    for q in &mut source.questions {
        if target
            .iter()
            .any(|other| other.intent == q.intent && hint_key(&other.text) != hint_key(&q.text))
        {
            let intent = format!("{} · {}", q.intent, q.question_id);
            if source
                .fields
                .get("intent")
                .is_some_and(|id| *id == q.intent)
            {
                source.fields.insert("intent".into(), json!(intent));
            }
            renamed.push((std::mem::replace(&mut q.intent, intent.clone()), intent));
        }
    }
    for row in board
        .memory
        .get_mut("history")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter(|row| row["id"] == from)
    {
        if let Some((_, intent)) = renamed
            .iter()
            .find(|(old, _)| row["question_intent"] == *old)
        {
            row["question_intent"] = json!(intent);
        }
    }
    Ok(())
}
