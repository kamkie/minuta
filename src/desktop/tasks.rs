//! The Actions view projects the board, keeping personal tasks and manual marks local.
use super::view::{column, heading, row};
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case")]
pub(super) enum Outcome {
    Completed,
    TestedPassed,
    TestedUnknown,
    TestedFailed,
    Deferred,
}

impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Completed => tr("Completed", "Wykonano"),
            Self::TestedPassed => tr("Tested · Passed", "Test · Sukces"),
            Self::TestedUnknown => tr("Tested · Result unknown", "Test · Wynik nieznany"),
            Self::TestedFailed => tr("Tested · Failed", "Test · Niepowodzenie"),
            Self::Deferred => tr("Deferred", "Odłożono"),
        }
    }
}

struct Entry {
    id: String,
    text: String,
    topic: String,
    owner: String,
    deadline: String,
    turn: Option<u64>,
    outcome: Option<Outcome>,
}

fn outcome(board: &store::MeetingTopics, id: &str) -> Option<Outcome> {
    serde_json::from_value(board.memory["task_results"][id]["outcome"].clone()).ok()
}
fn entries(board: &store::MeetingTopics) -> Vec<Entry> {
    let mut tasks = Vec::new();
    for topic in &board.topics {
        for (i, h) in topic
            .related
            .iter()
            .enumerate()
            .filter(|(_, h)| h.kind == store::Kind::Action)
        {
            let id = task_id(topic, h, i);
            tasks.push(Entry {
                outcome: outcome(board, &id),
                id,
                text: h.text.clone(),
                topic: topic.title.clone(),
                owner: if h.owner == "Ja" || h.owner == "self" {
                    local_owner(board).into()
                } else {
                    h.owner.clone()
                },
                deadline: h.deadline.clone(),
                turn: Some(h.turn_id),
            });
        }
    }
    for task in board.memory["personal_tasks"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if let (Some(id), Some(text)) = (task["id"].as_str(), task["text"].as_str()) {
            tasks.push(Entry {
                id: id.to_owned(),
                text: text.to_owned(),
                topic: String::new(),
                owner: local_owner(board).into(),
                deadline: String::new(),
                turn: task["turn_id"].as_u64(),
                outcome: outcome(board, id),
            });
        }
    }
    tasks
}
pub(super) fn task_id(t: &store::Topic, h: &store::Highlight, i: usize) -> String {
    if let Some(id) = t
        .fields
        .get("task_origins")
        .and_then(|map| map[&h.entry_id].as_str())
    {
        return id.into();
    }
    let key = board::topic_key(t);
    if h.entry_id.is_empty() {
        format!("{key}/{}-{i}", h.turn_id)
    } else {
        format!("{key}/{}", h.entry_id)
    }
}
pub(super) fn local_owner(board: &store::MeetingTopics) -> &str {
    board.memory["self_name"]
        .as_str()
        .unwrap_or_else(|| crate::i18n::current().speaker("Ja"))
}
pub(super) fn informational(topic: &store::Topic) -> bool {
    conversation::open(topic)
        && topic.questions.is_empty()
        && topic.fields.get("manual") != Some(&Value::Bool(true))
        && !topic.related.is_empty()
        && topic
            .related
            .iter()
            .all(|h| h.kind == store::Kind::Observation)
        && topic
            .fields
            .get("gaps")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
}

pub(super) fn context(board: &store::MeetingTopics) -> Vec<Value> {
    board
        .topics
        .iter()
        .flat_map(|t| {
            t.related
                .iter()
                .enumerate()
                .filter(|(_, h)| h.kind == store::Kind::Action)
                .map(move |(i, h)| {
                    let id = task_id(t, h, i);
                    json!({"id":id,"text":h.text,"intent":h.intent,"outcome":outcome(board,&id)})
                })
        })
        .collect()
}

