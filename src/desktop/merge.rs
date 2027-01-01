//! Topic consolidation keeps the destination ID. The journal lives in topics.json
//! so private questions can follow their original IDs across merge and undo.
use super::{
    board::topic_key,
    store::{MeetingTopics, Topic},
    view::{column, row},
    *,
};
pub(super) mod history;

pub(super) fn canonical<'a>(board: &'a MeetingTopics, id: &'a str) -> &'a str {
    destination(&board.memory, id)
}
pub(super) fn destination<'a>(memory: &'a Value, mut id: &'a str) -> &'a str {
    for entry in memory["merges"].as_array().into_iter().flatten() {
        if entry["from"] == id
            && let Some(to) = entry["to"].as_str()
        {
            id = to;
        }
    }
    id
}
/// Record entries that a split moved out of a merge's destination. Undo leaves
/// them in the new topic instead of restoring a second copy.
pub(super) fn moved_out(memory: &mut Value, topic: &str, facts: &[String], questions: &[Value]) {
    for entry in memory
        .get_mut("merges")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter(|e| e["to"] == topic)
    {
        let journaled = |id: &str| {
            entry["facts"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|row| row[1] == id)
        };
        let gone = facts
            .iter()
            .filter(|id| journaled(id))
            .cloned()
            .collect::<Vec<_>>();
        let gone = gone.iter().map(|id| json!(id)).collect::<Vec<_>>();
        for (key, ids) in [(MOVED_FACTS, &gone[..]), (MOVED_QUESTIONS, questions)] {
            if ids.is_empty() {
                continue;
            }
            if !entry[key].is_array() {
                entry[key] = json!([]);
            }
            let list = entry[key].as_array_mut().unwrap();
            list.extend_from_slice(ids);
        }
    }
}
const MOVED_FACTS: &str = "moved_facts";
const MOVED_QUESTIONS: &str = "moved_questions";
/// Identity of a moved question. One merged before IDs existed has only text.
pub(super) fn asked(q: &store::SpokenQuestion) -> Value {
    json!([q.question_id, q.text])
}
fn listed(list: &Value, id: &str) -> bool {
    !id.is_empty() && list.as_array().into_iter().flatten().any(|v| v == id)
}

