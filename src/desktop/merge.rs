//! Topic consolidation keeps the destination ID. The journal lives in topics.json
//! so private questions can follow their original IDs across merge and undo.
use super::{
    board::topic_key,
    store::{MeetingTopics, Topic},
    view::{column, row},
    *,
};

pub(super) mod sides;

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
/// Where later merges took an entry. Every topic numbers its own entries.
pub(super) fn current_entry(memory: &Value, topic: &str, entry: &str) -> Option<(String, String)> {
    let (mut topic, mut id) = (topic.to_owned(), entry.to_owned());
    for merge in memory["merges"].as_array().into_iter().flatten() {
        if merge["from"] != topic {
            continue;
        }
        let at = merge["source"]["related"]
            .as_array()?
            .iter()
            .position(|h| h["entry_id"] == id)?;
        let row = |key: &str| merge[key].as_array()?.iter().find(|row| row[0] == at);
        let moved = row("facts")
            .map(|row| &row[1])
            .or_else(|| row("shared").map(|row| &row[1]["entry_id"]))?;
        id = moved.as_str()?.to_owned();
        topic = merge["to"].as_str()?.to_owned();
    }
    Some((topic, id))
}
/// Record questions that a split moved out of a merge's destination. Undo
/// leaves them in the new topic instead of restoring a second copy.
pub(super) fn moved_out(memory: &mut Value, topic: &str, questions: &[Value]) {
    if questions.is_empty() {
        return;
    }
    for entry in memory
        .get_mut("merges")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter(|e| e["to"] == topic)
    {
        if !entry[MOVED_QUESTIONS].is_array() {
            entry[MOVED_QUESTIONS] = json!([]);
        }
        let list = entry[MOVED_QUESTIONS].as_array_mut().unwrap();
        list.extend_from_slice(questions);
    }
    questions.iter().for_each(|q| sides::part(memory, &q[0]));
}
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
            let intent = own_intent(q);
            renamed.push((std::mem::replace(&mut q.intent, intent.clone()), intent));
        }
    }
    for row in board
        .memory
        .get_mut("history")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter(|row| row["id"] == source)
    {
        if let Some((_, intent)) = renamed
            .iter()
            .find(|(old, _)| row["question_intent"] == *old)
        {
            row["question_intent"] = json!(intent);
        }
    }
}

/// An intent that no other question of the topic has.
fn own_intent(q: &store::SpokenQuestion) -> String {
    format!("{} · {}", q.intent, q.question_id)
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
/// the user has not edited away. A conclusion replaces a pending question, and
/// later words replace earlier ones. A deferral stands unless the answer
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
    !new.pending() && stands(new) && (old.pending() || !stands(old) || at(new) > at(old))
}

/// What a question holds, apart from positions that move with the transcript.
fn account(q: &store::SpokenQuestion) -> Value {
    let proof = q.answer.as_ref().map(|a| json!([a["turn_id"], a["quote"]]));
    json!([q.state, q.known, q.gaps, proof])
}
fn deferred(q: &store::SpokenQuestion) -> bool {
    q.state == store::AnswerState::Deferred
}
fn parked(topic: &Topic) -> bool {
    topic.questions.iter().any(deferred)
}
/// An automatic topic parked for a question is covered once that was answered
/// and nothing else there is deferred.
fn settle_parked(topic: &mut Topic, answered: bool) {
    if answered
        && matches!(topic.status, store::TopicStatus::Deferred)
        && topic.fields.get("manual") == Some(&json!(false))
        && !parked(topic)
    {
        topic.status = store::TopicStatus::Covered;
        topic.fields.insert("progress".into(), json!(topic.status));
    }
    conversation::sync_questions(topic);
}
fn copy_account(from: &store::SpokenQuestion, to: &mut store::SpokenQuestion) {
    to.state = from.state;
    to.known.clone_from(&from.known);
    to.gaps.clone_from(&from.gaps);
    to.answer.clone_from(&from.answer);
}

/// A merge folds these into one entry.
fn twins(a: &store::Highlight, b: &store::Highlight) -> bool {
    (a.turn_id, a.kind, &a.text) == (b.turn_id, b.kind, &b.text)
}

/// A topic numbers its entries in the order it records them.
fn number(entry: &Value) -> Option<u64> {
    entry.as_str()?.rsplit_once('-')?.1.parse().ok()
}

