//! Pair the question with its follow-up while the deferral is being recorded.
//! The stable task ID follows the action through split, merge and Undo.
use super::*;
use crate::desktop::tasks;

const CANDIDATES: &str = "pending_deferral_actions";

// A pending action can only be paired before the topic's membership changes.
pub(in crate::desktop) fn clear_candidates(topic: &mut Topic) {
    topic.fields.remove(CANDIDATES);
}

fn cites(h: &Highlight, proof: &Value) -> bool {
    h.kind == Kind::Action && proof["turn_id"] == h.turn_id && proof["quote"] == h.quote
}

pub(in crate::desktop) fn forget(topic: &mut Topic, index: usize) {
    let action = &topic.related[index];
    if action.kind != Kind::Action {
        return;
    }
    let id = tasks::task_id(topic, action, index);
    for q in &mut topic.questions {
        if q.follow_up
            .as_ref()
            .is_some_and(|task| *task == id || action.folded_tasks.contains(task))
        {
            q.follow_up = None;
        }
    }
    if let Some(map) = topic
        .fields
        .get_mut(CANDIDATES)
        .and_then(Value::as_object_mut)
    {
        map.remove(&action.entry_id);
    }
}

pub(in crate::desktop) fn prune(topic: &mut Topic) {
    for n in 0..topic.questions.len() {
        if let Some(task) = &topic.questions[n].follow_up
            && !topic.related.iter().enumerate().any(|(i, h)| {
                h.kind == Kind::Action
                    && (tasks::task_id(topic, h, i) == *task || h.folded_tasks.contains(task))
            })
        {
            topic.questions[n].follow_up = None;
        }
    }
    if let Some(map) = topic
        .fields
        .get_mut(CANDIDATES)
        .and_then(Value::as_object_mut)
    {
        map.retain(|id, _| {
            topic
                .related
                .iter()
                .any(|h| h.kind == Kind::Action && h.entry_id == *id)
        });
        if map.is_empty() {
            clear_candidates(topic);
        }
    }
}

// A row split out of the merged topic stays in its new home on Undo.
// Retire this merge's alias there, leaving any earlier folds intact.
pub(in crate::desktop) fn release_split(topics: &mut [Topic], task: &str) {
    for topic in topics {
        let Some(i) = topic
            .related
            .iter()
            .position(|h| h.folded_tasks.iter().any(|id| id == task))
        else {
            continue;
        };
        let survivor = tasks::task_id(topic, &topic.related[i], i);
        topic.related[i].folded_tasks.retain(|id| id != task);
        let mut owners = topic.questions.iter_mut().filter(|q| {
            q.follow_up
                .as_deref()
                .is_some_and(|id| id == task || id == survivor)
        });
        if let Some(first) = owners.next() {
            if let Some(second) = owners.next() {
                // Two distinct commitments still share a single moved row.
                first.follow_up = None;
                second.follow_up = None;
                for q in owners {
                    q.follow_up = None;
                }
            } else {
                first.follow_up = Some(survivor);
            }
        }
    }
}

fn other_revision(topic: &Topic, turn_id: u64, quote: &str, owns: impl Fn(&str) -> bool) -> bool {
    topic
        .fields
        .get("timeline")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| row["turn_id"] == turn_id && row["quote"] == quote)
        .filter_map(|row| row["revisions"].as_array())
        .flatten()
        .any(|v| v["question_id"].as_str().is_some_and(|id| !owns(id)))
}