fn journal(board: &MeetingTopics) -> &[Value] {
    board.memory["merges"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}
pub(super) fn reserved(memory: &Value, id: &str) -> bool {
    memory["merges"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|e| e["from"] == id || e["to"] == id)
}
pub(super) fn alias(memory: &Value, title: &str) -> Option<String> {
    let mut id = None;
    for entry in memory["merges"].as_array().into_iter().flatten() {
        if hint_key(entry["source"]["title"].as_str()?) == title
            || entry["previous_title"]
                .as_str()
                .is_some_and(|s| hint_key(s) == title)
            || id.is_some_and(|s: &str| entry["from"] == s)
        {
            id = entry["to"].as_str();
        }
    }
    id.map(str::to_owned)
}

fn index(board: &MeetingTopics, id: &str) -> Option<usize> {
    board.topics.iter().position(|t| topic_key(t) == id)
}
fn unavailable() -> String {
    tr(
        "These topics changed. Choose again.",
        "Tematy zmieniły się. Wybierz ponownie.",
    )
    .into()
}

pub(super) fn suggest(state: &mut MeetingTopics, before: &[Topic], data: &Value) {
    for pair in data["merge_topics"].as_array().into_iter().flatten() {
        let (Some(a), Some(b)) = (pair["from"].as_str(), pair["to"].as_str()) else {
            continue;
        };
        if a != b
            && [a, b]
                .iter()
                .all(|id| index(state, id).is_some() && before.iter().any(|t| topic_key(t) == **id))
            && !state.memory["declined_merges"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|v| v == &json!([a, b]))
        {
            state.memory["merge_offer"] = json!([a, b]);
            break;
        }
    }
}

pub(super) fn mirrors(h: &store::Highlight, q: &store::SpokenQuestion) -> bool {
    h.kind == store::Kind::Question
        && q.text == h.text
        && q.sources
            .iter()
            .any(|s| s["turn_id"] == h.turn_id && s["quote"] == h.quote)
}

fn next_entry(topic: &Topic, turn: u64, counter: &mut u64) -> String {
    loop {
        let key = format!("e{turn}-{counter}");
        *counter += 1;
        if !topic.related.iter().any(|v| v.entry_id == key) {
            return key;
        }
    }
}

// A folded question can have a complete, independent asking turn in the
// source snapshot. Borrow it only while its destination has lost support.
pub(super) fn folded_sources(
    memory: &mut Value,
    q: &store::SpokenQuestion,
    mut valid: impl FnMut(&mut Value) -> bool,
) -> Option<Vec<Value>> {
    let merges = memory.get_mut("merges")?.as_array_mut()?;
    merges.iter_mut().rev().find_map(|entry| {
        let pair = entry["folded_questions"]
            .as_array()?
            .iter()
            .find(|pair| pair[1]["question_id"] == q.question_id)?;
        let key = entry["facts"]
            .as_array()?
            .iter()
            .find(|key| key[4] == pair[0])?;
        if listed(&entry[MOVED_FACTS], key[1].as_str()?) {
            return None;
        }
        let original = entry["source"]["questions"]
            .as_array()?
            .iter()
            .find(|v| v["question_id"] == pair[0] && v["text"] == q.text)?;
        let mut sources = original["sources"].as_array()?.clone();
        if sources.is_empty() || !sources.iter_mut().all(&mut valid) {
            return None;
        }
        entry["borrowed"][&q.question_id] = pair[0].clone();
        Some(sources)
    })
}

pub(super) fn combine(board: &mut MeetingTopics, from: &str, to: &str) -> Result<()> {
    let pos = index(board, from)
        .filter(|_| from != to && index(board, to).is_some())
        .ok_or_else(unavailable)?;
    let source = board.topics.remove(pos);
    let at = index(board, to).ok_or_else(unavailable)?;
    let dest = &mut board.topics[at];
    conversation::deferral::clear_candidates(dest);
    let answer_fields = history::answer_fields(dest);
    let mut folded_questions = Vec::new();
    let mut paired = BTreeMap::new();
    let mut facts = Vec::new();
    let mut questions = Vec::new();
    let mut aliases = Vec::new();
    let mut adopted = Vec::new();
    let mut evidence = Vec::new();
    let mut shared = Vec::new();
    let mut folded = Vec::new();
    let mut asking_turns = Vec::new();
    let mut renamed = BTreeMap::new();
    let mut counter = dest
        .fields
        .get("next_entry")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    // Each original destination action can absorb one source action. Rows
    // copied during this merge must come back as separate entries on Undo.
    let mut available = vec![true; dest.related.len()];
    for (i, h) in source.related.iter().enumerate() {
        // Questions can fold across turns. Keep one board entry and journal
        // both its destination ID and the original question that owned it.
        if let Some(q) = source.questions.iter().find(|q| mirrors(h, q))
            && let Some(peer) = dest.questions.iter().find(|peer| peer.text == q.text)
            && let Some(other) = dest.related.iter().find(|other| mirrors(other, peer))
            && h.turn_id != other.turn_id
            && !other.entry_id.is_empty()
            && !q.question_id.is_empty()
        {
            renamed.insert(h.entry_id.clone(), other.entry_id.clone());
            facts.push(json!([i, other.entry_id, true, other, q.question_id]));
            folded.push(other.entry_id.clone());
            asking_turns.push((h, other.entry_id.clone()));
            continue;
        }
        if let Some((index, other)) = dest.related.iter().enumerate().find(|(index, other)| {
            other.turn_id == h.turn_id
                && other.kind == h.kind
                && other.text == h.text
                && (h.kind != store::Kind::Action || available.get(*index) == Some(&true))
        }) {
            renamed.insert(h.entry_id.clone(), other.entry_id.clone());
            if !other.entry_id.is_empty() {
                // This copy belongs to the destination too. Undo must leave
                // it there and return any later corrections to both topics.
                facts.push(json!([i, other.entry_id, true, other]));
                folded.push(other.entry_id.clone());
            }
            // Keep each question's original task ID. The shared row can
            // sustain both links, but neither owner may replace it alone.
            if h.kind == store::Kind::Action {
                available[index] = false;
                let owners = &mut dest.related[index].folded_tasks;
                owners.push(tasks::task_id(&source, h, i));
                owners.extend_from_slice(&h.folded_tasks);
            }
            continue;
        }
        let mut copy = h.clone();
        copy.entry_id = next_entry(dest, h.turn_id, &mut counter);
        if copy.kind == store::Kind::Action {
            dest.fields.entry("task_origins").or_insert(json!({}))[&copy.entry_id] =
                json!(tasks::task_id(&source, h, i));
        }
        renamed.insert(h.entry_id.clone(), copy.entry_id.clone());
        facts.push(json!([i, copy.entry_id]));
        dest.related.push(copy);
    }
    dest.fields.insert("next_entry".into(), json!(counter));
    for q in &source.questions {
        if let Some(same) = dest
            .questions
            .iter_mut()
            .find(|v| (!q.intent.is_empty() && q.intent == v.intent) || v.text == q.text)
        {
            // The folded question stays reachable by its own ID.
            if same.question_id.is_empty() {
                same.question_id.clone_from(&q.question_id);
                adopted.push(q.question_id.clone());
            } else if !q.question_id.is_empty() && q.question_id != same.question_id {
                aliases.push((q.question_id.clone(), same.question_id.clone()));
            }
            if !q.question_id.is_empty() {
                paired.insert(q.question_id.clone(), same.question_id.clone());
                folded_questions.push(json!([q.question_id, same]));
            }
            continue;
        }
        questions.push(json!(q));
        dest.questions.push(q.clone());
    }
    let timeline = dest
        .fields
        .entry("timeline")
        .or_insert(json!([]))
        .as_array_mut()
        .ok_or_else(unavailable)?;
    let prior = history::prior_versions(timeline, &folded, &paired);
    for item in source
        .fields
        .get("timeline")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .chain(source.fields.get("evidence"))
        .chain(source.fields.get("asked"))
        .chain(source.fields.get("question"))
    {
        if !item.is_object() {
            continue;
        }
        let mut item = item.clone();
        for revision in item
            .get_mut("revisions")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(old) = revision["entry_id"].as_str() {
                revision["entry_id"] = json!(renamed.get(old));
            }
            if let Some(id) = revision["question_id"]
                .as_str()
                .and_then(|id| paired.get(id))
            {
                revision["question_id"] = json!(id);
            }
        }
        for (h, id) in &asking_turns {
            if item["turn_id"] == h.turn_id && item["quote"] == h.quote {
                history::append(&mut item, &json!({"revisions":[{"entry_id":id}]}));
            }
        }
        if let Some(row) = timeline.iter_mut().find(|r| history::same(r, &item)) {
            let added = history::append(row, &item);
            if !evidence.iter().any(|e| history::same(e, &item)) {
                shared.push(
                    json!({"turn_id":item["turn_id"],"index":item["index"],"quote":item["quote"],"revisions":added}),
                );
            }
        } else {
            timeline.push(item.clone());
            evidence.push(item);
        }
    }
    timeline.sort_by_key(|v| v["index"].as_u64());
    let old_status = json!(dest.status);
    let old_progress = dest.fields.get("progress").cloned();
    conversation::sync_questions(dest);
    let reopened = json!(dest.status) != old_status;
    if !board.memory.is_object() {
        board.memory = json!({});
    }
    for (id, target) in aliases {
        board.memory["question_aliases"][id] = json!(target);
    }
    // Only close a typed action when the last two distinct destinations
    // of that suggestion are being joined. Other hints stay independent.
    let mut completed = vec![];
    for (i, h) in opportunities::history(board).iter().enumerate() {
        if h["operation"] != "merge_topics"
            || !matches!(
                opportunities::stage(h),
                Some(Stage::Live | Stage::Pending | Stage::Unaddressed)
            )
        {
            continue;
        }
        let targets = h["targets"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| canonical(board, v.as_str().unwrap_or_default()))
            .collect::<std::collections::BTreeSet<_>>();
        if targets.len() == 2 && targets.contains(from) && targets.contains(to) {
            completed.push(json!({"index":i,"state":h["state"]}));
        }
    }
    for item in &mut completed {
        let target = board.memory["history"][item["index"].as_u64().unwrap() as usize].clone();
        if let Some(pins) = board.memory.get_mut("pins").and_then(Value::as_array_mut)
            && let Some(i) = pins
                .iter()
                .position(|p| p["text"] == target["text"] && p["id"] == target["id"])
        {
            item["pin"] = pins.remove(i);
        }
        let row = &mut board.memory["history"][item["index"].as_u64().unwrap() as usize];
        row["state"] = json!(Stage::Addressed);
        row["completed_merge"] = json!(true);
    }
    let mut linked = Vec::new();
    let mut moved_pins = Vec::new();
    for (i, h) in board
        .memory
        .get_mut("history")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .enumerate()
    {
        if h["id"] == from {
            h["id"] = json!(to);
            linked.push(i);
        }
    }
    for p in board
        .memory
        .get_mut("pins")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if p["id"] == from {
            moved_pins.push(p["text"].clone());
            p["id"] = json!(to);
        }
    }
    if !board.memory["merges"].is_array() {
        board.memory["merges"] = json!([]);
    }
    board.memory["merges"].as_array_mut().unwrap().push(json!({
        "answer_fields":answer_fields,"folded_questions":folded_questions,"adopted_follow_ups":{},
        "from":from,"to":to,"source":source,"pos":pos,"facts":facts,"questions":questions,"shared":shared,"prior":prior,
        "evidence":evidence,"linked":linked,"completed":completed,"pins":moved_pins,"adopted":adopted,"reopened":reopened,"status":old_status,"progress":old_progress
    }));
    board.memory["merge_offer"] = Value::Null;
    Ok(())
}