/// Older journals leave out a fact that both topics held. Name its entry while
/// the destination still has it, so a later split or correction can be
/// followed. Without one clear match Undo restores the saved copy.
pub(super) fn link_shared(board: &mut MeetingTopics) {
    let merges = journal(board);
    let mut links = Vec::new();
    for (n, entry) in merges.iter().enumerate() {
        if !entry["shared"].is_null() {
            continue;
        }
        let saved = |entry: &Value| serde_json::from_value::<Topic>(entry["source"].clone()).ok();
        // A destination that was merged later is in that merge's journal.
        let dest = match merges[n + 1..].iter().find(|e| e["from"] == entry["to"]) {
            Some(later) => saved(later),
            None => entry["to"]
                .as_str()
                .and_then(|id| index(board, id))
                .map(|at| board.topics[at].clone()),
        };
        let (Some(source), Some(dest)) = (saved(entry), dest) else {
            continue;
        };
        let moved = entry["facts"].as_array().map_or(&[][..], Vec::as_slice);
        // The destination held an entry before the merge only if its number is
        // lower than those this merge and later ones gave out.
        let first = merges[n..]
            .iter()
            .filter(|e| e["to"] == entry["to"])
            .filter_map(|e| e["facts"].as_array())
            .flatten()
            .filter_map(|row| number(&row[1]))
            .min();
        let held = |h: &store::Highlight| {
            !h.entry_id.is_empty()
                && first.is_none_or(|first| number(&json!(h.entry_id)).is_some_and(|n| n < first))
        };
        let mut shared = Vec::new();
        for (i, fact) in source.related.iter().enumerate() {
            if moved.iter().any(|row| row[0] == i) {
                continue;
            }
            // An older merge also folded the source's own repeated entries into
            // the first one it moved.
            let folded = moved.iter().find_map(|row| {
                let mut twin = source.related.get(row[0].as_u64()? as usize)?.clone();
                twin.entry_id = row[1].as_str()?.to_owned();
                twins(&twin, fact).then_some(twin)
            });
            let mut matches = dest.related.iter().filter(|h| held(h) && twins(h, fact));
            if let Some(twin) = &folded {
                shared.push(json!([i, twin]));
            } else if let (Some(twin), None) = (matches.next(), matches.next()) {
                shared.push(json!([i, twin]));
            }
        }
        links.push((n, shared));
    }
    for (n, shared) in links {
        board.memory["merges"][n]["shared"] = json!(shared);
    }
    trace_older(board);
    sides::adopt(board);
}

/// Whether a timeline row is the source of this reading.
pub(super) fn cites(h: &store::Highlight, row: &Value) -> bool {
    row["turn_id"] == h.turn_id && row["quote"] == h.quote
}
fn cited(topic: &Topic, row: &Value) -> bool {
    topic
        .related
        .iter()
        .flat_map(|h| std::iter::once(h).chain(&h.superseded))
        .any(|h| cites(h, row))
}