pub(in crate::desktop) fn record(topic: &mut Topic, proof: &Value, added: bool) {
    let mut actions = topic
        .related
        .iter()
        .enumerate()
        .filter(|(_, h)| cites(h, proof));
    let Some((index, action)) = actions.next() else {
        return;
    };
    // A later answer moves the deferral into history. Metadata edits still
    // belong to the same question and must not count it as a second owner.
    let task = tasks::task_id(topic, action, index);
    let linked = |q: &SpokenQuestion| {
        q.follow_up
            .as_ref()
            .is_some_and(|id| *id == task || action.folded_tasks.contains(id))
    };
    let mut questions =
        topic.questions.iter().enumerate().filter(|(_, q)| {
            linked(q) || q.answer.as_ref().is_some_and(|p| history::same(p, proof))
        });
    let owner = questions.next();
    // A folded row represents independent, already linked actions. Keep
    // those links suspended until Undo, without assigning another one.
    let folded = !action.folded_tasks.is_empty();
    let shared = actions.next().is_some()
        || if folded {
            owner.into_iter().chain(questions).any(|(_, q)| !linked(q))
                || other_revision(topic, action.turn_id, &action.quote, |id| {
                    topic
                        .questions
                        .iter()
                        .any(|q| q.question_id == id && linked(q))
                })
        } else {
            questions.next().is_some()
                || other_revision(topic, action.turn_id, &action.quote, |id| {
                    owner.is_some_and(|(_, q)| q.question_id == id)
                })
        };
    if shared {
        for i in 0..topic.related.len() {
            if cites(&topic.related[i], proof) {
                forget(topic, i);
            }
        }
        return;
    }
    if folded {
        return;
    }
    let Some((n, q)) = owner else {
        if added && topic.questions.iter().any(SpokenQuestion::pending) {
            let pending = topic
                .questions
                .iter()
                .filter(|q| q.pending())
                .map(|q| &q.intent)
                .collect::<Vec<_>>();
            topic.fields.entry(CANDIDATES).or_insert(json!({}))[&action.entry_id] = json!(pending);
        }
        return;
    };
    let paired = topic
        .fields
        .get_mut(CANDIDATES)
        .and_then(Value::as_object_mut)
        .and_then(|map| map.remove(&action.entry_id))
        .is_some_and(|list| {
            list.as_array()
                .is_some_and(|intents| intents.iter().any(|intent| *intent == q.intent))
        });
    if q.state == AnswerState::Deferred && (added || paired) {
        topic.questions[n].follow_up = Some(task);
    }
}

// The destination may be open or covered even though the moved follow-up
// is still shared. Settling one question cannot consume the other task.
pub(super) fn shared_target(topic: &Topic, change: &Value, text: &str, proof: &Value) -> bool {
    if !topic.related.iter().any(|h| !h.folded_tasks.is_empty()) {
        return false;
    }
    let Some(i) = crate::desktop::board::target(
        &topic.related,
        &field(change, "replaces_id", 64),
        &field(change, "replaces", 480),
        text,
    ) else {
        return false;
    };
    let h = &topic.related[i];
    !h.folded_tasks.is_empty()
        && topic.questions.iter().any(|q| {
            q.follow_up
                .as_ref()
                .is_some_and(|id| h.folded_tasks.contains(id) || *id == tasks::task_id(topic, h, i))
                && (change["kind"] != "action"
                    || matches!(q.state, AnswerState::Answered | AnswerState::Negative)
                        && q.answer.as_ref().is_some_and(|a| history::same(a, proof)))
        })
}

// Resolve both modern IDs and the older exact-text reference to one entry.
// Pass its ID to attach, so its duplicate-text fallback cannot target a sibling.
pub(super) fn replacement(topic: &Topic, change: &Value, proof: &Value) -> Option<String> {
    let id = field(change, "replaces_id", 64);
    let text = field(change, "replaces", 480);
    let mut targets = topic.related.iter().enumerate().filter(|(_, h)| {
        if !id.is_empty() {
            h.entry_id == id
        } else {
            !text.is_empty() && h.text == text
        }
    });
    let (index, action) = targets.next()?;
    if targets.next().is_some()
        || action.kind != Kind::Action
        || !action.folded_tasks.is_empty()
        || action.entry_id.is_empty()
        || topic.related.iter().any(|h| {
            h.kind == Kind::Action
                && h.entry_id != action.entry_id
                && h.turn_id == action.turn_id
                && h.quote == action.quote
        })
    {
        return None;
    }
    let task = tasks::task_id(topic, action, index);
    let owner = topic.questions.iter().find(|q| {
        matches!(q.state, AnswerState::Answered | AnswerState::Negative)
            && change["intent"]
                .as_str()
                .is_none_or(|intent| intent.is_empty() || q.intent == intent)
            && q.answer.as_ref().is_some_and(|a| history::same(a, proof))
            && q.follow_up.as_ref() == Some(&task)
    })?;
    if topic
        .questions
        .iter()
        .any(|q| q.answer.as_ref().is_some_and(|p| cites(action, p)))
        || other_revision(topic, action.turn_id, &action.quote, |id| {
            id == owner.question_id
        })
    {
        return None;
    }
    Some(action.entry_id.clone())
}