fn return_question_entry(
    memory: &mut Value,
    source: &mut Topic,
    dest: &Topic,
    entry: &Value,
    i: usize,
    current: &store::SpokenQuestion,
) {
    let old = &source.questions[i];
    let old_entry = entry["facts"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|key| key[4] == old.question_id)
        .and_then(|key| key[0].as_u64())
        .and_then(|index| source.related.get(index as usize))
        // Older journals kept the two entries separate.
        .or_else(|| source.related.iter().find(|h| mirrors(h, old)));
    if let Some(previous) = old_entry
        && let Some(h) = dest.related.iter().find(|h| mirrors(h, current))
        && let Some(proof) = current.sources.iter().find(|s| s["turn_id"] == h.turn_id)
    {
        let mut copy = h.clone();
        copy.entry_id.clone_from(&previous.entry_id);
        source.fields.remove("summary");
        super::board::attach(memory, source, copy, proof.clone());
    }
}

// A split moves the shared row out of the destination. Undo must separate
// the two tasks in its new home, even if only one question moved with it.
fn unmerge_split_action(
    topics: &mut [Topic],
    task: String,
    original: &store::Highlight,
    snapshot: &Value,
) {
    for topic in topics {
        let Some(row) = topic
            .related
            .iter_mut()
            .find(|h| h.folded_tasks.contains(&task))
        else {
            continue;
        };
        let mut copy = history::folded_fact(original, row, snapshot);
        row.folded_tasks
            .retain(|id| *id != task && !original.folded_tasks.contains(id));
        let mut counter = topic
            .fields
            .get("next_entry")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        copy.entry_id = next_entry(topic, copy.turn_id, &mut counter);
        topic.fields.insert("next_entry".into(), json!(counter));
        topic.fields.entry("task_origins").or_insert(json!({}))[&copy.entry_id] = json!(task);
        topic.related.push(copy);
        break;
    }
}

// A folded question can hide a source link. Each journal keeps either a
// verified quote chain or a permanent revocation (false) for that link.
pub(super) fn revise_action(
    memory: &mut Value,
    topic: &Topic,
    index: usize,
    reanchor_from: Option<&str>,
) {
    let action = &topic.related[index];
    let id = tasks::task_id(topic, action, index);
    for entry in memory
        .get_mut("merges")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        for task in std::iter::once(&id).chain(&action.folded_tasks) {
            if !entry["source"]["questions"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|q| q["follow_up"] == *task)
            {
                continue;
            }
            let Some(old) = reanchor_from else {
                entry["reanchors"][task] = json!(false);
                continue;
            };
            let prior = &entry["reanchors"][task];
            if prior == false {
                continue;
            }
            let start = if prior[1] == old {
                prior[0].as_str().unwrap_or(old)
            } else {
                old
            };
            entry["reanchors"][task] = json!([start, action.quote]);
        }
    }
}

