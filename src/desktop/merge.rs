//! Merging and splitting topics. Both are permanent. topics.json only keeps
//! where the retired IDs and titles lead, so private questions, hints and late
//! operations still find their subject.
use super::{
    board::topic_key,
    store::{MeetingTopics, Topic},
    view::{column, row},
    *,
};

/// Each retired topic ID with the one its content moved to.
const MERGED: &str = "merged_topics";
const SPLIT: &str = "split_topics";
const REMOVED: &str = "removed_topics";
/// Former titles of a merged topic, normalized, with its ID.
const TITLES: &str = "merged_titles";

/// An entry that got a new address, as topic and entry ID before and after.
pub(super) type Moved = [(String, String); 2];

fn follow<'a>(memory: &'a Value, mut id: &'a str, lists: &[&str]) -> &'a str {
    // IDs are never reused, so only damaged data can lead in a circle.
    for _ in 0..1_000 {
        match lists.iter().find_map(|list| memory[*list][id].as_str()) {
            Some(next) => id = next,
            None => break,
        }
    }
    id
}
/// The topic that took over a merged one.
pub(super) fn destination<'a>(memory: &'a Value, id: &'a str) -> &'a str {
    follow(memory, id, &[MERGED])
}
pub(super) fn canonical<'a>(board: &'a MeetingTopics, id: &'a str) -> &'a str {
    destination(&board.memory, id)
}
/// Where threads and hints about a topic continue, also after a split. An
/// operation has to name one of the new topics instead.
pub(super) fn successor<'a>(board: &'a MeetingTopics, id: &'a str) -> &'a str {
    follow(&board.memory, id, &[MERGED, SPLIT])
}
/// Whether an ID was retired, or has to stay with the topic that replaced it.
pub(super) fn reserved(memory: &Value, id: &str) -> bool {
    let mut removed = memory[REMOVED].as_array().into_iter().flatten();
    removed.any(|old| old == id)
        || [MERGED, SPLIT].iter().any(|list| {
            let mut moves = memory[*list].as_object().into_iter().flatten();
            moves.any(|(from, to)| from == id || to == id)
        })
}
/// Keep the ID of a topic the user removed. They can still bring it back.
pub(super) fn retire(memory: &mut Value, id: &str) {
    if !memory[REMOVED].is_array() {
        memory[REMOVED] = json!([]);
    }
    memory[REMOVED].as_array_mut().unwrap().push(json!(id));
}
/// Whether other topics were merged into this one. It keeps its title then.
pub(super) fn combined(memory: &Value, id: &str) -> bool {
    let mut merged = memory[MERGED].as_object().into_iter().flatten();
    merged.any(|(_, to)| to == id)
}
pub(super) fn alias(memory: &Value, title: &str) -> Option<String> {
    let id = memory[TITLES][title].as_str()?;
    Some(destination(memory, id).to_owned())
}
/// Rename a topic as part of a merge. The old title still leads to it.
pub(super) fn retitle(board: &mut MeetingTopics, at: usize, title: String) {
    let id = topic_key(&board.topics[at]);
    let topic = &mut board.topics[at];
    topic.fields.insert("id".into(), json!(id));
    let old = std::mem::replace(&mut topic.title, title);
    let old = hint_key(&old);
    if old != hint_key(&board.topics[at].title) {
        board.memory[TITLES][old] = json!(id);
    }
}

/// Older versions kept every merged topic in a journal so that the merge could
/// be undone. Keep only where its IDs and titles lead.
pub(super) fn retire_journal(board: &mut MeetingTopics) {
    let journal = board
        .memory
        .as_object_mut()
        .and_then(|m| m.remove("merges"));
    for entry in journal.iter().filter_map(Value::as_array).flatten() {
        let (Some(from), Some(to)) = (entry["from"].as_str(), entry["to"].as_str()) else {
            continue;
        };
        board.memory[MERGED][from] = json!(to);
        for title in [&entry["source"]["title"], &entry["previous_title"]] {
            if let Some(title) = title.as_str() {
                board.memory[TITLES][hint_key(title)] = json!(to);
            }
        }
    }
    for topic in &mut board.topics {
        let Some(Value::Array(rows)) = topic.fields.get_mut("timeline") else {
            continue;
        };
        let mut linked = false;
        for row in rows.iter_mut().filter_map(Value::as_object_mut) {
            linked |= row.remove("merged_from").is_some();
        }
        // The links kept rows apart that cite the same words.
        if linked {
            for row in std::mem::take(rows) {
                cite(rows, row);
            }
        }
    }
}