// Resolve only IDs present in the submitted board and attach the actual new evidence.
pub(super) fn apply(
    board: &mut store::MeetingTopics,
    before: &[store::Topic],
    turns: &[Value],
    data: &Value,
) {
    for change in data["action_results"].as_array().into_iter().flatten() {
        let (Some(id), Some(quote), Ok(status)) = (
            change["id"].as_str(),
            change["quote"].as_str().filter(|s| !s.trim().is_empty()),
            serde_json::from_value::<Outcome>(change["outcome"].clone()),
        ) else {
            continue;
        };
        if board.memory["task_results"][id]["manual"] == true {
            continue;
        }
        let Some(turn) = turns.iter().find(|t| {
            t["turn_id"].is_u64()
                && t["turn_id"] == change["turn_id"]
                && t["muted"] != true
                && t["text"].as_str().is_some_and(|s| s.contains(quote))
        }) else {
            continue;
        };
        let Some((topic, h)) = before.iter().find_map(|topic| {
            topic
                .related
                .iter()
                .enumerate()
                .find(|(i, h)| h.kind == store::Kind::Action && task_id(topic, h, *i) == id)
                .map(|(_, h)| (topic, h))
        }) else {
            continue;
        };
        if !board.topics.iter().any(|t| {
            board::topic_key(t) == board::topic_key(topic)
                && t.related.iter().any(|now| {
                    now.kind == store::Kind::Action
                        && now.entry_id == h.entry_id
                        && now.text == h.text
                        // Only an accepted answer completes a follow-up.
                        && now.follow_up.is_empty()
                })
        }) {
            continue;
        }
        board.memory["task_results"][id] =
            json!({"outcome":status,"turn_id":turn["turn_id"],"quote":quote});
        close_cues(board, id, &board::topic_key(topic), &h.intent);
    }
}

/// A linked action is completed exactly while its question has an answer. This
/// follows the board, so a withdrawal, merge, split or undo needs no bookkeeping.
/// Only an answer given after the action was recorded can be what it waited for.
/// Results set by the user or proven by other speech stay as they are.
pub(super) fn sync_follow_ups(board: &mut store::MeetingTopics) {
    use store::AnswerState::{Answered, Negative};
    let mut done = std::collections::BTreeMap::new();
    for topic in &board.topics {
        // Evidence positions stay current as captions are added or moved.
        let recorded = |h: &store::Highlight| {
            let rows = topic.fields.get("timeline").and_then(Value::as_array);
            let mut rows = rows
                .into_iter()
                .flatten()
                .filter(|r| r["turn_id"] == h.turn_id);
            let any = rows.clone().next();
            rows.find(|r| r["quote"] == h.quote).or(any)
        };
        for (i, h) in topic.related.iter().enumerate() {
            if h.kind == store::Kind::Action
                && !h.follow_up.is_empty()
                && let Some((at, n)) = agent_tools::question(board, &h.follow_up)
                && let q = &board.topics[at].questions[n]
                && matches!(q.state, Answered | Negative)
                && let Some(proof) = &q.answer
                && proof["superseded"] != true
                && recorded(h).is_some_and(|row| conversation::follows(proof, row))
            {
                let result = json!({"outcome":Outcome::Completed,"turn_id":proof["turn_id"],
                    "quote":proof["quote"],"question_id":h.follow_up});
                let cue = (board::topic_key(topic), h.intent.clone());
                done.insert(task_id(topic, h, i), (result, cue));
            }
        }
    }
    let stale = board.memory["task_results"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(id, row)| row["question_id"].is_string() && !done.contains_key(*id))
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    for id in stale {
        if let Some(results) = board.memory["task_results"].as_object_mut() {
            results.remove(&id);
        }
        reopen_cues(board, &id);
    }
    for (id, (result, (topic, intent))) in done {
        let old = &board.memory["task_results"][&id];
        if *old == result || !old.is_null() && !old["question_id"].is_string() {
            continue;
        }
        board.memory["task_results"][&id] = result;
        close_cues(board, &id, &topic, &intent);
    }
}

fn reopen_cues(board: &mut store::MeetingTopics, id: &str) {
    for row in board.memory["history"].as_array_mut().into_iter().flatten() {
        if row["closed_by_task"] == id && opportunities::stage(row) == Some(Stage::Addressed) {
            row["state"] = json!(Stage::Unaddressed);
            row["resolution"] = Value::Null;
            row["closed_by_task"] = Value::Null;
        }
    }
}

fn close_cues(board: &mut store::MeetingTopics, id: &str, topic: &str, intent: &str) {
    if intent.is_empty() {
        return;
    }
    let proof = board.memory["task_results"][id].clone();
    for row in board.memory["history"].as_array_mut().into_iter().flatten() {
        if row["id"] == topic
            && row["intent"] == intent
            && (opportunities::waiting(row) || opportunities::stage(row) == Some(Stage::Live))
        {
            row["state"] = json!(Stage::Addressed);
            row["closed_by_task"] = json!(id);
            if proof["manual"] != true {
                row["resolution"] = proof.clone();
            }
        }
    }
}