/// Links a timeline row to the saved rows of merged topics, each as the topic,
/// its row number and whether the merge brought the row. A later edit can
/// change the quote, so the quote cannot tell whose row it was.
const ORIGIN: &str = "merged_from";
const TRACED: &str = "traced";
fn same_source(a: &Value, b: &Value) -> bool {
    a["turn_id"] == b["turn_id"] && a["quote"] == b["quote"]
}
fn unlink(row: &mut Value) -> Vec<Value> {
    match row.as_object_mut().and_then(|row| row.remove(ORIGIN)) {
        Some(Value::Array(links)) => links,
        _ => Vec::new(),
    }
}
/// A citation for another topic. Replaced wording that an older version listed
/// on the row belongs to the topic that had it.
fn plain(row: &Value) -> Value {
    let mut row = row.clone();
    unlink(&mut row);
    if let Some(fields) = row.as_object_mut() {
        fields.remove("revisions");
    }
    row
}
/// The rows that facts of the source cite now, each with the saved row that the
/// fact cited before the merge.
fn requoted(entry: &Value, related: &[store::Highlight], rows: &[Value]) -> Vec<(Value, Value)> {
    let saved = serde_json::from_value::<Vec<store::Highlight>>(entry["source"]["related"].clone());
    let saved = saved.unwrap_or_default();
    let pairs = |key: &str| entry[key].as_array().into_iter().flatten();
    pairs("facts")
        .map(|pair| (&pair[0], &pair[1]))
        .chain(pairs("shared").map(|pair| (&pair[0], &pair[1]["entry_id"])))
        .filter_map(|(at, id)| {
            let old = saved.get(at.as_u64()? as usize)?;
            let now = related.iter().find(|h| *id == h.entry_id)?;
            // An older version listed replaced wording on the old row. Then
            // the new row is another statement, not a new quote of this one.
            let replaced = rows.iter().any(|row| {
                cites(old, row)
                    && revisions(row).iter().any(|text| *text == old.text)
                    && old.text != now.text
            });
            let row = |h: &store::Highlight| json!({"turn_id":h.turn_id,"quote":h.quote});
            (!replaced && !cites(old, &row(now))).then(|| (row(old), row(now)))
        })
        .collect()
}
fn revisions(row: &Value) -> &[Value] {
    row["revisions"].as_array().map_or(&[], Vec::as_slice)
}
fn link(row: &mut Value, from: &str, at: Option<usize>, new: bool) {
    let mut links = unlink(row);
    links.push(json!([from, at, new]));
    row[ORIGIN] = json!(links);
}
fn trace(entry: &Value, related: &[store::Highlight], rows: &mut [Value]) {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let (saved, brought) = (list(&entry["source"]["timeline"]), list(&entry["evidence"]));
    let (moved, texts) = (list(&entry["facts"]), list(&entry["source"]["related"]));
    // The quote can have changed before an older meeting was linked.
    let requoted = requoted(entry, related, rows);
    let quotes = |row: &Value| {
        let mut quotes = vec![row.clone()];
        for (old, now) in &requoted {
            if same_source(old, row) {
                let first = usize::from(old["turn_id"] != now["turn_id"]);
                quotes.insert(first, now.clone());
            }
        }
        quotes
    };
    let (live, own): (Vec<_>, Vec<_>) = related
        .iter()
        .partition(|h| moved.iter().any(|pair| pair[1] == h.entry_id));
    let cited = |facts: &[&store::Highlight], row: &Value| facts.iter().any(|h| cites(h, row));
    // The destination's own facts keep their row, which comes before the rows
    // that a merge added. A row of another merge is not free either.
    let mut free = (0..rows.len())
        .filter(|&i| {
            let row = &rows[i];
            let twin = |v: &Value| same_source(v, row);
            let only = !rows[i + 1..].iter().any(twin);
            let kept =
                cited(&own, row) && !rows[..i].iter().any(twin) && !(only && cited(&live, row));
            !kept && !links(row).iter().any(|link| link[2] == true)
        })
        .collect::<Vec<_>>();
    let mut linked = Vec::new();
    for row in &brought {
        let quotes = quotes(row);
        let find = |fits: &dyn Fn(&Value) -> bool| {
            quotes.iter().find_map(|quote| {
                let mut found = free.iter().rev();
                found.find(|&&i| same_source(&rows[i], quote) && fits(&rows[i]))
            })
        };
        let same = |v: &Value| revisions(v) == revisions(row);
        // An older version added replaced wording to a row. It has to be that
        // of the source's fact, unless the fact still cites the row.
        let extended = |v: &Value| {
            let added = revisions(v).strip_prefix(revisions(row));
            added
                .and_then(<[Value]>::first)
                .is_some_and(|text| cited(&live, v) || texts.iter().any(|h| h["text"] == *text))
        };
        let found = find(&same).or_else(|| find(&extended)).or_else(|| {
            // No fact leads to this row, but its own older wording can.
            let mut found = free.iter().filter(|&&i| {
                let v = &rows[i];
                v["turn_id"] == row["turn_id"] && (same(v) || extended(v))
            });
            let only = found.next().filter(|_| !revisions(row).is_empty());
            only.filter(|_| found.next().is_none())
        });
        if let Some(found) = found.copied() {
            free.retain(|&i| i != found);
            let at = saved.iter().position(|v| same_source(v, row));
            linked.push((found, at, true));
        }
    }
    for (at, row) in saved.iter().enumerate() {
        if linked.iter().any(|(_, n, _)| *n == Some(at)) {
            continue;
        }
        // An older merge joined two rows of the source that cite the same words.
        let joined = brought.iter().any(|v| same_source(v, row));
        let found = std::iter::once(row).chain(&quotes(row)).find_map(|quote| {
            rows.iter().enumerate().position(|(i, v)| {
                let new = linked.iter().any(|(n, _, new)| *n == i && *new);
                same_source(v, quote) && new == joined
            })
        });
        linked.extend(found.map(|found| (found, Some(at), false)));
    }
    let from = entry["from"].as_str().unwrap_or_default();
    for (found, at, new) in linked {
        link(&mut rows[found], from, at, new);
    }
}
/// Link the rows of merges that an older version saved.
fn trace_older(board: &mut MeetingTopics) {
    for n in 0..journal(board).len() {
        let merges = journal(board);
        let entry = merges[n].clone();
        if entry[TRACED] == true {
            continue;
        }
        // A destination that was merged later is in that merge's journal.
        let later = (n + 1..merges.len()).find(|&i| merges[i]["from"] == entry["to"]);
        let at = entry["to"].as_str().and_then(|id| index(board, id));
        let found = match (later, at) {
            (Some(later), _) => {
                let dest = &mut board.memory["merges"][later]["source"];
                let related = serde_json::from_value(dest["related"].clone()).unwrap_or_default();
                dest.get_mut("timeline").map(|rows| (related, rows))
            }
            (None, Some(at)) => {
                let dest = &mut board.topics[at];
                let rows = dest.fields.get_mut("timeline");
                rows.map(|rows| (dest.related.clone(), rows))
            }
            _ => None,
        };
        if let Some((related, rows)) = found
            && let Some(rows) = rows.as_array_mut()
        {
            trace(&entry, &related, rows);
        }
        board.memory["merges"][n][TRACED] = json!(true);
    }
}