/// Change every saved hint about a topic. The key holds its topic ID.
fn each_hint(memory: &mut Value, topic: &str, mut change: impl FnMut(&mut Value, &str)) {
    for (list, key) in [
        ("history", "id"),
        ("pins", "id"),
        ("resolved_hints", "topic"),
    ] {
        let rows = memory.get_mut(list).and_then(Value::as_array_mut);
        for row in rows.into_iter().flatten() {
            if row[key] == topic {
                change(row, key);
            }
        }
    }
}
/// Hints name their question by intent. Follow intents that a merge changed.
fn relink(memory: &mut Value, topic: &str, renamed: &[(String, String)]) {
    each_hint(memory, topic, |row, _| {
        let intent = row["question_intent"].as_str().or(row["intent"].as_str());
        if let Some((_, now)) = renamed.iter().find(|(old, _)| intent == Some(old)) {
            row["question_intent"] = json!(now);
        }
    });
}

/// Replace a topic with the ones it was split into, in the same place. The
/// first one inherits what none of them can claim.
pub(super) fn replace(board: &mut MeetingTopics, at: usize, parts: Vec<Topic>) {
    let from = topic_key(&board.topics[at]);
    let home = |row: &Value| {
        let about = |key: &str| {
            let intent = row[key].as_str().filter(|s| !s.is_empty())?;
            let asks = |t: &&Topic| t.questions.iter().any(|q| q.intent == intent);
            let plans = |t: &&Topic| t.related.iter().any(|h| h.intent == intent);
            let parts = parts.iter();
            parts
                .clone()
                .find(asks)
                .or_else(|| parts.clone().find(plans))
        };
        let sources = [&row["source"]["turn_id"], &row["turn_id"]];
        let listed = row["source_turn_ids"].as_array().into_iter().flatten();
        let mut turns = sources.into_iter().filter(|id| id.is_u64()).chain(listed);
        let cites = |id: &Value| {
            parts
                .iter()
                .find(|t| timeline(t).any(|v| v["turn_id"] == *id))
        };
        let part = about("question_intent")
            .or_else(|| about("intent"))
            .or_else(|| turns.find_map(cites));
        topic_key(part.unwrap_or(&parts[0]))
    };
    if !board.memory.is_object() {
        board.memory = json!({});
    }
    each_hint(&mut board.memory, &from, |row, key| {
        row[key] = json!(home(row));
    });
    // An offer to merge the old topic means the part with its subject. It can
    // still name a topic that was merged into the old one.
    let merged = board.memory[MERGED].as_object().into_iter().flatten();
    let old = merged
        .map(|(id, _)| id.clone())
        .filter(|id| destination(&board.memory, id) == from)
        .chain([from.clone()])
        .collect::<Vec<_>>();
    for list in ["history", "pins"] {
        let rows = board.memory.get_mut(list).and_then(Value::as_array_mut);
        for row in rows.into_iter().flatten() {
            let part = json!(home(row));
            let targets = row.get_mut("targets").and_then(Value::as_array_mut);
            for target in targets.into_iter().flatten() {
                if old.iter().any(|id| *target == **id) {
                    *target = part.clone();
                }
            }
        }
    }
    let offer = board.memory["merge_offer"].as_array();
    if offer.is_some_and(|pair| pair.iter().any(|id| *id == from)) {
        board.memory["merge_offer"] = Value::Null;
    }
    // The former titles now name only a part of their subject, if any.
    let memory = &board.memory;
    let stale = memory[TITLES].as_object().into_iter().flatten();
    let stale = stale
        .filter(|(title, id)| {
            id.as_str()
                .is_some_and(|id| destination(memory, id) == from)
                || parts.iter().any(|t| hint_key(&t.title) == **title)
        })
        .map(|(title, _)| title.clone())
        .collect::<Vec<_>>();
    for title in stale {
        board.memory[TITLES]
            .as_object_mut()
            .map(|titles| titles.remove(&title));
    }
    board.memory[SPLIT][&from] = json!(topic_key(&parts[0]));
    board.topics.splice(at..=at, parts);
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

// Questions fold by intent. Distinct wording under one intent is two questions,
// and each keeps its own address.
fn separate_intents(board: &mut MeetingTopics, from: usize, to: usize) {
    let target = board.topics[to].questions.clone();
    let source = topic_key(&board.topics[from]);
    let mut renamed = Vec::new();
    for q in &mut board.topics[from].questions {
        if target
            .iter()
            .any(|other| other.intent == q.intent && !same_wording(&other.text, &q.text))
        {
            let intent = format!("{} · {}", q.intent, q.question_id);
            renamed.push((std::mem::replace(&mut q.intent, intent.clone()), intent));
        }
    }
    relink(&mut board.memory, &source, &renamed);
}

/// Whether two questions ask the same thing. Symbols can carry the meaning.
fn same_wording(a: &str, b: &str) -> bool {
    let key = |s: &str| {
        let words = s.split_whitespace().collect::<Vec<_>>().join(" ");
        words.trim_end_matches(['?', '.', ' ']).to_lowercase()
    };
    key(a) == key(b)
}

/// Whether one account of a question replaces another. It has to stand on words
/// the user has not edited away. The account that got further applies, and of
/// two that got equally far the later one. A deferral stands unless the answer
/// followed it.
fn replaces(new: &store::SpokenQuestion, old: &store::SpokenQuestion) -> bool {
    let stands = |q: &store::SpokenQuestion| {
        q.answer
            .as_ref()
            .is_none_or(|proof| proof["superseded"] != true)
    };
    let at = |q: &store::SpokenQuestion| {
        let said = q.answer.as_ref().and_then(conversation::said);
        let said = said.map(|(first, last)| if deferred(q) { last } else { first });
        (said, deferred(q))
    };
    // How far the question got.
    let rank = |q: &store::SpokenQuestion| {
        let begun =
            !q.known.is_empty() || !q.gaps.is_empty() || q.state != store::AnswerState::Open;
        u8::from(begun) + u8::from(!q.pending())
    };
    let (ours, theirs) = (rank(old), rank(new));
    stands(new)
        && theirs > 0
        && (theirs > ours || theirs == ours && (!stands(old) || at(new) > at(old)))
}

fn deferred(q: &store::SpokenQuestion) -> bool {
    q.state == store::AnswerState::Deferred
}
pub(super) fn parked(topic: &Topic) -> bool {
    topic.questions.iter().any(deferred)
}

/// A merge folds these into one entry.
fn twins(a: &store::Highlight, b: &store::Highlight) -> bool {
    let agree = |a: &str, b: &str| a == b || a.is_empty() || b.is_empty();
    (a.turn_id, a.kind, &a.text) == (b.turn_id, b.kind, &b.text)
        && agree(&a.owner, &b.owner)
        && agree(&a.deadline, &b.deadline)
}

/// Whether two equal facts also stand for the same task. Either can have
/// replaced an action that applies again once the fact is withdrawn, so their
/// actions have to match, above all the latest ones.
fn same_task(
    a: &store::Highlight,
    b: &store::Highlight,
    same: impl Fn(&store::Highlight, &store::Highlight) -> bool,
) -> bool {
    fn actions(h: &store::Highlight) -> Vec<&store::Highlight> {
        let mut list = vec![h];
        list.extend(h.superseded.iter().rev());
        list.retain(|h| h.kind == store::Kind::Action);
        list
    }
    let (a, b) = (actions(a), actions(b));
    let (Some(ours), Some(theirs)) = (a.first(), b.first()) else {
        return true;
    };
    let within = |a: &[&store::Highlight], b: &[&store::Highlight]| {
        a.iter().all(|x| b.iter().any(|y| same(x, y)))
    };
    same(ours, theirs) && (within(&a, &b) || within(&b, &a))
}

/// Whether a suggestion offers to merge exactly these two topics.
fn offers(memory: &Value, row: &Value, pair: [&str; 2]) -> bool {
    let targets = row["targets"].as_array().into_iter().flatten();
    let targets = targets
        .map(|id| destination(memory, id.as_str().unwrap_or_default()))
        .collect::<std::collections::BTreeSet<_>>();
    row["operation"] == "merge_topics" && targets == pair.into()
}

/// The running account of a topic, with the evidence it came from.
pub(super) fn take_account(to: &mut Topic, from: &Topic) {
    for key in ["known", "gaps", "asked", "question", "evidence", "kind"] {
        if let Some(value) = from.fields.get(key) {
            to.fields.insert(key.into(), value.clone());
        }
    }
    if let Some(intent) = from.fields.get("intent") {
        to.fields.insert("intent".into(), intent.clone());
    }
    to.detail.clone_from(&from.detail);
    if from.fields.contains_key("evidence") {
        to.quote.clone_from(&from.quote);
    }
}

/// Whether a timeline row is the source of this reading.
pub(super) fn cites(h: &store::Highlight, row: &Value) -> bool {
    row["turn_id"] == h.turn_id && row["quote"] == h.quote
}
pub(super) fn same_source(a: &Value, b: &Value) -> bool {
    // Evidence from before turns had IDs only has its position.
    a.is_object()
        && a["turn_id"] == b["turn_id"]
        && a["quote"] == b["quote"]
        && (a["turn_id"].is_u64() || a["index"] == b["index"])
}
pub(super) fn timeline(topic: &Topic) -> impl Iterator<Item = &Value> {
    let rows = topic.fields.get("timeline").and_then(Value::as_array);
    rows.into_iter().flatten()
}
/// Add a citation unless the same words are listed already. Older versions
/// kept replaced wording on the row. A damaged row is dropped.
pub(super) fn cite(rows: &mut Vec<Value>, mut row: Value) {
    if !row.is_object() {
        return;
    }
    let Some(known) = rows.iter_mut().find(|v| same_source(v, &row)) else {
        rows.push(row);
        return;
    };
    if let Value::Array(older) = row["revisions"].take() {
        if !known["revisions"].is_array() {
            known["revisions"] = json!([]);
        }
        let list = known["revisions"].as_array_mut().unwrap();
        for text in older {
            if !list.contains(&text) {
                list.push(text);
            }
        }
    }
    if known["said"].is_null() && row["said"].is_object() {
        known["said"] = row["said"].take();
    }
}

/// Join the earlier readings of a shared fact. Both histories keep their own
/// order. Readings that the timeline cannot tell apart, such as two from one
/// caption, start with those of the destination.
fn join_history(
    ours: &mut Vec<store::Highlight>,
    theirs: &[store::Highlight],
    order: &BTreeMap<u64, u64>,
) {
    // A reading came no later than the next one in its history. That also
    // places a reading whose own caption is missing from the timeline.
    let places = |history: &[store::Highlight]| {
        let mut next = (u64::MAX, u64::MAX);
        let mut places = Vec::new();
        for h in history.iter().rev() {
            let index = order.get(&h.turn_id).copied().unwrap_or(u64::MAX);
            next = next.min((index, h.turn_id));
            places.push(next);
        }
        places.reverse();
        places
    };
    let mut taken = places(ours);
    let mut at = 0;
    for (i, (old, place)) in theirs.iter().zip(places(theirs)).enumerate() {
        let same = |h: &store::Highlight| ours.iter().position(|o| o.same_reading(h));
        if let Some(n) = same(old) {
            at = at.max(n + 1);
            continue;
        }
        // It came before the next reading that both histories have.
        let end = theirs[i..].iter().filter_map(same).find(|n| *n >= at);
        let end = end.unwrap_or(ours.len());
        at += taken[at..end].iter().take_while(|p| **p <= place).count();
        ours.insert(at, old.clone());
        taken.insert(at, place);
        at += 1;
    }
}

/// Move everything in `from` to `to` and retire its ID. Returns the facts that
/// got a new address.
pub(super) fn combine(board: &mut MeetingTopics, from: &str, to: &str) -> Result<Vec<Moved>> {
    let pos = index(board, from)
        .filter(|_| from != to && index(board, to).is_some())
        .ok_or_else(unavailable)?;
    if !board.memory.is_object() {
        board.memory = json!({});
    }
    agent_tools::ensure_ids(board);
    let at = index(board, to).ok_or_else(unavailable)?;
    separate_intents(board, pos, at);
    let mut source = board.topics.remove(pos);
    let at = index(board, to).ok_or_else(unavailable)?;
    let dest = &mut board.topics[at];
    let blank = dest.related.is_empty() && dest.questions.is_empty();
    if blank && !dest.fields.contains_key("evidence") && timeline(dest).next().is_none() {
        // A topic without content takes over how the other one stands.
        if let Some(summary) = source.fields.get("summary") {
            dest.fields.entry("summary").or_insert(summary.clone());
        }
        take_account(dest, &source);
    }
    let mut moved = Vec::new();
    let mut results = Vec::new();
    let mut aliases = Vec::new();
    let mut reworded = Vec::new();
    let mut folded = Vec::new();
    let mut settled = false;
    let mut counter = dest
        .fields
        .get("next_entry")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let order = timeline(&source)
        .chain(timeline(dest))
        .filter_map(|v| Some((v["turn_id"].as_u64()?, v["index"].as_u64()?)))
        .collect::<BTreeMap<_, _>>();
    // The entries of each question, also those with an older wording.
    let asked = source
        .related
        .iter()
        .map(|h| agent_tools::asked_by(&source, h).map(|q| q.question_id.clone()))
        .collect::<Vec<_>>();
    for q in std::mem::take(&mut source.questions) {
        let same = |v: &store::SpokenQuestion| {
            (!q.intent.is_empty() && q.intent == v.intent) || v.text == q.text
        };
        let Some(same) = dest.questions.iter_mut().find(|v| same(v)) else {
            dest.questions.push(q);
            continue;
        };
        // The folded question stays reachable by its own ID.
        if q.question_id != same.question_id {
            aliases.push((q.question_id.clone(), same.question_id.clone()));
        }
        reworded.push((q.question_id.clone(), same.text.clone()));
        if !q.intent.is_empty() && q.intent != same.intent {
            folded.push((q.intent.clone(), same.intent.clone()));
        }
        if replaces(&q, same) {
            settled |= deferred(same);
            same.state = q.state;
            same.known = q.known;
            same.gaps = q.gaps;
            same.answer = q.answer;
        }
    }
    // An action stays apart from an equal one that follows up another question.
    let follows = |h: &store::Highlight| {
        let folded = aliases.iter().find(|(id, _)| *id == h.follow_up);
        folded.map_or_else(|| h.follow_up.clone(), |(_, same)| same.clone())
    };
    // The board also lists a question among the facts. Its entries take the
    // words of the one that stays, which is how they are found from now on.
    for (h, asked) in source.related.iter_mut().zip(asked) {
        if let Some((_, text)) = reworded.iter().find(|(id, _)| asked.as_ref() == Some(id)) {
            h.text.clone_from(text);
        }
    }
    let mut own = (0..dest.related.len()).collect::<Vec<_>>();
    for (i, h) in source.related.iter().enumerate() {
        let task = tasks::task_id(&source, h, i);
        // Both topics hold this fact. Keep one with the history of both. It
        // pairs with one source entry, so equal ones keep their own history.
        let same =
            |v: &store::Highlight, h: &store::Highlight| twins(v, h) && follows(v) == follows(h);
        let shared = |v: &store::Highlight| same(v, h) && same_task(v, h, same);
        let entry = if let Some(at) = own.iter().position(|&n| shared(&dest.related[n])) {
            let at = own.remove(at);
            let twin = &mut dest.related[at];
            join_history(&mut twin.superseded, &h.superseded, &order);
            for (ours, theirs) in [
                (&mut twin.owner, &h.owner),
                (&mut twin.deadline, &h.deadline),
                (&mut twin.intent, &h.intent),
            ] {
                if ours.is_empty() {
                    ours.clone_from(theirs);
                }
            }
            let twin = &dest.related[at];
            if h.has_task() {
                results.push((task, tasks::task_id(dest, twin, at)));
            }
            twin.entry_id.clone()
        } else {
            let mut copy = h.clone();
            loop {
                let key = format!("e{}-{counter}", h.turn_id);
                counter += 1;
                if !dest.related.iter().any(|v| v.entry_id == key) {
                    copy.entry_id = key;
                    break;
                }
            }
            let entry = copy.entry_id.clone();
            if copy.has_task() {
                dest.fields.entry("task_origins").or_insert(json!({}))[&entry] = json!(task);
            }
            dest.related.push(copy);
            entry
        };
        moved.push([
            (from.to_owned(), h.entry_id.clone()),
            (to.to_owned(), entry),
        ]);
    }
    dest.fields.insert("next_entry".into(), json!(counter));
    let rows = dest
        .fields
        .entry("timeline")
        .or_insert(json!([]))
        .as_array_mut()
        .ok_or_else(unavailable)?;
    let last = ["evidence", "asked", "question"];
    let last = last.into_iter().filter_map(|key| source.fields.get(key));
    for item in timeline(&source).chain(last).filter(|v| v.is_object()) {
        cite(rows, item.clone());
    }
    rows.sort_by_key(|v| v["index"].as_u64());
    // An automatic topic parked for a question is covered once that was
    // answered and nothing else there is deferred.
    if settled
        && matches!(dest.status, store::TopicStatus::Deferred)
        && dest.fields.get("manual") == Some(&json!(false))
        && !parked(dest)
    {
        dest.status = store::TopicStatus::Covered;
        dest.fields.insert("progress".into(), json!(dest.status));
    }
    conversation::sync_questions(dest);
    let memory = &mut board.memory;
    for (id, target) in aliases {
        memory["question_aliases"][id] = json!(target);
    }
    for (old, kept) in results {
        // Somebody may have marked only one of two equal tasks.
        let result = memory["task_results"][&old].clone();
        if result.is_object() && memory["task_results"][&kept].is_null() {
            memory["task_results"][kept] = result;
        }
    }
    // Only close a typed action when the last two distinct destinations
    // of that suggestion are being joined. Other hints stay independent.
    let mut completed = vec![];
    for (i, h) in opportunities::history(board).iter().enumerate() {
        let open = matches!(
            opportunities::stage(h),
            Some(Stage::Live | Stage::Pending | Stage::Unaddressed)
        );
        if open && offers(&board.memory, h, [from, to]) {
            completed.push(i);
        }
    }
    if let Some(pins) = board.memory["pins"].as_array() {
        let pins = pins.iter();
        let pins = pins.filter(|pin| !offers(&board.memory, pin, [from, to]));
        board.memory["pins"] = pins.cloned().collect();
    }
    for i in completed {
        let row = &mut board.memory["history"][i];
        row["state"] = json!(Stage::Addressed);
        row["completed_merge"] = json!(true);
    }
    relink(&mut board.memory, from, &folded);
    each_hint(&mut board.memory, from, |row, key| row[key] = json!(to));
    board.memory[MERGED][from] = json!(to);
    board.memory[TITLES][hint_key(&source.title)] = json!(to);
    board.memory["merge_offer"] = Value::Null;
    tasks::sync_follow_ups(board);
    Ok(moved)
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
            d = d
                .child(self.small(tr("Combined title", "Połączony tytuł")))
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .child(format!("{} + {}", b.title, a.title)),
                )
                .child(self.small(format!(
                    "{} · {} + {}",
                    tr("History", "Historia"),
                    count(b),
                    count(a)
                )))
                .child(tr(
                    "Notes, questions, tasks and hint history will follow the destination.",
                    "Notatki, pytania, zadania i historia podpowiedzi trafią do tematu docelowego.",
                ))
                .child(
                    row()
                        .flex_wrap()
                        .gap_1()
                        .child(self.button(
                            A::Merge(from.clone(), String::new()),
                            tr("Change destination", "Zmień cel"),
                            cx,
                        ))
                        .child(
                            self.button(A::ApplyMerge, tr("Merge", "Połącz"), cx)
                                .primary(),
                        ),
                );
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

    pub(super) fn apply_merge(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let (from, to) = self.session.merge_pair.clone();
        self.merge_group(&[from], &to, "", w, cx)
    }

    // Stage every source before publishing any changes.
    fn merge_group(
        &mut self,
        sources: &[String],
        to: &str,
        title: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let mut next = self.topics.clone();
        let title = if title.trim().is_empty() {
            std::iter::once(to)
                .chain(sources.iter().map(String::as_str))
                .filter_map(|id| index(&next, id).map(|i| next.topics[i].title.as_str()))
                .collect::<Vec<_>>()
                .join(" + ")
        } else {
            title.to_owned()
        };
        for from in sources {
            combine(&mut next, from, to)?;
        }
        let at = index(&next, to).ok_or_else(unavailable)?;
        let key = hint_key(&title);
        let mut others = next.topics.iter().enumerate();
        if others.any(|(i, t)| i != at && hint_key(&t.title) == key) {
            return Err(unavailable());
        }
        retitle(&mut next, at, title);
        let mut hints = self.hints.clone();
        for h in &mut hints {
            h.follow(&next);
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
        self.session.socket.invalidate("topic_merge");
        for from in sources {
            self.meeting_event(json!({"kind":"topics_merged","from":from,"to":to}));
        }
        if self.ui.modal == Some(Page::Merge) {
            self.close_modal(w, cx);
        }
        if let Some(i) = index(&self.topics, to) {
            self.reveal_topic(i, w);
        }
        self.ui.confirm(tr("Topics merged", "Połączono tematy"));
        Ok(())
    }
}

impl Hint {
    /// A card follows its topic across a merge or a split.
    pub(super) fn follow(&mut self, board: &MeetingTopics) {
        // A pinned card can outlive its history.
        let mut pins = board.memory["pins"].as_array().into_iter().flatten();
        let row = match self.record {
            Some(i) => opportunities::history(board).get(i),
            None => pins.find(|pin| pin["text"] == self.text),
        };
        let mut targets = self.merge_targets.iter().map(|id| canonical(board, id));
        let merged = self.merge_targets.len() > 1
            && targets
                .next()
                .is_some_and(|first| targets.all(|id| id == first));
        if merged || row.is_some_and(|row| row["completed_merge"] == true) {
            self.hidden = true;
            self.pinned = false;
        }
        self.topic = match row.and_then(|row| row["id"].as_str()) {
            Some(id) => id.to_owned(),
            None => successor(board, &self.topic).to_owned(),
        };
        if let Some(targets) = row.and_then(|row| row["targets"].as_array()) {
            let targets = targets.iter().filter_map(Value::as_str);
            self.merge_targets = targets.map(str::to_owned).collect();
        }
    }
}
#[cfg(test)]
mod tests {
    // The glob import of the parent brings another `test` attribute.
    use super::{MeetingTopics, alias, canonical, combine, store, tasks, timeline};
    use serde_json::json;

    /// Two topics, each with a question deferred at turn 2 and its follow-up.
    /// An answer comes at turn 3.
    fn pair(questions: [(&str, bool); 2]) -> MeetingTopics {
        let topics = questions.iter().zip(["a", "b"]).map(|((text, answered), id)| {
            let proof = |turn: u64, quote: &str| json!({"turn_id":turn,"index":turn - 1,"quote":quote});
            let (state, known, answer) = if *answered {
                ("answered", "Maria", proof(3, "Maria does"))
            } else {
                ("deferred", "Later", proof(2, "Later"))
            };
            json!({"id":id,"title":format!("Topic {id}"),"manual":false,
                "status":if *answered {"covered"} else {"deferred"},
                "timeline":[proof(1, text), proof(2, "Later")],
                "questions":[{"question_id":format!("q-{id}"),"intent":"owner","text":text,"state":state,
                    "known":known,"answer":answer,"sources":[proof(1, text)]}],
                "related":[{"kind":"action","entry_id":"e2-0","text":format!("Ask about {id}"),"turn_id":2,
                    "quote":"Later","follow_up":format!("q-{id}")}]})
        }).collect::<Vec<_>>();
        let mut board = serde_json::from_value(json!({"topics":topics})).unwrap();
        tasks::sync_follow_ups(&mut board);
        board
    }
    fn done(board: &MeetingTopics) -> [bool; 2] {
        ["a/e2-0", "b/e2-0"].map(|id| {
            let rows = tasks::context(board);
            rows.iter().find(|r| r["id"] == id).unwrap()["outcome"] == "completed"
        })
    }
    const DIRECTIONS: [(&str, &str); 2] = [("a", "b"), ("b", "a")];

    #[test]
    fn a_merge_is_permanent_and_leaves_no_copy_of_the_source() {
        let mut board: MeetingTopics = serde_json::from_str(
            r#"{"topics":[
            {"id":"src","title":"Water","status":"open","timeline":[
                {"turn_id":5,"index":4,"quote":"How much?","said":{"ids":[4,5],"at":[3,4]}},
                {"turn_id":6,"index":5,"quote":"Later","revisions":["Two cups"]}],
             "questions":[{"text":"How much?","intent":"","state":"partial","known":"Some","gaps":["amount"],"sources":[]}],
             "related":[{"kind":"action","entry_id":"e5-0","text":"Measure water","turn_id":5,"quote":"Measure","owner":"Ada"}]},
            {"id":"dst","title":"Recipe","status":"open","timeline":[
                {"turn_id":5,"index":4,"quote":"How much?"},
                {"turn_id":6,"index":5,"quote":"Later","revisions":["One cup"]}],
             "questions":[{"text":"How much?","intent":"","state":"open","sources":[]}],
             "related":[{"kind":"action","entry_id":"e5-3","text":"Measure water","turn_id":5,"quote":"Measure"},
                {"kind":"action","entry_id":"e5-4","text":"Measure water","turn_id":5,"quote":"Measure","owner":"Ben"}]}],
            "memory":{"pins":[{"id":"src","text":"Check amount"}],
                "resolved_hints":[{"topic":"src","text":"Ask"}],
                "task_results":{"src/e5-0":{"outcome":"completed","manual":true}}}
        }"#,
        )
        .unwrap();
        let moved = combine(&mut board, "src", "dst").unwrap();
        let address = |topic: &str, entry: &str| (topic.to_owned(), entry.to_owned());
        assert_eq!(moved, [[address("src", "e5-0"), address("dst", "e5-3")]]);
        assert_eq!(canonical(&board, "src"), "dst");
        assert_eq!(alias(&board.memory, "water").as_deref(), Some("dst"));
        assert_eq!(board.memory["pins"][0]["id"], "dst");
        assert_eq!(board.memory["resolved_hints"][0]["topic"], "dst");
        let topic = &board.topics[0];
        // Equal tasks join with their result. One of somebody else stays apart.
        let tasks = tasks::context(&board);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0]["outcome"], "completed");
        assert_eq!(
            [&topic.related[0].owner, &topic.related[1].owner],
            ["Ada", "Ben"]
        );
        // The question keeps what was already known.
        assert_eq!(topic.questions.len(), 1);
        assert_eq!(topic.questions[0].known, "Some");
        assert_eq!(topic.questions[0].gaps, ["amount"]);
        assert_eq!(
            topic.fields["timeline"],
            json!([{"turn_id":5,"index":4,"quote":"How much?","said":{"ids":[4,5],"at":[3,4]}},
                {"turn_id":6,"index":5,"quote":"Later","revisions":["One cup","Two cups"]}])
        );
        let saved = json!(board).to_string();
        for old in ["merges", "merged_from", "traced", "Water"] {
            assert!(!saved.contains(old), "{old} {saved}");
        }
    }

    #[test]
    fn rows_without_turn_ids_stay_apart_by_position() {
        let mut board: MeetingTopics = serde_json::from_value(json!({"topics":[
            {"id":"a","title":"A","status":"open","timeline":[{"index":1,"quote":"Yes"}]},
            {"id":"b","title":"B","status":"open","timeline":[{"index":3,"quote":"Yes"}]}]}))
        .unwrap();
        combine(&mut board, "a", "b").unwrap();
        let rows = timeline(&board.topics[0]).map(|v| v["index"].clone());
        assert_eq!(rows.collect::<Vec<_>>(), [1, 3]);
    }

    #[test]
    fn an_empty_topic_takes_over_the_account_of_the_other_one() {
        let source = json!({"id":"a","title":"A","status":"open","summary":"Sum","known":"Known",
            "gaps":["Date"],"kind":"question","detail":"Date","quote":"When?",
            "evidence":{"turn_id":1,"index":0,"quote":"When?"}});
        let mut board: MeetingTopics = serde_json::from_value(json!({"topics":[source,
            {"id":"b","title":"B","status":"open","manual":true}]}))
        .unwrap();
        combine(&mut board, "a", "b").unwrap();
        let now = json!(board.topics[0]);
        for key in [
            "summary", "known", "gaps", "kind", "detail", "quote", "evidence",
        ] {
            assert_eq!(now[key], source[key], "{key}");
        }
        assert_eq!(now["title"], "B");
        assert_eq!(now["timeline"], json!([source["evidence"]]));
    }

    #[test]
    fn a_shared_intent_cannot_settle_a_different_question() {
        for (from, to) in DIRECTIONS {
            let mut board = pair([("Who owns catering?", false), ("Who owns transport?", true)]);
            assert_eq!(done(&board), [false, true]);
            combine(&mut board, from, to).unwrap();
            assert_eq!(board.topics[0].questions.len(), 2);
            assert_eq!(done(&board), [false, true]);
            // The unanswered question keeps the topic parked.
            assert_eq!(json!(board.topics[0].status), "deferred");
        }
    }

    #[test]
    fn an_answer_settles_the_same_question_of_both_topics() {
        for (from, to) in DIRECTIONS {
            let mut board = pair([("Who owns it?", false), ("Who owns it?", true)]);
            combine(&mut board, from, to).unwrap();
            // One question, answered for both follow-ups.
            let topic = &board.topics[0];
            assert_eq!(topic.questions.len(), 1);
            assert_eq!(topic.questions[0].state, store::AnswerState::Answered);
            assert_eq!(json!(topic.status), "covered");
            assert_eq!(done(&board), [true, true]);
        }
    }

    #[test]
    fn a_later_deferral_outlives_an_earlier_answer_in_a_merge() {
        for (from, to) in DIRECTIONS {
            // B was answered at turn 3. A puts the question off at turn 5.
            let mut board = pair([("Who owns it?", false), ("Who owns it?", true)]);
            let late = json!({"turn_id":5,"index":4,"quote":"Later"});
            board.topics[0].questions[0].answer = Some(late.clone());
            board.topics[0].related[0].turn_id = 5;
            board.topics[0].fields["timeline"][1] = late;
            combine(&mut board, from, to).unwrap();
            let topic = &board.topics[0];
            assert_eq!(topic.questions.len(), 1);
            assert_eq!(topic.questions[0].state, store::AnswerState::Deferred);
            assert_eq!(json!(topic.status), "deferred");
            assert_eq!(done(&board), [false, false]);
        }
    }

    #[test]
    fn symbols_keep_questions_apart_in_a_merge() {
        for (from, to) in DIRECTIONS {
            for (a, b, count) in [
                ("Who owns C++?", "Who owns C#?", 2),
                ("Is it 1.5?", "Is it 15?", 2),
                ("Who owns  C#?", "who owns C#", 1),
            ] {
                let mut board = pair([(a, false), (b, true)]);
                combine(&mut board, from, to).unwrap();
                assert_eq!(board.topics[0].questions.len(), count, "{a} {b}");
                assert_eq!(done(&board), [count == 1, true], "{a} {b}");
            }
        }
    }

    #[test]
    fn an_edited_away_answer_yields_to_one_that_stands() {
        for (from, to) in DIRECTIONS {
            for answered in [true, false] {
                // B was answered at turn 4 in words the user has since changed.
                let mut board = pair([("Who owns it?", answered), ("Who owns it?", true)]);
                board.topics[1].questions[0].answer =
                    Some(json!({"turn_id":4,"index":3,"quote":"Ben does","superseded":true}));
                tasks::sync_follow_ups(&mut board);
                assert_eq!(done(&board), [answered, false]);
                combine(&mut board, from, to).unwrap();
                let topic = &board.topics[0];
                let (state, turn) = if answered {
                    (store::AnswerState::Answered, 3)
                } else {
                    (store::AnswerState::Deferred, 2)
                };
                assert_eq!(topic.questions[0].state, state);
                assert_eq!(topic.questions[0].answer.as_ref().unwrap()["turn_id"], turn);
                let status = if answered { "covered" } else { "deferred" };
                assert_eq!(json!(topic.status), status);
                assert_eq!(done(&board), [answered, answered]);
            }
        }
    }
}