pub(super) fn toggle(board: &mut store::MeetingTopics, id: &str) -> bool {
    let Some(task) = entries(board).into_iter().find(|e| e.id == id) else {
        return false;
    };
    let done = task.outcome.is_none();
    board.memory["task_results"][id] =
        json!({"manual":true,"outcome":done.then_some(Outcome::Completed)});
    if !done {
        reopen_cues(board, id);
    } else if let Some((key, intent)) = board.topics.iter().find_map(|topic| {
        topic
            .related
            .iter()
            .enumerate()
            .find(|(i, h)| h.kind == store::Kind::Action && task_id(topic, h, *i) == id)
            .map(|(_, h)| (board::topic_key(topic), h.intent.clone()))
    }) {
        close_cues(board, id, &key, &intent);
    }
    true
}
pub(super) fn action_label(
    board: &store::MeetingTopics,
    topic: &store::Topic,
    h: &store::Highlight,
    i: usize,
) -> Option<&'static str> {
    outcome(board, &task_id(topic, h, i)).map(Outcome::label)
}

impl Desktop {
    pub(super) fn add_task(&mut self, text: String, turn: Option<u64>, cx: &App) -> Result<()> {
        let mut next = self.topics.clone();
        if !next.memory.is_object() {
            next.memory = json!({});
        }
        let list = &mut next.memory["personal_tasks"];
        if !list.is_array() {
            *list = json!([]);
        }
        let id = format!("personal-{}", chrono::Utc::now().timestamp_micros());
        list.as_array_mut()
            .unwrap()
            .push(json!({"id":id,"text":text,"turn_id":turn}));
        self.commit_topics(next, cx)?;
        self.session.topic_filter = 3;
        self.ui.show_topics();
        if !self.recording {
            self.session.tab = Tab::Topics;
        }
        self.ui.confirm(tr("Action added", "Dodano zadanie"));
        Ok(())
    }
    pub(super) fn toggle_task(&mut self, id: &str, cx: &App) -> Result<()> {
        let mut next = self.topics.clone();
        if !next.memory.is_object() {
            next.memory = json!({});
        }
        if !toggle(&mut next, id) {
            return Ok(());
        }
        self.commit_topics(next, cx)
    }
    pub(super) fn action_count(&self) -> usize {
        entries(&self.topics).len()
    }
    pub(super) fn action_list(&self, cx: &Context<Self>) -> Div {
        let mut list = column().gap_2();
        let items = entries(&self.topics);
        let c = cx.theme().colors;
        if items.is_empty() {
            return list.child(self.small(tr("No action items yet.", "Brak zadań.")));
        }
        for (stage, title) in [
            (0, tr("To do", "Do zrobienia")),
            (1, tr("Awaiting result", "Oczekuje na wynik")),
            (2, tr("Results", "Wyniki")),
        ] {
            let group = items
                .iter()
                .filter(|t| match t.outcome {
                    None => stage == 0,
                    Some(Outcome::TestedUnknown) => stage == 1,
                    Some(_) => stage == 2,
                })
                .collect::<Vec<_>>();
            if group.is_empty() {
                continue;
            }
            list = list.child(heading(title, c.primary));
            for item in group {
                let label = item
                    .outcome
                    .map_or(tr("Mark done", "Wykonano"), Outcome::label);
                let mut meta = vec![
                    item.owner.clone(),
                    item.deadline.clone(),
                    item.topic.clone(),
                ];
                if let Some(id) = item.turn
                    && let Some(line) = self
                        .turns
                        .iter()
                        .position(|t| t.turn_id == id)
                        .and_then(|i| self.lines.get(i))
                {
                    meta.push(actions::split_line(line).0.to_owned());
                }
                let color = match item.outcome {
                    Some(Outcome::TestedFailed) => c.danger,
                    Some(Outcome::Deferred | Outcome::TestedUnknown) => c.warning,
                    Some(_) => c.success,
                    None => c.primary,
                };
                list = list.child(
                    column()
                        .gap_1()
                        .pl_2()
                        .border_l_2()
                        .border_color(color)
                        .child(div().whitespace_normal().child(item.text.clone()))
                        .child(
                            self.small(
                                meta.into_iter()
                                    .filter(|s| !s.is_empty())
                                    .collect::<Vec<_>>()
                                    .join(" · "),
                            ),
                        )
                        .child(
                            row().child(
                                self.button(
                                    A::ToggleTask(item.id.clone()),
                                    if item.outcome.is_some() {
                                        format!("{label} · {}", tr("Reopen", "Otwórz ponownie"))
                                    } else {
                                        format!("☐ {label}")
                                    },
                                    cx,
                                )
                                .text_xs()
                                .text_color(color),
                            ),
                        ),
                );
            }
        }
        list
    }
}