fn links(row: &Value) -> Vec<Value> {
    row[ORIGIN].as_array().cloned().unwrap_or_default()
}
/// The topics that recorded this entry, followed through every earlier merge.
/// A fact that two topics shared has both.
fn origins(merges: &[Value], topic: &str, entry: &str) -> Vec<String> {
    let mut origins = vec![topic.to_owned()];
    for (n, merge) in merges.iter().enumerate() {
        if merge["to"] != topic || entry.is_empty() {
            continue;
        }
        let rows = |key: &str| merge[key].as_array().into_iter().flatten();
        let from = merge["from"].as_str().unwrap_or_default();
        let before = |at: &Value| {
            let fact = &merge["source"]["related"][at.as_u64().unwrap_or_default() as usize];
            self::origins(
                &merges[..n],
                from,
                fact["entry_id"].as_str().unwrap_or_default(),
            )
        };
        if let Some(pair) = rows("facts").find(|pair| pair[1] == entry) {
            return before(&pair[0]);
        }
        if rows("questions").any(|q| q["question_id"] == entry) {
            return self::origins(&merges[..n], from, entry);
        }
        for pair in rows("shared").filter(|pair| pair[1]["entry_id"] == entry) {
            // One of the topics can have withdrawn its copy since.
            let [ours, theirs] = sides::copies(pair).map_or([true; 2], |c| c.map(|h| h.is_some()));
            if !ours {
                origins.clear();
            }
            if theirs {
                origins.extend(before(&pair[0]));
            }
        }
    }
    origins
}
/// The topics that listed this row, each with its older wording. The first is
/// the one whose row it is.
fn listings(merges: &[Value], topic: &str, row: &Value) -> Vec<(String, Value)> {
    let (brought, joined): (Vec<_>, Vec<_>) =
        links(row).into_iter().partition(|link| link[2] == true);
    let mut listings = Vec::new();
    if brought.is_empty() {
        listings.push((topic.to_owned(), row["revisions"].clone()));
    }
    for link in brought.iter().chain(&joined) {
        let from = link[0].as_str().unwrap_or_default();
        let merge = merges
            .iter()
            .rposition(|m| m["from"] == from && m["to"] == topic);
        let saved = merge.and_then(|n| {
            let at = link[1].as_u64()? as usize;
            Some((n, merges[n]["source"]["timeline"].get(at)?))
        });
        match saved {
            Some((n, saved)) => listings.extend(self::listings(&merges[..n], from, saved)),
            None => listings.push((from.to_owned(), row["revisions"].clone())),
        }
    }
    listings
}
/// The timeline of entries that a split takes out of `topic`. Two topics can
/// cite the same words, so each entry takes the row of the topic it came from.
pub(super) fn split_rows(memory: &Value, topic: &Topic, target: &Topic) -> Vec<Value> {
    let id = topic_key(topic);
    let merges = memory["merges"].as_array().map_or(&[][..], Vec::as_slice);
    let list = topic.fields.get("timeline").and_then(Value::as_array);
    let rows = list.map_or(&[][..], Vec::as_slice);
    let last = topic.fields.get("evidence");
    let last = last.filter(|row| !rows.iter().any(|v| same_source(v, row)));
    let facts = target
        .related
        .iter()
        .map(|h| (h, origins(merges, &id, &h.entry_id)))
        .collect::<Vec<_>>();
    let questions = target
        .questions
        .iter()
        .map(|q| (q, origins(merges, &id, &q.question_id)))
        .collect::<Vec<_>>();
    let mut timeline: Vec<Value> = Vec::new();
    for row in rows.iter().chain(last) {
        let facts = facts.iter().filter(|(h, _)| {
            let mut readings = std::iter::once(*h).chain(&h.superseded);
            readings.any(|h| cites(h, row))
        });
        let questions = questions.iter().filter(|(q, _)| {
            let mut sources = q.sources.iter().chain(&q.answer);
            sources.any(|proof| row["turn_id"] == proof["turn_id"])
        });
        let origins = facts
            .map(|(_, origins)| origins)
            .chain(questions.map(|(_, origins)| origins))
            .collect::<Vec<_>>();
        if origins.is_empty() {
            continue;
        }
        let wanted = |topic: &String| origins.iter().any(|list| list.contains(topic));
        let belongs = |row: &Value| wanted(&listings(merges, &id, row)[0].0);
        // A merge can have joined the row of the entry's topic to this one.
        let own = |row: &Value| {
            let mut listings = listings(merges, &id, row).into_iter();
            let own = listings.find(|(topic, listed)| wanted(topic) && listed.is_array());
            own.map(|(_, listed)| listed)
        };
        let mut copy = row.clone();
        // Undo of an earlier merge returns rows only to the topics it joined.
        unlink(&mut copy);
        if !belongs(row) {
            let better = |v: &Value| belongs(v) || own(row).is_none() && own(v).is_some();
            if rows.iter().any(|v| same_source(v, row) && better(v))
                || timeline.iter().any(|v| same_source(v, row))
            {
                continue;
            }
            // Only another topic's row cites these words. Take the wording that
            // the entry's own topic listed for them, if any.
            copy = plain(row);
            if let Some(own) = own(row) {
                copy["revisions"] = own;
            }
        }
        if !timeline.contains(&copy) {
            timeline.push(copy);
        }
    }
    timeline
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

pub(super) fn combine(board: &mut MeetingTopics, from: &str, to: &str) -> Result<()> {
    let pos = index(board, from)
        .filter(|_| from != to && index(board, to).is_some())
        .ok_or_else(unavailable)?;
    agent_tools::ensure_ids(board);
    let at = index(board, to).ok_or_else(unavailable)?;
    separate_intents(board, pos, at);
    let source = board.topics.remove(pos);
    let at = index(board, to).ok_or_else(unavailable)?;
    let dest = &mut board.topics[at];
    let target = sides::own_account(dest);
    let mut facts = Vec::new();
    let mut questions = Vec::new();
    let mut aliases = Vec::new();
    let mut imported = Vec::new();
    let mut evidence = Vec::new();
    let mut counter = dest
        .fields
        .get("next_entry")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let mut shared = Vec::new();
    let order = [&source, &*dest]
        .into_iter()
        .filter_map(|t| t.fields.get("timeline")?.as_array())
        .flatten()
        .filter_map(|v| Some((v["turn_id"].as_u64()?, v["index"].as_u64()?)))
        .collect::<BTreeMap<_, _>>();
    for q in &source.questions {
        if let Some(same) = dest
            .questions
            .iter_mut()
            .find(|v| (!q.intent.is_empty() && q.intent == v.intent) || v.text == q.text)
        {
            // The folded question stays reachable by its own ID.
            if q.question_id != same.question_id {
                aliases.push((q.question_id.clone(), same.question_id.clone()));
            }
            if replaces(q, same) {
                let before = json!(same);
                copy_account(q, same);
                imported.push(json!({"before":before,"account":account(same)}));
            }
            continue;
        }
        questions.push(json!(q));
        dest.questions.push(q.clone());
    }
    // An action stays apart from an equal one that follows up another question.
    let follows = |h: &store::Highlight| {
        let folded = aliases.iter().find(|(id, _)| *id == h.follow_up);
        folded.map_or_else(|| h.follow_up.clone(), |(_, same)| same.clone())
    };
    let mut own = (0..dest.related.len()).collect::<Vec<_>>();
    for (i, h) in source.related.iter().enumerate() {
        // Both topics hold this fact. Keep one with the history of both. It
        // pairs with one source entry, so Undo can tell the histories apart.
        let same = |v: &store::Highlight| twins(v, h) && follows(v) == follows(h);
        if let Some(at) = own.iter().position(|&n| same(&dest.related[n])) {
            let twin = &mut dest.related[own.remove(at)];
            shared.push(json!([i, twin, {"to":twin,"from":h}]));
            join_history(&mut twin.superseded, &h.superseded, &order);
            continue;
        }
        let mut copy = h.clone();
        loop {
            let key = format!("e{}-{counter}", h.turn_id);
            counter += 1;
            if !dest.related.iter().any(|v| v.entry_id == key) {
                copy.entry_id = key;
                break;
            }
        }
        if copy.kind == store::Kind::Action {
            dest.fields.entry("task_origins").or_insert(json!({}))[&copy.entry_id] =
                json!(tasks::task_id(&source, h, i));
        }
        facts.push(json!([i, copy.entry_id]));
        dest.related.push(copy);
    }
    dest.fields.insert("next_entry".into(), json!(counter));
    let timeline = dest
        .fields
        .entry("timeline")
        .or_insert(json!([]))
        .as_array_mut()
        .ok_or_else(unavailable)?;
    // Rows of the source stay apart even if they cite the same words now. They
    // can belong to different topics that were merged into it.
    let held = timeline.len();
    let rows = source.fields.get("timeline").and_then(Value::as_array);
    let rows = rows.into_iter().flatten().enumerate();
    let last = ["evidence", "asked", "question"];
    let last = last.into_iter().filter_map(|key| source.fields.get(key));
    for (at, item) in rows
        .map(|(at, item)| (Some(at), item))
        .chain(last.map(|item| (None, item)))
    {
        if !item.is_object() {
            continue;
        }
        let known = if at.is_some() { held } else { timeline.len() };
        let mut known = timeline[..known].iter_mut();
        if let Some(row) = known.find(|v| same_source(v, item)) {
            if at.is_some() {
                link(row, from, at, false);
            }
            continue;
        }
        let mut item = item.clone();
        unlink(&mut item);
        evidence.push(item.clone());
        link(&mut item, from, at, true);
        timeline.push(item);
    }
    timeline.sort_by_key(|v| v["index"].as_u64());
    let old_status = json!(dest.status);
    let old_progress = dest.fields.get("progress").cloned();
    // An answer that came with the source can settle what parked this topic.
    let answered = imported
        .iter()
        .any(|row| row["before"]["state"] == "deferred");
    settle_parked(dest, answered);
    let merged_status = json!(dest.status);
    let reopened = merged_status != old_status;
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
        "from":from,"to":to,"source":source,"pos":pos,"facts":facts,"shared":shared,"questions":questions,
        "evidence":evidence,"linked":linked,"completed":completed,"pins":moved_pins,"imported":imported,"reopened":reopened,sides::STATUS:merged_status,"status":old_status,"progress":old_progress,
        sides::TARGET:target,TRACED:true
    }));
    board.memory["merge_offer"] = Value::Null;
    tasks::sync_follow_ups(board);
    Ok(())
}