pub(super) fn undo(board: &mut MeetingTopics) -> Result<()> {
    let entry = board
        .memory
        .get_mut("merges")
        .and_then(Value::as_array_mut)
        .and_then(Vec::pop)
        .ok_or_else(unavailable)?;
    let mut source: Topic =
        serde_json::from_value(entry["source"].clone()).map_err(|e| e.to_string())?;
    let from = topic_key(&source);
    let at = index(board, entry["to"].as_str().ok_or_else(unavailable)?).ok_or_else(unavailable)?;
    if index(board, &from).is_some() {
        return Err(unavailable());
    }
    let dest = &mut board.topics[at];
    conversation::deferral::clear_candidates(dest);
    if entry["new_title"] == dest.title
        && let Some(previous) = entry["previous_title"].as_str()
    {
        dest.title = previous.to_owned();
    }
    let mut gone = Vec::new();
    let mut returned = BTreeMap::new();
    let mut folded_tasks = BTreeMap::new();
    let mut changed_tasks = std::collections::BTreeSet::new();
    let mut split_tasks = Vec::new();
    for key in entry["facts"].as_array().into_iter().flatten() {
        if listed(&entry[MOVED_FACTS], key[1].as_str().unwrap_or_default()) {
            if key[2] == true
                && let Some(n) = key[0].as_u64().map(|n| n as usize)
                && let Some(h) = source.related.get(n)
                && h.kind == store::Kind::Action
            {
                split_tasks.push((tasks::task_id(&source, h, n), h.clone(), &key[3]));
            }
            gone.extend(key[0].as_u64().map(|n| n as usize));
        } else if key[4].is_string() {
            // This entry has its own asking turn even if the destination
            // lost its caption. Return later revisions with the question.
            continue;
        } else if let Some(i) = dest.related.iter().position(|h| key[1] == h.entry_id) {
            let mut fact = if key[2] == true {
                let Some(original) = key[0].as_u64().and_then(|n| source.related.get(n as usize))
                else {
                    continue;
                };
                let row = &dest.related[i];
                // Remember which IDs were aliases before restoring each side's
                // row. A combined answer can have either side's task ID.
                if row.kind == store::Kind::Action {
                    folded_tasks.insert(tasks::task_id(dest, row, i), row.entry_id.clone());
                    for task in &row.folded_tasks {
                        folded_tasks.insert(task.clone(), row.entry_id.clone());
                    }
                }
                let fact = history::folded_fact(original, row, &key[3]);
                dest.related[i].folded_tasks =
                    serde_json::from_value(key[3]["folded_tasks"].clone()).unwrap_or_default();
                fact
            } else {
                let fact = dest.related.remove(i);
                if let Some(map) = dest
                    .fields
                    .get_mut("task_origins")
                    .and_then(Value::as_object_mut)
                {
                    map.remove(&fact.entry_id);
                }
                fact
            };
            if let Some(n) = key[0].as_u64().map(|n| n as usize)
                && let Some(original) = source.related.get(n)
            {
                let task = tasks::task_id(&source, original, n);
                let changed = fact.text != original.text
                    || fact.turn_id != original.turn_id
                    || fact.kind != original.kind;
                let revised = |id: &String| {
                    let reanchor = &entry["reanchors"][id];
                    changed
                        || fact.quote != original.quote
                            && !(reanchor[0] == original.quote && reanchor[1] == fact.quote)
                };
                if original.kind == store::Kind::Action {
                    changed_tasks.extend(
                        std::iter::once(&task)
                            .chain(&original.folded_tasks)
                            .filter(|id| revised(id))
                            .cloned(),
                    );
                }
                if revised(&task) {
                    source.fields.remove("summary");
                }
                returned.insert(fact.entry_id.clone(), original.entry_id.clone());
                fact.entry_id.clone_from(&original.entry_id);
                source.related[n] = fact;
            }
        } else {
            gone.extend(key[0].as_u64().map(|n| n as usize));
        }
    }
    let mut dest_owner = history::card_owner(dest);
    let mut questions = BTreeMap::new();
    for q in entry["questions"].as_array().into_iter().flatten() {
        if let Some(pos) = dest.questions.iter().position(|v| {
            if let Some(id) = q["question_id"].as_str().filter(|id| !id.is_empty()) {
                v.question_id == id
            } else if v.intent.is_empty() {
                q["text"] == v.text
            } else {
                q["intent"] == v.intent
            }
        }) {
            let current = dest.questions.remove(pos);
            if let Some(i) = source.questions.iter().position(|v| json!(v) == *q) {
                questions.insert(current.question_id.clone(), current.question_id.clone());
                history::return_question(&mut source, i, current);
            }
        }
    }
    // A folded answer remains on the destination. Copy subsequent changes
    // back to the original question, preserving its own identity and sources.
    for pair in entry["folded_questions"].as_array().into_iter().flatten() {
        let Some(i) = source
            .questions
            .iter()
            .position(|q| pair[0] == q.question_id)
        else {
            continue;
        };
        let Some(current) = dest
            .questions
            .iter()
            .find(|q| pair[1]["question_id"] == q.question_id)
        else {
            continue;
        };
        let Ok(mut before) = serde_json::from_value::<store::SpokenQuestion>(pair[1].clone())
        else {
            continue;
        };
        let borrowed = entry["borrowed"][&current.question_id] == pair[0];
        if borrowed {
            before.sources.clone_from(&source.questions[i].sources);
        }
        // A new citation for the same answer only confirms the destination's
        // account. A changed answer applies through either alias.
        let mut withdrawn = current.withdrawal_rev != before.withdrawal_rev
            || current.withdrawal_rev.is_none()
                && history::legacy_withdrawal(dest, &entry, &current.question_id);
        // A combined question can carry only one of the original links.
        // A missing destination link only revokes the task it used to own.
        if let Some(task) = source.questions[i].follow_up.as_ref() {
            let same_task = |id: &String| {
                id == task
                    || folded_tasks
                        .get(task)
                        .is_some_and(|row| folded_tasks.get(id) == Some(row))
            };
            // Older Agent joins adopted a settled source into a pending
            // destination without recording it. Desktop merges instead
            // recorded untracked hints and left the destination alone.
            let legacy_adoption = entry["adopted_follow_ups"].is_null()
                && entry["unrecorded"].is_null()
                && before.pending()
                && !source.questions[i].pending()
                && !current.pending();
            let was_linked = before.follow_up.as_ref().is_some_and(same_task)
                || entry["adopted_follow_ups"][&source.questions[i].question_id] == *task
                || legacy_adoption;
            let still_linked = current.follow_up.as_ref().is_some_and(same_task);
            if withdrawn
                || entry["reanchors"][task] == false
                || !still_linked && (was_linked || changed_tasks.contains(task))
            {
                source.questions[i].follow_up = None;
            }
        }
        let mut original = source.questions[i].clone();
        let mut reasked = before.text != current.text;
        if reasked {
            original.text.clone_from(&current.text);
        }
        let mut reanchors = Vec::new();
        for proof in &current.sources {
            // A corrected quote replaces the shared source at its own turn.
            // An independent quote travels only with a new question wording.
            let same_turn =
                |s: &Value| proof["turn_id"].is_u64() && proof["turn_id"] == s["turn_id"];
            if let Some(prior) = before.sources.iter().find(|s| same_turn(s)) {
                if history::same(prior, proof) {
                    continue;
                }
                if let Some(s) = original
                    .sources
                    .iter_mut()
                    .find(|s| history::same(s, prior))
                {
                    s.clone_from(proof);
                    reanchors.push((prior, proof));
                } else if before.text != current.text && !original.sources.iter().any(same_turn) {
                    original.sources.push(proof.clone());
                }
            } else if !original
                .sources
                .iter()
                .chain(&before.sources)
                .any(|s| same_turn(s) || history::same(s, proof))
            {
                // Manual merges can leave an answer only in the snapshot.
                // Apply the same chronology as a live re-ask, never a reanchor.
                if current.answer.is_none()
                    && let Some(answer) = &original.answer
                    && let (Some(asked), Some(answered)) =
                        (proof["index"].as_u64(), answer["index"].as_u64())
                    && asked > answered
                {
                    withdrawn = true;
                }
                original.sources.push(proof.clone());
                reasked = true;
            }
        }
        // Open questions can gain partial information without an answer citation.
        // Losing a citation alone cannot erase an independent answer.
        let changed = withdrawn
            || !history::same_content(&before, current)
                && (current.answer.is_some() || original.answer.is_none());
        if !borrowed && !changed && !reasked && reanchors.is_empty() {
            continue;
        }
        if reasked {
            return_question_entry(&mut board.memory, &mut source, dest, &entry, i, current);
        }
        questions.insert(current.question_id.clone(), original.question_id.clone());
        if changed {
            if withdrawn {
                // This copy may itself be the destination of an older merge.
                original.withdraw();
            }
            original.state = current.state;
            original.known.clone_from(&current.known);
            original.answer.clone_from(&current.answer);
            original.gaps.clone_from(&current.gaps);
        }
        history::return_question(&mut source, i, original);
        for (prior, proof) in reanchors {
            if let (Some(old), Some(new)) = (prior["quote"].as_str(), proof["quote"].as_str()) {
                // A folded entry may still point at an earlier shared turn.
                // Update it before checking who still cites the old quote.
                for h in &mut source.related {
                    if h.kind == store::Kind::Question
                        && h.text == source.questions[i].text
                        && prior["turn_id"] == h.turn_id
                        && h.quote == old
                    {
                        h.quote = new.into();
                        source.fields.remove("summary");
                    }
                }
                conversation::revise_source(&mut source, proof, old, Some(new), false);
            }
        }
        if borrowed {
            // Only later asks belong to the destination after Undo.
            let id = &before.question_id;
            dest.questions.retain_mut(|q| {
                if q.question_id != *id {
                    return true;
                }
                q.sources.retain(|s| {
                    !before
                        .sources
                        .iter()
                        .any(|old| old["turn_id"] == s["turn_id"])
                });
                if !q.sources.is_empty() {
                    return true;
                }
                if dest_owner.as_ref().is_some_and(|owner| owner[0] == *id) {
                    dest_owner = Some(asked(&source.questions[i]));
                }
                dest.related.retain(|h| !mirrors(h, &source.questions[i]));
                false
            });
        }
    }
    // An unnumbered question lent the source's ID gets its own one later.
    for q in &mut dest.questions {
        if listed(&entry["adopted"], &q.question_id) {
            q.question_id.clear();
        }
    }
    let left = |q: &store::SpokenQuestion| {
        let folded = entry["folded_questions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|pair| pair[0] == q.question_id)
            .and_then(|pair| pair[1]["question_id"].as_str());
        entry[MOVED_QUESTIONS]
            .as_array()
            .into_iter()
            .flatten()
            .any(|row| {
                if q.question_id.is_empty() {
                    row[1] == q.text
                } else {
                    row[0] == q.question_id || folded.is_some_and(|id| row[0] == id)
                }
            })
    };
    let source_owner = history::card_owner(&source);
    let (elsewhere, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut source.questions)
        .into_iter()
        .partition(left);
    source.questions = rest;
    let mut facts = Vec::new();
    let mut kept = Vec::new();
    for (i, h) in std::mem::take(&mut source.related).into_iter().enumerate() {
        if gone.contains(&i) {
            facts.push(h);
        } else {
            kept.push(h);
        }
    }
    source.related = kept;
    if !gone.is_empty() || !elsewhere.is_empty() {
        conversation::sync_questions(&mut source);
        history::discard(&mut source, &facts, &elsewhere, source_owner);
    }
    let elsewhere = elsewhere.iter().map(asked).collect::<Vec<_>>();
    history::restore(&mut source, dest, &entry, dest_owner, &returned, &questions);
    conversation::deferral::prune(&mut source);
    conversation::deferral::prune(dest);
    if entry["reopened"] == true
        && dest.fields.get("manual") != Some(&Value::Bool(true))
        && conversation::open(dest)
    {
        dest.status = serde_json::from_value(entry["status"].clone()).map_err(|e| e.to_string())?;
        if entry["progress"].is_null() {
            dest.fields.remove("progress");
        } else {
            dest.fields
                .insert("progress".into(), entry["progress"].clone());
        }
    }
    conversation::sync_questions(dest);
    let pos = entry["pos"].as_u64().unwrap_or_default() as usize;
    board.topics.insert(pos.min(board.topics.len()), source);
    for (task, original, snapshot) in split_tasks {
        unmerge_split_action(&mut board.topics, task, &original, snapshot);
    }
    // An older merge into this topic refers to the same entries by its IDs.
    let ids = facts.into_iter().map(|h| h.entry_id).collect::<Vec<_>>();
    moved_out(&mut board.memory, &from, &ids, &elsewhere);
    for prior in entry["completed"].as_array().into_iter().flatten() {
        if let Some(i) = prior["index"].as_u64()
            && let Some(h) = board.memory["history"].get_mut(i as usize)
            && h["completed_merge"] == true
            && opportunities::stage(h) == Some(Stage::Addressed)
        {
            h["state"] = prior["state"].clone();
            h.as_object_mut().unwrap().remove("completed_merge");
            if prior["pin"].is_object() {
                if !board.memory["pins"].is_array() {
                    board.memory["pins"] = json!([]);
                }
                board.memory["pins"]
                    .as_array_mut()
                    .unwrap()
                    .push(prior["pin"].clone());
            }
        }
    }
    let mut pinned = entry["pins"].as_array().cloned().unwrap_or_default();
    for n in entry["linked"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
    {
        if let Some(h) = board.memory["history"].get_mut(n as usize)
            && h["id"] == entry["to"]
        {
            h["id"] = json!(from);
            pinned.push(h["text"].clone());
        }
    }
    for p in board
        .memory
        .get_mut("pins")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if p["id"] == entry["to"] && pinned.contains(&p["text"]) {
            p["id"] = json!(from);
        }
    }
    Ok(())
}
impl Desktop {
    pub(super) fn merge_dialog(&self, cx: &Context<Self>) -> Div {
        let (from, to) = &self.session.merge_pair;
        let mut d = column().gap_2();
        let topic = |id: &str| index(&self.topics, id).map(|i| &self.topics.topics[i]);
        let source = topic(from);
        if let Some(t) = source {
            d = d
                .child(self.small(tr("Move this topic", "Przenieś temat")))
                .child(t.title.clone());
        }
        if let (Some(a), Some(b)) = (source, topic(to))
            && from != to
        {
            let count = |t: &Topic| {
                t.fields
                    .get("timeline")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len)
            };
            d=d.child(self.small(tr("Combined title","Połączony tytuł")))
              .child(div().font_weight(FontWeight::BOLD).child(format!("{} + {}",b.title,a.title)))
              .child(self.small(format!("{} · {} + {}",tr("History","Historia"),count(b),count(a))))
              .child(tr("Notes, questions, tasks and hint history will follow the destination. You can undo this merge.","Notatki, pytania, zadania i historia podpowiedzi trafią do tematu docelowego. Możesz cofnąć połączenie."))
              .child(row().flex_wrap().gap_1()
                .child(self.button(A::Merge(from.clone(),String::new()),tr("Change destination","Zmień cel"),cx))
                .child(self.button(A::ApplyMerge,tr("Merge","Połącz"),cx).primary()));
        } else {
            d = d.child(self.small(if source.is_some() {
                tr("Choose the topic to keep", "Wybierz temat do zachowania")
            } else {
                tr("Choose the topic to move", "Wybierz temat do przeniesienia")
            }));
            for t in &self.topics.topics {
                let key = topic_key(t);
                if key == *from {
                    continue;
                }
                let action = if source.is_some() {
                    A::Merge(from.clone(), key)
                } else {
                    A::Merge(key, String::new())
                };
                d = d.child(
                    self.control(action, t.title.clone(), false, true, cx)
                        .w_full()
                        .justify_start()
                        .child(div().flex_1().truncate().child(t.title.clone())),
                );
            }
        }
        d.child(self.button(A::Close, t("Cancel"), cx))
    }
    pub(super) fn merge_tools(&self, chat: bool, cx: &Context<Self>) -> Div {
        let mut d = column().flex_shrink_0().gap_1();
        if let Some(last) = journal(&self.topics).last()
            && last["to"]
                .as_str()
                .is_some_and(|id| index(&self.topics, id).is_some())
        {
            d = d.child(
                row()
                    .gap_1()
                    .child(
                        self.button(A::UndoMerge, tr("Undo merge", "Cofnij połączenie"), cx)
                            .text_xs(),
                    )
                    .child(
                        self.small(
                            last["source"]["title"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned(),
                        )
                        .flex_1()
                        .truncate(),
                    ),
            );
        }
        let offer = &self.topics.memory["merge_offer"];
        if chat && self.topics.topics.len() > 1 {
            d = d.child(
                row().child(
                    self.button(
                        A::Merge(String::new(), String::new()),
                        tr("Merge topics…", "Połącz tematy…"),
                        cx,
                    )
                    .text_xs(),
                ),
            );
        } else if !chat
            && let Some(a) = offer[0].as_str()
            && let Some(b) = offer[1].as_str()
        {
            d = d.child(self.merge_offer(a, b, true, cx));
        }
        d
    }
    pub(super) fn merge_offer(&self, a: &str, b: &str, decline: bool, cx: &Context<Self>) -> Div {
        let mut d = column().gap_1().flex_shrink_0();
        if let (Some(i), Some(j)) = (index(&self.topics, a), index(&self.topics, b))
            && i != j
        {
            let label = format!(
                "{} → {}",
                self.topics.topics[i].title, self.topics.topics[j].title
            );
            d = d
                .p_2()
                .rounded_md()
                .bg(cx.theme().secondary)
                .child(div().text_sm().child(label))
                .child(
                    row()
                        .gap_1()
                        .flex_wrap()
                        .child(
                            self.button(
                                A::Merge(a.into(), b.into()),
                                tr("Review merge", "Sprawdź połączenie"),
                                cx,
                            )
                            .secondary(),
                        )
                        .when(decline, |r| {
                            r.child(self.button(A::DeclineMerge, tr("Dismiss", "Odrzuć"), cx))
                        }),
                );
        }
        d
    }
    pub(super) fn command_topics(&self) -> Vec<Value> {
        self.topics
            .topics
            .iter()
            .map(|t| json!({"id":topic_key(t),"title":t.title,"status":t.status}))
            .collect()
    }
    pub(super) fn targets_current(&self, intent: &actions::Intent, snapshot: &[Value]) -> bool {
        use actions::VoiceAction::*;
        if intent.action == UndoMerge {
            return snapshot == self.command_topics();
        }
        if intent.topic_ids.is_empty() {
            return true;
        }
        let current = self.command_topics();
        intent.topic_ids.iter().all(|id| {
            let Some(prior) = snapshot.iter().find(|t| t["id"] == *id) else {
                return false;
            };
            current.contains(prior)
        })
    }

    pub(super) fn topic_command(
        &mut self,
        intent: actions::Intent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        use actions::VoiceAction::*;
        let action = intent.action;
        match (action, intent.topic_ids.as_slice()) {
            (MergeTopics, [dest, from @ ..]) if !from.is_empty() => {
                self.merge_group(from, dest, &intent.text, w, cx)
            }
            (UndoMerge, []) => self.change_merge(true, w, cx),
            (CoverTopic | DeferTopic | ReopenTopic, [id]) => {
                let at = index(&self.topics, id).ok_or_else(unavailable)?;
                self.command(
                    match action {
                        CoverTopic => A::Cover(at),
                        DeferTopic => A::Later(at),
                        _ => A::Reopen(at),
                    },
                    w,
                    cx,
                )?;
                self.reveal_topic(at, w);
                self.ui.confirm(tr("Topic updated", "Zaktualizowano temat"));
                Ok(())
            }
            _ => Err(unavailable()),
        }
    }

    pub(super) fn change_merge(
        &mut self,
        undoing: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if undoing {
            let last = journal(&self.topics).last().ok_or_else(unavailable)?;
            let to = last["to"].as_str().ok_or_else(unavailable)?.to_owned();
            self.merge_group(&[], &to, "", w, cx)
        } else {
            let (from, to) = self.session.merge_pair.clone();
            self.merge_group(&[from], &to, "", w, cx)
        }
    }

    // Stage every source before publishing any changes. Keep one journal entry
    // per source so the existing Undo action restores links in reverse order.
    fn merge_group(
        &mut self,
        sources: &[String],
        to: &str,
        title: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let undoing = sources.is_empty();
        let mut next = self.topics.clone();
        let fallback;
        let title = if !undoing && title.trim().is_empty() {
            fallback = std::iter::once(to)
                .chain(sources.iter().map(String::as_str))
                .filter_map(|id| index(&next, id).map(|i| next.topics[i].title.as_str()))
                .collect::<Vec<_>>()
                .join(" + ");
            fallback.as_str()
        } else {
            title
        };
        let mut hints = self.hints.clone();
        let mut affected = Vec::new();
        if undoing {
            let last = journal(&next).last().ok_or_else(unavailable)?;
            let from = last["from"].as_str().ok_or_else(unavailable)?.to_owned();
            let moved = last["unrecorded"].as_array().cloned().unwrap_or_default();
            undo(&mut next)?;
            conversation::reconcile_turns(&mut next, &self.transcript, &self.turns);
            for h in &mut hints {
                if h.record.is_none()
                    && h.topic == to
                    && moved.contains(&json!([h.hint_id, h.text]))
                {
                    h.topic.clone_from(&from);
                }
            }
            affected.push(from);
        } else {
            for from in sources {
                combine(&mut next, from, to)?;
                let mut moved = Vec::new();
                for h in &mut hints {
                    if h.record.is_none() && h.topic == *from {
                        moved.push(json!([h.hint_id, h.text]));
                        h.topic = to.to_owned();
                    }
                }
                next.memory["merges"]
                    .as_array_mut()
                    .and_then(|v| v.last_mut())
                    .ok_or_else(unavailable)?["unrecorded"] = json!(moved);
                affected.push(from.clone());
            }
            if !title.is_empty() {
                let at = index(&next, to).ok_or_else(unavailable)?;
                if next
                    .topics
                    .iter()
                    .enumerate()
                    .any(|(i, t)| i != at && hint_key(&t.title) == hint_key(title))
                {
                    return Err(unavailable());
                }
                let dest = &mut next.topics[at];
                let entry = next.memory["merges"]
                    .as_array_mut()
                    .and_then(|v| v.last_mut())
                    .ok_or_else(unavailable)?;
                entry["previous_title"] = json!(dest.title);
                entry["new_title"] = json!(title);
                dest.fields.insert("id".into(), json!(to));
                dest.title = title.to_owned();
            }
        }
        for h in &mut hints {
            if let Some(i) = h.record
                && let Some(row) = opportunities::history(&next).get(i)
            {
                if row["completed_merge"] == true {
                    h.hidden = true;
                    h.pinned = false;
                } else if undoing && self.topics.memory["history"][i]["completed_merge"] == true {
                    h.pinned = next.memory["pins"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|p| p["text"] == h.text && p["id"] == row["id"]);
                    h.hidden = !h.pinned && opportunities::stage(row) != Some(Stage::Live);
                }
            }
            if let Some(id) = h
                .record
                .and_then(|i| opportunities::history(&next).get(i))
                .and_then(|v| v["id"].as_str())
            {
                h.topic = id.to_owned();
            }
        }
        let old = std::mem::replace(&mut self.hints, hints);
        if let Err(e) = self.commit_topics(next, cx) {
            self.hints = old;
            return Err(e);
        }
        self.session.undo_topic = None;
        self.session.undone = None;
        self.session.revision += 1;
        self.discard_held_hints();
        self.session.socket.invalidate(if undoing {
            "merge_undone"
        } else {
            "topic_merge"
        });
        for from in &affected {
            self.meeting_event(
                json!({"kind":if undoing{"merge_undone"}else{"topics_merged"},"from":from,"to":to}),
            );
        }
        if self.ui.modal == Some(Page::Merge) {
            self.close_modal(w, cx);
        }
        if let Some(i) = index(&self.topics, if undoing { &affected[0] } else { to }) {
            self.reveal_topic(i, w);
        }
        self.ui.confirm(if undoing {
            tr("Merge undone", "Cofnięto połączenie")
        } else {
            tr("Topics merged", "Połączono tematy")
        });
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::{canonical, combine, conversation, store, undo};
    use serde_json::json;
    #[test]
    fn topic_history_legacy_merge_undo_matches_only_the_same_index_and_quote() {
        let mut board:store::MeetingTopics=serde_json::from_value(json!({"topics":[
            {"id":"src","title":"A","status":"open","evidence":{"index":2,"quote":"Beam"},
             "timeline":[{"index":2,"quote":"Beam"},{"index":1,"quote":"Gate","revisions":["old"]}]},
            {"id":"dst","title":"B","status":"open","timeline":[
                {"index":0,"quote":"Beam"},{"index":1,"quote":"Gate"},{"index":2,"quote":"East"},
                {"index":2,"turn_id":3,"quote":"Beam"}]}
        ]})).unwrap();
        let before = board.topics.clone();
        combine(&mut board, "src", "dst").unwrap();
        let rows = board.topics[0].fields["timeline"].as_array().unwrap();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[1]["revisions"], json!(["old"]));
        let dir = tempfile::tempdir().unwrap();
        store::save_topics(dir.path(), &board).unwrap();
        let mut saved = store::topics(dir.path()).unwrap();
        undo(&mut saved).unwrap();
        for (now, old) in saved.topics.iter().zip(before) {
            assert_eq!(now.fields["timeline"], old.fields["timeline"]);
        }
    }
    #[test]
    fn topic_history_merge_combines_shared_quotes_and_undo_removes_only_the_contribution() {
        let mut board:store::MeetingTopics=serde_json::from_value(json!({"topics":[
            {"id":"src","title":"A","status":"open","timeline":[{"turn_id":5,"quote":"Beam","revisions":["shared","source"]}]},
            {"id":"dst","title":"B","status":"open","timeline":[{"turn_id":5,"quote":"Beam","revisions":["shared","destination"]}]}
        ]})).unwrap();
        combine(&mut board, "src", "dst").unwrap();
        let row = &mut board.topics[0].fields.get_mut("timeline").unwrap()[0];
        assert_eq!(row["revisions"], json!(["shared", "destination", "source"]));
        row["revisions"]
            .as_array_mut()
            .unwrap()
            .push(json!("later"));
        let mut saved = serde_json::from_value(json!(board)).unwrap();
        undo(&mut saved).unwrap();
        assert_eq!(
            saved.topics[0].fields["timeline"][0]["revisions"],
            json!(["shared", "source"])
        );
        assert_eq!(
            saved.topics[1].fields["timeline"][0]["revisions"],
            json!(["shared", "destination", "later"])
        );
    }

    #[test]
    fn shifted_evidence_and_updated_answers_move_back_on_undo() {
        let mut board:store::MeetingTopics=serde_json::from_value(json!({"topics":[
            {"id":"src","title":"Water","status":"open","timeline":[{"turn_id":5,"index":4,"quote":"How much?"}],
             "questions":[{"text":"How much?","intent":"","state":"open","sources":[]}],
             "related":[{"kind":"action","entry_id":"e5-0","text":"Measure water","turn_id":5,"quote":"Measure"}]},
            {"id":"dst","title":"Recipe","status":"open"}],
            "memory":{"pins":[{"id":"src","text":"Check amount"}],"task_results":{"src/e5-0":{"outcome":"completed"}}}
        })).unwrap();
        combine(&mut board, "src", "dst").unwrap();
        assert_eq!(canonical(&board, "src"), "dst");
        assert_eq!(board.memory["pins"][0]["id"], "dst");
        assert_eq!(
            super::tasks::task_id(&board.topics[0], &board.topics[0].related[0], 0),
            "src/e5-0"
        );
        board.topics[0].fields.get_mut("timeline").unwrap()[0]["index"] = json!(7);
        board.topics[0].questions[0].known = "Two cups".into();
        let before = board.topics.clone();
        let turns =
            [json!({"index":0,"turn_id":8,"text":"Add salt","speaker":"Ada","time":"00:12"})];
        conversation::merge(&mut board,&before,&turns,0..1,&json!({"phase":"discussion","changes":[{"id":"src","turn_id":8,"quote":"Add salt","text":"Season","kind":"observation"}]}),Some("")).unwrap();
        assert!(board.topics[0].related.iter().any(|h| h.text == "Season"));
        undo(&mut board).unwrap();
        assert_eq!(board.topics[0].questions[0].known, "Two cups");
        assert!(board.topics[1].questions.is_empty());
        assert_eq!(
            board.topics[1].fields["timeline"].as_array().unwrap().len(),
            1
        );
        assert_eq!(board.topics[1].fields["timeline"][0]["turn_id"], 8);
        assert_eq!(board.memory["pins"][0]["id"], "src");
    }
}