pub(super) fn undo(board: &mut MeetingTopics, rows: &[store::TranscriptTurn]) -> Result<()> {
    trace_older(board);
    sides::adopt(board);
    let entry = board
        .memory
        .get_mut("merges")
        .and_then(Value::as_array_mut)
        .and_then(Vec::pop)
        .ok_or_else(unavailable)?;
    let mut source: Topic =
        serde_json::from_value(entry["source"].clone()).map_err(|e| e.to_string())?;
    let from = topic_key(&source);
    let parked_for = source
        .questions
        .iter()
        .filter(|q| deferred(q))
        .map(|q| q.question_id.clone())
        .collect::<Vec<_>>();
    let at = index(board, entry["to"].as_str().ok_or_else(unavailable)?).ok_or_else(unavailable)?;
    if index(board, &from).is_some() {
        return Err(unavailable());
    }
    // Take back the accounts that came with the source, unless they changed.
    let mut revised = false;
    for row in entry["imported"].as_array().into_iter().flatten() {
        let mut restored = false;
        let before: store::SpokenQuestion =
            serde_json::from_value(row["before"].clone()).map_err(|e| e.to_string())?;
        for (i, topic) in board.topics.iter_mut().enumerate() {
            let Some(q) = topic
                .questions
                .iter_mut()
                .find(|q| q.question_id == before.question_id && account(q) == row["account"])
            else {
                continue;
            };
            copy_account(&before, q);
            restored = true;
            // The target gets its own status back below.
            if i != at {
                conversation::sync_questions(topic);
            }
        }
        revised |= !restored;
    }
    let dest = &mut board.topics[at];
    if entry["new_title"] == dest.title
        && let Some(previous) = entry["previous_title"].as_str()
    {
        dest.title = previous.to_owned();
    }
    // A fact that left the destination was split off or withdrawn there. The
    // saved copy must not bring it back.
    let mut gone = Vec::new();
    let mut replaced = false;
    // A shared fact stays in both topics. A change made while they were merged
    // applies to both, and each keeps only the history it had.
    // An older merge can have folded it into an entry that leaves below.
    for row in entry["shared"].as_array().into_iter().flatten() {
        let Some(i) = row[0].as_u64().map(|n| n as usize) else {
            continue;
        };
        let before: store::Highlight =
            serde_json::from_value(row[1].clone()).map_err(|e| e.to_string())?;
        // Entries saved before they had IDs cannot be followed.
        let Some(original) = source
            .related
            .get_mut(i)
            .filter(|_| !before.entry_id.is_empty())
        else {
            continue;
        };
        let Some(at) = dest
            .related
            .iter()
            .position(|h| h.entry_id == before.entry_id)
        else {
            gone.push(i);
            continue;
        };
        if let Some([ours, theirs]) = sides::copies(row) {
            match theirs {
                Some(mut copy) => {
                    copy.entry_id.clone_from(&original.entry_id);
                    *original = copy;
                }
                None => gone.push(i),
            }
            match ours {
                Some(copy) => dest.related[at] = copy,
                None => drop(dest.related.remove(at)),
            }
            continue;
        }
        // An older merge left no copies. Tell them apart by their readings.
        let only = |a: &store::Highlight, b: &store::Highlight| {
            a.superseded
                .iter()
                .filter(|h| !b.superseded.iter().any(|other| other.same_reading(h)))
                .cloned()
                .collect::<Vec<_>>()
        };
        let (ours, theirs) = (only(&before, original), only(original, &before));
        // Each copy of an action follows up its own topic's question, unless
        // the link changed while the topics were merged.
        let own = original.follow_up.clone();
        let follows = |h: &store::Highlight| {
            if h.follow_up == before.follow_up {
                own.clone()
            } else {
                h.follow_up.clone()
            }
        };
        let fact = &mut dest.related[at];
        if !fact.same_reading(&before) {
            let mut copy = fact.clone();
            if copy.disown(&ours, rows) {
                // The topics can cite, assign or date the shared fact differently.
                if let Some(old) = copy.superseded.iter_mut().find(|h| h.same_reading(&before)) {
                    let follow_up = follows(old);
                    *old = original.clone();
                    old.superseded.clear();
                    old.follow_up = follow_up;
                }
                copy.entry_id.clone_from(&original.entry_id);
                copy.follow_up = follows(&copy);
                replaced |= !copy.restates(original);
                *original = copy;
            } else {
                gone.push(i);
            }
        } else {
            original.follow_up = follows(fact);
        }
        if !fact.disown(&theirs, rows) {
            dest.related.remove(at);
        }
    }
    for key in entry["facts"].as_array().into_iter().flatten() {
        if let Some(i) = dest.related.iter().position(|h| key[1] == h.entry_id) {
            let mut fact = dest.related.remove(i);
            if let Some(map) = dest
                .fields
                .get_mut("task_origins")
                .and_then(Value::as_object_mut)
            {
                map.remove(&fact.entry_id);
            }
            if let Some(original) = key[0]
                .as_u64()
                .and_then(|n| source.related.get_mut(n as usize))
            {
                fact.entry_id.clone_from(&original.entry_id);
                replaced |= !fact.restates(original);
                *original = fact;
            }
        } else {
            gone.extend(key[0].as_u64().map(|n| n as usize));
        }
    }
    // The saved summary describes the reading from before the merge. It outlives
    // the entry of a question that a split moved.
    let facts = entry["facts"].as_array().into_iter().flatten();
    let moved = facts.filter(|key| key[2] == true).count();
    if replaced || gone.len() > moved {
        source.fields.remove("summary");
    }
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
            if let Some(old) = source.questions.iter_mut().find(|v| json!(v) == *q) {
                *old = current;
            }
        }
    }
    // Earlier versions lent an unnumbered question the source's ID. It gets
    // its own one later.
    for q in &mut dest.questions {
        if listed(&entry["adopted"], &q.question_id) {
            q.question_id.clear();
        }
    }
    let left = |q: &store::SpokenQuestion| {
        entry[MOVED_QUESTIONS]
            .as_array()
            .into_iter()
            .flatten()
            .any(|row| row[0] == q.question_id || q.question_id.is_empty() && row[1] == q.text)
    };
    let (elsewhere, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut source.questions)
        .into_iter()
        .partition(left);
    source.questions = rest;
    let elsewhere = elsewhere.iter().map(asked).collect::<Vec<_>>();
    let mut at = 0..;
    source
        .related
        .retain(|_| at.next().is_some_and(|i| !gone.contains(&i)));
    let answered = source
        .questions
        .iter()
        .any(|q| !q.pending() && !deferred(q) && parked_for.contains(&q.question_id));
    settle_parked(&mut source, answered);
    // A fact corrected during the merge keeps its new citations. The destination
    // gives back the source's rows that its own facts do not cite.
    if let Some(Value::Array(rows)) = dest.fields.remove("timeline") {
        let mut own = source.fields.remove("timeline").unwrap_or(json!([]));
        let mut kept = Vec::new();
        let mut imported = Vec::new();
        for mut row in rows {
            let links = unlink(&mut row);
            let (mine, rest): (Vec<_>, Vec<_>) = links.into_iter().partition(|v| v[0] == from);
            for link in &mine {
                // A new quote of the source's fact also applies to its saved
                // row. Everything else on that row stays as the topic had it.
                if let Some(saved) = link[1].as_u64().and_then(|n| own.get_mut(n as usize))
                    && !saved.is_null()
                    && cited(&source, &row)
                    && !cited(&source, saved)
                {
                    let links = unlink(saved);
                    let listed = saved["revisions"].take();
                    *saved = plain(&row);
                    if !links.is_empty() {
                        saved[ORIGIN] = json!(links);
                    }
                    if listed.is_array() {
                        saved["revisions"] = listed;
                    }
                }
            }
            if mine.iter().any(|link| link[2] == true) {
                imported.push(row);
                continue;
            }
            if !rest.is_empty() {
                row[ORIGIN] = json!(rest);
            }
            kept.push(row);
        }
        let holds = |list: &[Value], row: &Value| list.iter().any(|v| same_source(v, row));
        if let Some(own) = own.as_array_mut() {
            // A row that the source withdrew left a gap.
            own.retain(|row| !row.is_null());
            let saved = own.len();
            for row in kept.iter().chain(&imported) {
                if cited(&source, row) && !holds(own, row) {
                    own.push(plain(row));
                }
            }
            if own.len() > saved || !own.is_sorted_by_key(|v| v["index"].as_u64()) {
                own.sort_by_key(|v| v["index"].as_u64());
            }
        }
        if own != json!([]) {
            source.fields.insert("timeline".into(), own);
        }
        let before = kept.len();
        for row in &imported {
            if cited(dest, row) && !holds(&kept, row) {
                kept.push(plain(row));
            }
        }
        if kept.len() > before {
            kept.sort_by_key(|v| v["index"].as_u64());
        }
        dest.fields.insert("timeline".into(), json!(kept));
    }
    sides::restore(dest, &entry);
    // A revised account stays here and can settle what parked the topic.
    settle_parked(dest, revised);
    let own = &entry[sides::TARGET];
    sides::progress(dest, &own["status"], &own["progress"]);
    let saved = &entry["source"];
    sides::progress(&mut source, &saved["status"], &saved["progress"]);
    // The restored questions answer to their own IDs again.
    if let Some(aliases) = board
        .memory
        .get_mut("question_aliases")
        .and_then(Value::as_object_mut)
    {
        for q in &source.questions {
            aliases.remove(&q.question_id);
        }
    }
    sides::prune_aliases(&mut board.memory);
    let pos = entry["pos"].as_u64().unwrap_or_default() as usize;
    board.topics.insert(pos.min(board.topics.len()), source);
    // An older merge into this topic refers to the same questions.
    moved_out(&mut board.memory, &from, &elsewhere);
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
    tasks::sync_follow_ups(board);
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
            undo(&mut next, &self.turns)?;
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
        undo(&mut board, &[]).unwrap();
        assert_eq!(board.topics[0].questions[0].known, "Two cups");
        assert!(board.topics[1].questions.is_empty());
        assert_eq!(
            board.topics[1].fields["timeline"].as_array().unwrap().len(),
            1
        );
        assert_eq!(board.topics[1].fields["timeline"][0]["turn_id"], 8);
        assert_eq!(board.memory["pins"][0]["id"], "src");
    }

    /// Two topics, each with a question deferred at turn 2 and its follow-up.
    /// An answer comes at turn 3.
    fn pair(questions: [(&str, bool); 2]) -> store::MeetingTopics {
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
        super::tasks::sync_follow_ups(&mut board);
        board
    }
    fn done(board: &store::MeetingTopics) -> [bool; 2] {
        ["a/e2-0", "b/e2-0"].map(|id| {
            let rows = super::tasks::context(board);
            rows.iter().find(|r| r["id"] == id).unwrap()["outcome"] == "completed"
        })
    }
    const DIRECTIONS: [(&str, &str); 2] = [("a", "b"), ("b", "a")];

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
            board = serde_json::from_value(json!(board)).unwrap();
            undo(&mut board, &[]).unwrap();
            assert_eq!(done(&board), [false, true]);
            for (id, status) in [("a", "deferred"), ("b", "covered")] {
                let at = super::index(&board, id).unwrap();
                assert_eq!(json!(board.topics[at].status), status);
                assert_eq!(board.topics[at].questions.len(), 1);
            }
        }
    }

    #[test]
    fn undo_takes_back_an_answer_that_came_with_the_merge() {
        for (from, to) in DIRECTIONS {
            for revised in [false, true] {
                let mut board = pair([("Who owns it?", false), ("Who owns it?", true)]);
                let before = json!(board.topics);
                combine(&mut board, from, to).unwrap();
                // One question, answered for both follow-ups.
                assert_eq!(board.topics[0].questions.len(), 1);
                assert_eq!(
                    board.topics[0].questions[0].state,
                    store::AnswerState::Answered
                );
                assert_eq!(json!(board.topics[0].status), "covered");
                assert_eq!(done(&board), [true, true]);
                board = serde_json::from_value(json!(board)).unwrap();
                if revised {
                    // Only an answer that the merge brought can stay behind.
                    board.topics[0].questions[0].known = "Maria and Ben".into();
                }
                undo(&mut board, &[]).unwrap();
                let at = super::index(&board, to).unwrap();
                if revised {
                    // A later account belongs to the target.
                    assert_eq!(board.topics[at].questions[0].known, "Maria and Ben");
                    assert_eq!(json!(board.topics[at].status), "covered");
                    assert_eq!(
                        done(&board),
                        if to == "a" {
                            [true, true]
                        } else {
                            [false, true]
                        }
                    );
                    continue;
                }
                assert_eq!(done(&board), [false, true]);
                for id in ["a", "b"] {
                    let now = json!(board.topics[super::index(&board, id).unwrap()]);
                    let old = before
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|t| t["id"] == id)
                        .unwrap();
                    assert_eq!(now["questions"], old["questions"]);
                    assert_eq!(now["status"], old["status"]);
                }
            }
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
            let before = json!(board.topics);
            combine(&mut board, from, to).unwrap();
            let topic = &board.topics[0];
            assert_eq!(topic.questions.len(), 1);
            assert_eq!(topic.questions[0].state, store::AnswerState::Deferred);
            assert_eq!(json!(topic.status), "deferred");
            assert_eq!(done(&board), [false, false]);
            board = serde_json::from_value(json!(board)).unwrap();
            undo(&mut board, &[]).unwrap();
            assert_eq!(done(&board), [false, true]);
            for old in before.as_array().unwrap() {
                let at = super::index(&board, old["id"].as_str().unwrap()).unwrap();
                let now = json!(board.topics[at]);
                assert_eq!(now["questions"], old["questions"]);
                assert_eq!(now["status"], old["status"]);
            }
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
                super::tasks::sync_follow_ups(&mut board);
                let before = json!(board.topics);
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
                board = serde_json::from_value(json!(board)).unwrap();
                undo(&mut board, &[]).unwrap();
                assert_eq!(done(&board), [answered, false]);
                for old in before.as_array().unwrap() {
                    let at = super::index(&board, old["id"].as_str().unwrap()).unwrap();
                    let now = json!(board.topics[at]);
                    assert_eq!(now["questions"], old["questions"]);
                    assert_eq!(now["status"], old["status"]);
                }
            }
        }
    }
}
