//! While topics are merged the journal keeps both sides of each merge current.
//! A change belongs to the topics that hold its entry, so Undo returns to each
//! what it would have recorded alone.
use super::{ORIGIN, cites, links, same_source, store, twins, unlink};
use serde_json::{Value, json};
use store::{AnswerState, Highlight, SpokenQuestion, Topic, TopicStatus};

/// The destination's own account from before the merge, without its entries.
pub(super) const TARGET: &str = "target";
/// The status that the merge and later answers gave the merged topic.
pub(super) const STATUS: &str = "merged_status";
/// What an account says about the topic's questions, apart from the status.
const ACCOUNT: [&str; 7] = [
    "kind", "evidence", "known", "gaps", "intent", "question", "asked",
];

/// Who holds an entry of a topic: the topic itself or those merged into it,
/// each by the number of its merge.
#[derive(Clone, Default)]
pub(in crate::desktop) struct Holders {
    own: bool,
    from: Vec<(usize, Holders)>,
}

impl Holders {
    pub fn own() -> Self {
        Self::default().or_own()
    }
    pub fn any(&self) -> bool {
        self.own || !self.from.is_empty()
    }
    fn of(&self, merge: usize) -> Self {
        let found = self.from.iter().find(|(n, _)| *n == merge);
        found.map(|(_, h)| h.clone()).unwrap_or_default()
    }
    pub fn add(&mut self, other: Self) {
        self.own |= other.own;
        for (n, theirs) in other.from {
            match self.from.iter_mut().find(|(m, _)| *m == n) {
                Some((_, ours)) => ours.add(theirs),
                None => self.from.push((n, theirs)),
            }
        }
    }
    /// Whether a merge left it in the topic that it merged into.
    fn before(&self, merge: usize) -> bool {
        self.own || self.from.iter().any(|(n, _)| *n < merge)
    }
    /// What no other topic is known to hold is the topic's own.
    pub fn or_own(mut self) -> Self {
        self.own |= !self.any();
        self
    }
}

fn journal(memory: &Value) -> &[Value] {
    memory["merges"].as_array().map_or(&[], Vec::as_slice)
}
fn journal_mut(memory: &mut Value) -> &mut [Value] {
    let merges = memory.get_mut("merges").and_then(Value::as_array_mut);
    merges.map_or(&mut [], Vec::as_mut_slice)
}
fn from(merge: &Value) -> String {
    merge["from"].as_str().unwrap_or_default().to_owned()
}
fn pair<'a>(merge: &'a Value, key: &str, id: &str) -> Option<(usize, &'a Value)> {
    let pairs = merge[key].as_array()?;
    let at = pairs.iter().position(|pair| {
        !id.is_empty() && (pair[1] == id || pair[1].is_object() && pair[1]["entry_id"] == id)
    })?;
    Some((at, &pairs[at]))
}
fn saved_id(merge: &Value, at: &Value) -> String {
    let at = at.as_u64().unwrap_or_default() as usize;
    let id = merge["source"]["related"][at]["entry_id"].as_str();
    id.unwrap_or_default().to_owned()
}

/// Both topics' copies of a fact that they share, each with its own source,
/// owner and history. None withdrew its copy. Older merges kept no copies.
pub(super) fn copies(pair: &Value) -> Option<[Option<Highlight>; 2]> {
    let copies = pair[2].as_object()?;
    Some(["to", "from"].map(|side| serde_json::from_value(copies.get(side)?.clone()).ok()))
}

fn fact_holders(
    merges: &[Value],
    topic: &str,
    fact: &Highlight,
    holds: &dyn Fn(&Highlight) -> bool,
) -> Holders {
    let mut own = Some(fact.clone());
    let mut holders = Holders::default();
    for (n, merge) in merges.iter().enumerate().rev() {
        let Some(fact) = own.clone().filter(|_| merge["to"] == topic) else {
            continue;
        };
        let mut theirs = |at: &Value, mut copy: Highlight| {
            copy.entry_id = saved_id(merge, at);
            let theirs = fact_holders(&merges[..n], &from(merge), &copy, holds);
            if theirs.any() {
                holders.from.push((n, theirs));
            }
        };
        if let Some((_, pair)) = pair(merge, "facts", &fact.entry_id) {
            theirs(&pair[0], fact);
            own = None;
        } else if let Some((_, pair)) = pair(merge, "shared", &fact.entry_id) {
            if let Some([to, from]) = copies(pair) {
                own = to;
                if let Some(copy) = from {
                    theirs(&pair[0], copy);
                }
            } else {
                theirs(&pair[0], fact);
            }
        }
    }
    holders.own = own.is_some_and(|h| holds(&h));
    holders
}

/// The topics in which this reading of a fact applies.
pub(in crate::desktop) fn fact(memory: &Value, topic: &str, fact: &Highlight) -> Holders {
    fact_holders(journal(memory), topic, fact, &|h| twins(h, fact)).or_own()
}
/// The words that topics cite for this reading, each with the topics whose
/// citation moves. Topics can share a fact and cite different words for it.
pub(in crate::desktop) fn quoted(
    memory: &Value,
    topic: &str,
    fact: &Highlight,
    moves: &dyn Fn(&Highlight) -> bool,
) -> Vec<(String, Holders)> {
    let quotes = std::cell::RefCell::new(vec![fact.quote.clone()]);
    fact_holders(journal(memory), topic, fact, &|h| {
        let mut quotes = quotes.borrow_mut();
        if twins(h, fact) && moves(h) && !quotes.contains(&h.quote) {
            quotes.push(h.quote.clone());
        }
        false
    });
    let mut moved = Vec::new();
    for quote in quotes.into_inner() {
        let holds = |h: &Highlight| twins(h, fact) && moves(h) && h.quote == quote;
        let holders = fact_holders(journal(memory), topic, fact, &holds);
        if holders.any() {
            moved.push((quote, holders));
        }
    }
    if moved.is_empty() {
        moved.push((fact.quote.clone(), Holders::own()));
    }
    moved
}
/// The topics for which the next reading says something else.
pub(in crate::desktop) fn replaced(
    memory: &Value,
    topic: &str,
    old: &Highlight,
    next: &Highlight,
) -> Holders {
    let holds = |h: &Highlight| twins(h, old) && !next.restates(h);
    fact_holders(journal(memory), topic, old, &holds)
}

pub(in crate::desktop) fn question(memory: &Value, topic: &str, id: &str) -> Holders {
    fn holders(merges: &[Value], topic: &str, id: &str) -> Holders {
        let asked = |merge: &Value| {
            let mut asked = merge["questions"].as_array().into_iter().flatten();
            merge["to"] == topic && asked.any(|q| !id.is_empty() && q["question_id"] == id)
        };
        match merges.iter().rposition(asked) {
            Some(n) => Holders {
                own: false,
                from: vec![(n, holders(&merges[..n], &from(&merges[n]), id))],
            },
            None => Holders {
                own: true,
                from: vec![],
            },
        }
    }
    holders(journal(memory), topic, id)
}
/// The source's own copies of a question that the merge folded into this one.
fn folded(merge: &Value, aliases: &Value, id: &str) -> Vec<SpokenQuestion> {
    let saved = merge["source"]["questions"]
        .as_array()
        .into_iter()
        .flatten();
    let listed = |q: &Value| {
        let mut moved = merge["questions"].as_array().into_iter().flatten();
        moved.any(|m| m["question_id"] == q["question_id"])
    };
    let same = |q: &&Value| {
        let own = q["question_id"].as_str().unwrap_or_default();
        !own.is_empty() && !listed(q) && (own == id || aliases[own] == id)
    };
    let copies = saved.filter(same);
    copies
        .filter_map(|q| serde_json::from_value(q.clone()).ok())
        .collect()
}
fn moved(merge: &Value, id: &str) -> bool {
    let mut moved = merge["questions"].as_array().into_iter().flatten();
    moved.any(|q| !id.is_empty() && q["question_id"] == id)
}
/// The topics whose own copy of a question this holds for. Topics that asked
/// the same share one question while they are merged.
pub(in crate::desktop) fn askers(
    memory: &Value,
    topic: &str,
    q: &SpokenQuestion,
    holds: &dyn Fn(&SpokenQuestion) -> bool,
) -> Holders {
    fn askers(
        merges: &[Value],
        aliases: &Value,
        topic: &str,
        q: &SpokenQuestion,
        holds: &dyn Fn(&SpokenQuestion) -> bool,
    ) -> Holders {
        let mut holders = Holders::default();
        for (n, merge) in merges.iter().enumerate().rev() {
            if merge["to"] != topic {
                continue;
            }
            let moved = moved(merge, &q.question_id);
            let copies = if moved {
                vec![q.clone()]
            } else {
                folded(merge, aliases, &q.question_id)
            };
            let mut theirs = Holders::default();
            for q in copies {
                theirs.add(askers(&merges[..n], aliases, &from(merge), &q, holds));
            }
            if theirs.any() {
                holders.from.push((n, theirs));
            }
            if moved {
                return holders;
            }
        }
        holders.own = holds(q);
        holders
    }
    let aliases = &memory["question_aliases"];
    askers(journal(memory), aliases, topic, q, holds)
}
/// Apply a change to each topic's own copy of a question. The change returns
/// false to withdraw it. Returns what the topic asks in its place: one question
/// for the copies that still say the same, and one for each that does not.
pub(in crate::desktop) fn revise_question(
    memory: &mut Value,
    topic: &str,
    before: &SpokenQuestion,
    change: &dyn Fn(&mut SpokenQuestion) -> bool,
) -> Vec<SpokenQuestion> {
    fn revise(
        merges: &mut [Value],
        aliases: &mut Value,
        topic: &str,
        before: &SpokenQuestion,
        change: &dyn Fn(&mut SpokenQuestion) -> bool,
    ) -> Vec<SpokenQuestion> {
        let mut groups = vec![];
        let mut own = true;
        for n in (0..merges.len()).rev() {
            let (earlier, rest) = merges.split_at_mut(n);
            let merge = &rest[0];
            if merge["to"] != topic {
                continue;
            }
            own = !moved(merge, &before.question_id);
            let copies = if own {
                folded(merge, aliases, &before.question_id)
            } else {
                vec![before.clone()]
            };
            for old in copies {
                let now = revise(earlier, aliases, &from(merge), &old, change);
                groups.push((n, old.question_id, now));
            }
            if !own {
                break;
            }
        }
        let mut asked = vec![];
        let mut first = before.clone();
        if own && change(&mut first) {
            asked.push(first);
        }
        // Undo starts with the latest merge, so the earliest copy stands for
        // the others.
        for (n, old, mut now) in groups.into_iter().rev() {
            let merge = &mut merges[n];
            let mut listed = match merge["questions"].take() {
                Value::Array(list) => list,
                _ => vec![],
            };
            listed.retain(|q| q["question_id"] != old);
            for q in &mut now {
                let same = |v: &&SpokenQuestion| super::same_wording(&v.text, &q.text);
                if let Some(same) = asked.iter().find(same) {
                    if same.question_id != q.question_id {
                        aliases[&q.question_id] = json!(same.question_id);
                    }
                    continue;
                }
                if let Some(aliases) = aliases.as_object_mut() {
                    aliases.remove(&q.question_id);
                }
                if asked.iter().any(|v| v.intent == q.intent) {
                    q.intent = super::own_intent(q);
                }
                listed.push(json!(q));
                asked.push(q.clone());
            }
            merge["questions"] = json!(listed);
            if let Some(saved) = merge["source"]
                .get_mut("questions")
                .and_then(Value::as_array_mut)
                && let Some(at) = saved.iter().position(|q| q["question_id"] == old)
            {
                saved.splice(at..=at, now.iter().map(|q| json!(q)));
            }
        }
        asked
    }
    let mut aliases = memory["question_aliases"].clone();
    let asked = revise(journal_mut(memory), &mut aliases, topic, before, change);
    if aliases.is_object() {
        memory["question_aliases"] = aliases;
    }
    asked
}
/// The topics with a question in one of these states.
fn asking(memory: &Value, topic: &Topic, state: impl Fn(&SpokenQuestion) -> bool) -> Holders {
    let id = super::topic_key(topic);
    let mut holders = Holders::default();
    for q in &topic.questions {
        holders.add(askers(memory, &id, q, &state));
    }
    holders
}

/// The topics in which something else still cites these words, including
/// earlier readings.
pub(in crate::desktop) fn citing(memory: &Value, topic: &Topic, row: &Value) -> Holders {
    let id = super::topic_key(topic);
    let asked = |q: &SpokenQuestion| {
        let mut sources = q.sources.iter().chain(&q.answer);
        sources.any(|v| same_source(v, row))
    };
    let mut holders = Holders::default();
    for q in &topic.questions {
        holders.add(askers(memory, &id, q, &asked));
    }
    let cited = |h: &Highlight| {
        std::iter::once(h)
            .chain(&h.superseded)
            .any(|h| cites(h, row))
    };
    for h in &topic.related {
        holders.add(fact_holders(journal(memory), &id, h, &cited));
    }
    holders
}

/// The topics that listed this timeline row.
pub(in crate::desktop) fn listing(memory: &Value, topic: &str, row: &Value) -> Holders {
    fn listed(merges: &[Value], topic: &str, row: &Value) -> Holders {
        let links = links(row);
        let mut holders = Holders {
            own: !links.iter().any(|link| link[2] == true),
            from: vec![],
        };
        for link in links {
            let found = |m: &Value| m["from"] == link[0] && m["to"] == topic;
            let Some(n) = merges.iter().rposition(found) else {
                continue;
            };
            let at = link[1].as_u64().map(|at| at as usize);
            let saved = at.and_then(|at| merges[n]["source"]["timeline"].get(at));
            let theirs = saved.map_or_else(Holders::default, |row| {
                listed(&merges[..n], &from(&merges[n]), row)
            });
            holders.from.push((n, theirs.or_own()));
        }
        holders
    }
    listed(journal(memory), topic, row)
}

/// Apply a change to these topics' copies of the entry that mirrors a question.
/// Returns the one to show: that of the topic itself, or else of another topic
/// that still asks.
pub(in crate::desktop) fn mirror(
    memory: &mut Value,
    topic: &str,
    entry: &Highlight,
    holders: &Holders,
    change: &dyn Fn(&mut Highlight) -> bool,
) -> Option<Highlight> {
    fn mirror(
        merges: &mut [Value],
        topic: &str,
        entry: &Highlight,
        holders: &Holders,
        change: &dyn Fn(&mut Highlight) -> bool,
    ) -> Option<Highlight> {
        let id = &entry.entry_id;
        let found = merges.iter().rposition(|m| {
            m["to"] == topic && (pair(m, "facts", id).is_some() || pair(m, "shared", id).is_some())
        });
        let Some(n) = found else {
            let mut entry = entry.clone();
            return (!holders.own || change(&mut entry)).then_some(entry);
        };
        let (earlier, rest) = merges.split_at_mut(n);
        let merge = &mut rest[0];
        let mut theirs = |at: &Value, mut copy: Highlight| {
            copy.entry_id = saved_id(merge, at);
            let mut copy = mirror(earlier, &from(merge), &copy, &holders.of(n), change)?;
            copy.entry_id.clone_from(id);
            Some(copy)
        };
        if let Some((_, pair)) = pair(merge, "facts", id) {
            return theirs(&pair[0], entry.clone());
        }
        let (at, pair) = pair(merge, "shared", id)?;
        let Some([ours, other]) = copies(pair) else {
            theirs(&pair[0], entry.clone());
            return mirror(earlier, topic, entry, holders, change);
        };
        let other = other.and_then(|copy| theirs(&pair[0], copy));
        let ours = ours.and_then(|copy| mirror(earlier, topic, &copy, holders, change));
        let shown = ours.clone().or_else(|| other.clone());
        merge["shared"][at][2] = json!({"to":ours,"from":other});
        shown.map(|mut shown| {
            shown.superseded.clone_from(&entry.superseded);
            shown
        })
    }
    mirror(journal_mut(memory), topic, entry, holders, change)
}

/// Apply a change of a shared fact to each copy that has this reading. The
/// change returns false if nothing is left of the copy.
pub(in crate::desktop) fn revise(
    memory: &mut Value,
    topic: &str,
    before: &Highlight,
    change: &mut dyn FnMut(&mut Highlight) -> bool,
) {
    fn revise(
        merges: &mut [Value],
        topic: &str,
        before: &Highlight,
        change: &mut dyn FnMut(&mut Highlight) -> bool,
    ) {
        for n in (0..merges.len()).rev() {
            let (earlier, rest) = merges.split_at_mut(n);
            let merge = &mut rest[0];
            if merge["to"] != topic {
                continue;
            }
            let moved = pair(merge, "facts", &before.entry_id).map(|(_, pair)| pair[0].clone());
            let shared = pair(merge, "shared", &before.entry_id);
            let shared = shared.map(|(i, pair)| (i, pair[0].clone(), copies(pair)));
            let mut theirs = before.clone();
            if let Some(at) = moved {
                theirs.entry_id = saved_id(merge, &at);
                return revise(earlier, &from(merge), &theirs, change);
            }
            let Some((i, at, copies)) = shared else {
                continue;
            };
            theirs.entry_id = saved_id(merge, &at);
            if let Some(copies) = copies {
                let [to, from] = copies.map(|copy| {
                    copy.and_then(|mut h| (!twins(&h, before) || change(&mut h)).then_some(h))
                });
                merge["shared"][i][2] = json!({"to":to,"from":from});
            }
            revise(earlier, &from(merge), &theirs, change);
        }
    }
    revise(journal_mut(memory), topic, before, change);
}

/// Apply a change to the account of each topic in any of these sets. It gets
/// which of the sets the topic is in.
pub(in crate::desktop) fn each(
    memory: &mut Value,
    topic: &Topic,
    before: &TopicStatus,
    sets: &[Holders],
    change: &mut dyn FnMut(&mut Topic, &[bool]),
) {
    fn each(
        merges: &mut [Value],
        topic: &str,
        mut status: [Value; 2],
        sets: &[Holders],
        change: &mut dyn FnMut(&mut Topic, &[bool]),
    ) {
        for n in (0..merges.len()).rev() {
            let (earlier, rest) = merges.split_at_mut(n);
            let merge = &mut rest[0];
            if merge["to"] != topic {
                continue;
            }
            // A status set by the user or the agent does not follow answers.
            if merge[STATUS] == status[0] {
                merge[STATUS] = status[1].clone();
            }
            let mut account = |merge: &mut Value, key: &str, sets: Vec<bool>| {
                let saved = merge.get(key).filter(|_| sets.contains(&true));
                let mut topic = serde_json::from_value::<Topic>(saved?.clone()).ok()?;
                let before = json!(topic.status);
                change(&mut topic, &sets);
                let after = json!(topic.status);
                merge[key] = json!(topic);
                Some([before, after])
            };
            // Undo of this merge leaves the topic to the one before it.
            let own = merge[TARGET]["status"].clone();
            status = account(merge, TARGET, sets.iter().map(|h| h.before(n)).collect())
                .unwrap_or_else(|| [own.clone(), own]);
            let theirs = sets.iter().map(|h| h.of(n)).collect::<Vec<_>>();
            if let Some(status) =
                account(merge, "source", theirs.iter().map(Holders::any).collect())
            {
                each(earlier, &from(merge), status, &theirs, change);
            }
        }
    }
    let id = super::topic_key(topic);
    let status = [json!(before), json!(topic.status)];
    each(journal_mut(memory), &id, status, sets, change);
}

/// Follow the questions of each topic in the first set with its status, after
/// applying a change to every topic in the sets.
pub(in crate::desktop) fn settle(
    memory: &mut Value,
    topic: &Topic,
    before: &TopicStatus,
    mut sets: Vec<Holders>,
    change: &mut dyn FnMut(&mut Topic, &[bool]),
) {
    let count = sets.len();
    sets.push(asking(memory, topic, SpokenQuestion::pending));
    sets.push(asking(memory, topic, |q| q.state == AnswerState::Deferred));
    sets.push(asking(memory, topic, |q| q.state != AnswerState::Open));
    each(memory, topic, before, &sets, &mut |side, held| {
        let (held, state) = held.split_at(count);
        if !held.contains(&true) {
            return;
        }
        change(side, held);
        if !held[0] || side.fields.get("manual") == Some(&json!(true)) {
            return;
        }
        if state[0] {
            side.status = TopicStatus::Open;
            let progress = if state[2] { "partial" } else { "open" };
            side.fields.insert("progress".into(), json!(progress));
            return;
        }
        if state[1] && matches!(side.status, TopicStatus::Covered) {
            side.status = TopicStatus::Deferred;
            side.fields.insert("progress".into(), json!(side.status));
        }
    });
}

/// The summary of these topics no longer holds.
pub(in crate::desktop) fn retire(
    memory: &mut Value,
    topic: &Topic,
    before: &TopicStatus,
    holders: Holders,
) {
    each(memory, topic, before, &[holders], &mut |side, _| {
        side.fields.remove("summary");
    });
}

/// Destinations that hold this summary, written since their merge, keep it if
/// another topic's fact retires it later.
pub(in crate::desktop) fn describe(
    memory: &mut Value,
    topic: &str,
    holders: &Holders,
    summary: Option<&Value>,
) {
    for (n, merge) in journal_mut(memory).iter_mut().enumerate() {
        if merge["to"] == topic && holders.before(n) {
            put_summary(merge, summary);
        }
    }
}
/// A summary that is newer than a change outlives it. Give it back to the
/// destinations that had it before the change.
pub(in crate::desktop) fn keep_summary(
    memory: &mut Value,
    before: &Value,
    topic: &str,
    summary: &Value,
) {
    for (merge, old) in journal_mut(memory).iter_mut().zip(journal(before)) {
        if merge["to"] == topic && old[TARGET]["summary"] == *summary {
            put_summary(merge, Some(summary));
        }
    }
}
fn put_summary(merge: &mut Value, summary: Option<&Value>) {
    let Some(own) = merge.get_mut(TARGET).and_then(Value::as_object_mut) else {
        return;
    };
    match summary {
        Some(summary) => drop(own.insert("summary".into(), summary.clone())),
        None => drop(own.remove("summary")),
    }
}

fn same_row(a: &Value, b: &Value) -> bool {
    // Older meetings have no turn IDs.
    same_source(a, b) && (b["turn_id"].is_u64() || a["index"] == b["index"])
}
fn owned(row: &Value) -> bool {
    !links(row).iter().any(|link| link[2] == true)
}
/// Without a listing by the topic itself the earliest merge brought the row,
/// so Undo of a later one leaves it. Older wording that a row lists is that of
/// the topic whose row it is.
fn relink(merges: &[Value], row: &mut Value, own: bool, change: impl FnOnce(&mut Vec<Value>)) {
    let owner = |own: bool, links: &[Value]| {
        let brought = links.iter().find(|link| !own && link[2] == true);
        brought.map(|link| link[0].clone())
    };
    let mut links = unlink(row);
    let before = owner(!links.iter().any(|link| link[2] == true), &links);
    change(&mut links);
    let place = |link: &Value| merges.iter().rposition(|m| m["from"] == link[0]);
    let first = (0..links.len()).min_by_key(|&i| place(&links[i]));
    for (i, link) in links.iter_mut().enumerate() {
        link[2] = json!(!own && Some(i) == first);
    }
    if owner(own, &links) != before {
        let link = links.iter().find(|link| link[2] == true);
        let saved = link.and_then(|link| {
            let at = link[1].as_u64()? as usize;
            merges[place(link)?]["source"]["timeline"].get(at)
        });
        relabel(row, saved.unwrap_or(&Value::Null));
    }
    if !links.is_empty() {
        row[ORIGIN] = json!(links);
    }
}
fn list_own(rows: &mut Vec<Value>, row: &Value) -> usize {
    let found = rows.iter().position(|v| same_row(v, row) && owned(v));
    if let Some(at) = found.or_else(|| rows.iter().position(|v| same_row(v, row))) {
        relink(&[], &mut rows[at], true, |_| {});
        return at;
    }
    rows.push(row.clone());
    rows.len() - 1
}
fn list_from(merges: &[Value], rows: &mut Vec<Value>, from: &str, at: usize, row: &Value) -> usize {
    let linked = |v: &Value| links(v).iter().any(|link| link[0] == from && link[1] == at);
    if let Some(found) = rows.iter().position(linked) {
        return found;
    }
    let Some(found) = rows.iter().position(|v| same_row(v, row)) else {
        let mut row = row.clone();
        row[ORIGIN] = json!([[from, at, true]]);
        if let Some(merge) = merges.iter().rfind(|m| m["from"] == from) {
            relabel(&mut row, &merge["source"]["timeline"][at]);
        }
        rows.push(row);
        return rows.len() - 1;
    };
    let own = owned(&rows[found]);
    relink(merges, &mut rows[found], own, |links| {
        // The source can have brought these words without a row of its own.
        links.retain(|link| link[0] != from || link[1].is_u64());
        links.push(json!([from, at, false]));
    });
    found
}

/// How the rows of a merged topic changed for the topic it was merged into.
enum Moved {
    Edited(usize),
    Removed(usize),
    Listed(usize),
    /// Another topic has the row now, with its own older wording.
    Passed(usize),
}

fn saved_rows(merge: &mut Value) -> Vec<Value> {
    match merge["source"]["timeline"].take() {
        Value::Array(rows) => rows,
        _ => vec![],
    }
}

/// A row lists the older wording of the topic whose row it is.
fn relabel(row: &mut Value, saved: &Value) {
    let Some(fields) = row.as_object_mut() else {
        return;
    };
    match saved.get("revisions") {
        Some(own) => drop(fields.insert("revisions".into(), own.clone())),
        None => drop(fields.remove("revisions")),
    }
}
/// Older wording that a dropped row listed goes to the row in its place.
fn inherit(row: &mut Value, dropped: &Value) {
    for text in super::revisions(dropped) {
        if !super::revisions(row).contains(text) {
            let mut list = super::revisions(row).to_vec();
            list.push(text.clone());
            row["revisions"] = json!(list);
        }
    }
}

/// List `new` for the holders and drop `old` where nothing else cites it.
/// Links count the rows of a saved timeline, so a dropped one leaves a gap.
fn cite(
    merges: &mut [Value],
    rows: &mut Vec<Value>,
    holders: &Holders,
    still: &Holders,
    old: Option<&Value>,
    new: Option<&Value>,
) -> Vec<Moved> {
    // The new words keep the row, unless another one already lists them.
    let edit = |rows: &mut [Value], at: usize| {
        let Some(new) = new else { return false };
        let mut others = rows.iter().enumerate().filter(|(i, _)| *i != at);
        if others.any(|(_, v)| same_row(v, new)) {
            return false;
        }
        rows[at]["quote"] = new["quote"].clone();
        true
    };
    let labels = rows.iter().map(|row| row["revisions"].clone());
    let labels = labels.collect::<Vec<_>>();
    let mut moved = vec![];
    for (n, theirs) in &holders.from {
        let (earlier, rest) = merges.split_at_mut(*n);
        let merge = &mut rest[0];
        let from = from(merge);
        let mut saved = saved_rows(merge);
        let changes = cite(earlier, &mut saved, theirs, &still.of(*n), old, new);
        merge["source"]["timeline"] = json!(saved);
        for change in changes {
            let (left, now) = match change {
                Moved::Edited(at) => (Some(at), Some(at)),
                Moved::Removed(at) => (Some(at), None),
                Moved::Listed(at) => (None, Some(at)),
                Moved::Passed(at) => {
                    let saved = &merges[*n]["source"]["timeline"][at];
                    let brought = json!([from, at, true]);
                    if let Some(at) = rows.iter().position(|v| links(v).contains(&brought)) {
                        relabel(&mut rows[at], saved);
                    }
                    continue;
                }
            };
            let linked = |v: &Value| links(v).iter().any(|l| l[0] == from && l[1] == json!(left));
            if let Some(at) = left.and_then(|_| rows.iter().position(linked)) {
                let own = owned(&rows[at]);
                if links(&rows[at]).len() > 1 || own {
                    relink(merges, &mut rows[at], own, |links| {
                        links.retain(|l| l[0] != from || l[1] != json!(left));
                    });
                } else if now.is_some() && edit(rows, at) {
                    moved.push(Moved::Edited(at));
                    continue;
                } else {
                    rows[at] = Value::Null;
                    moved.push(Moved::Removed(at));
                }
            }
            if let Some((now, new)) = now.zip(new) {
                let at = list_from(merges, rows, &from, now, new);
                moved.push(Moved::Listed(at));
            }
        }
    }
    if holders.own {
        let old = old.filter(|_| !still.own);
        let found = old.and_then(|old| rows.iter().position(|v| same_source(v, old) && owned(v)));
        let (mut dropped, mut edited) = (Value::Null, false);
        if let Some(at) = found {
            if !links(&rows[at]).is_empty() {
                // The row stays with the other topics. Its older wording moves.
                dropped = rows[at].clone();
                relink(merges, &mut rows[at], false, |_| {});
            } else if edit(rows, at) {
                moved.push(Moved::Edited(at));
                edited = true;
            } else {
                dropped = rows[at].take();
                moved.push(Moved::Removed(at));
            }
        }
        if let Some(new) = new.filter(|_| !edited) {
            let at = list_own(rows, new);
            inherit(&mut rows[at], &dropped);
            moved.push(Moved::Listed(at));
        }
    }
    let changed =
        |(at, label): &(usize, Value)| !rows[*at].is_null() && rows[*at]["revisions"] != *label;
    let passed = labels.into_iter().enumerate().filter(changed);
    moved.extend(passed.map(|(at, _)| Moved::Passed(at)));
    moved
}

/// Record a citation in the timeline of each topic that holds its entry.
pub(in crate::desktop) fn record(
    memory: &mut Value,
    rows: &mut Vec<Value>,
    holders: &Holders,
    row: &Value,
) {
    let still = Holders::default();
    cite(journal_mut(memory), rows, holders, &still, None, Some(row));
}
/// Record a supporting citation in the timeline of each of these topics that
/// lists nothing from its caption yet.
pub(in crate::desktop) fn support(
    memory: &mut Value,
    rows: &mut Vec<Value>,
    holders: &Holders,
    row: &Value,
) {
    fn lacking(merges: &[Value], rows: &[Value], holders: &Holders, turn: &Value) -> Holders {
        let listed = |row: &Value| row["turn_id"] == *turn && owned(row);
        let from = holders.from.iter().filter_map(|(n, theirs)| {
            let saved = merges[*n]["source"]["timeline"].as_array();
            let saved = saved.map_or(&[][..], Vec::as_slice);
            let theirs = lacking(&merges[..*n], saved, theirs, turn);
            theirs.any().then_some((*n, theirs))
        });
        Holders {
            own: holders.own && !rows.iter().any(listed),
            from: from.collect(),
        }
    }
    let holders = lacking(journal(memory), rows, holders, &row["turn_id"]);
    record(memory, rows, &holders, row);
}
/// Move a citation to new words, or withdraw it without any.
pub(in crate::desktop) fn requote(
    memory: &mut Value,
    rows: &mut Vec<Value>,
    holders: &Holders,
    still: &Holders,
    old: &Value,
    new: Option<&Value>,
) {
    if new.is_some_and(|new| same_source(old, new)) {
        return;
    }
    cite(journal_mut(memory), rows, holders, still, Some(old), new);
    rows.retain(|row| !row.is_null());
}

/// The part of a topic that the journal keeps for the destination.
pub(super) fn own_account(topic: &Topic) -> Topic {
    let mut own = topic.clone();
    own.related.clear();
    own.questions.clear();
    for key in ["timeline", "task_origins", "next_entry"] {
        own.fields.remove(key);
    }
    own
}

/// The copy of a fact that Undo of every merge after this one leaves in the
/// destination. None if it was withdrawn, or an older version changed it in a
/// way that only Undo can tell apart.
fn standing(
    board: &store::MeetingTopics,
    merge: usize,
    to: &str,
    entry: &str,
) -> Option<Highlight> {
    let (mut topic, mut id) = (to.to_owned(), entry.to_owned());
    for later in &journal(&board.memory)[merge + 1..] {
        if later["from"] != topic {
            continue;
        }
        let saved = later["source"]["related"].as_array()?;
        let at = saved.iter().position(|h| h["entry_id"] == id)?;
        let row = |key: &str| later[key].as_array()?.iter().find(|row| row[0] == at);
        // The destination of a shared fact can have its own source and owner.
        let Some(moved) = row("facts") else {
            return copies(row("shared")?)?[1].clone();
        };
        id = moved[1].as_str()?.to_owned();
        topic = later["to"].as_str()?.to_owned();
    }
    let topic = &board.topics[super::index(board, &topic)?];
    topic.related.iter().find(|h| h.entry_id == id).cloned()
}

/// Merges that an older version saved kept no account of the destination and
/// no copies of shared facts. Later changes need both, so start with what Undo
/// would leave now.
pub(in crate::desktop) fn adopt(board: &mut store::MeetingTopics) {
    for n in (0..journal(&board.memory).len()).rev() {
        let merges = journal(&board.memory);
        let merge = &merges[n];
        if merge[TARGET].is_object() {
            continue;
        }
        let to = merge["to"].as_str().unwrap_or_default().to_owned();
        // A later merge has the destination as it was before that.
        let later = merges[n + 1..].iter().find_map(|later| {
            let key = if later["to"] == to {
                TARGET
            } else if later["from"] == to {
                "source"
            } else {
                return None;
            };
            serde_json::from_value::<Topic>(later[key].clone()).ok()
        });
        let live = || super::index(board, &to).map(|at| board.topics[at].clone());
        let Some(mut own) = later.or_else(live).map(|t| own_account(&t)) else {
            continue;
        };
        let now = json!(own.status);
        let mut status = now.clone();
        if merge["reopened"] == true
            && own.fields.get("manual") != Some(&json!(true))
            && now == *merge.get(STATUS).unwrap_or(&json!("open"))
            && let Ok(before) = serde_json::from_value(merge["status"].clone())
        {
            own.status = before;
            status = merge["status"].clone();
        }
        if status == merge["status"] || own.fields.get("manual") == Some(&json!(true)) {
            match merge.get("progress") {
                Some(Value::Null) => drop(own.fields.remove("progress")),
                Some(saved) => drop(own.fields.insert("progress".into(), saved.clone())),
                None => {}
            }
        }
        let shared = merge["shared"].as_array().cloned().unwrap_or_default();
        let shared = shared.into_iter().map(|pair| {
            // A reading that changed since is told apart on Undo.
            let make = || {
                let ours = serde_json::from_value::<Highlight>(pair[1].clone()).ok()?;
                let theirs = merge["source"]["related"].get(pair[0].as_u64()? as usize)?;
                let now = standing(board, n, &to, &ours.entry_id)?;
                let same = now.same_reading(&ours) && now.follow_up == ours.follow_up;
                same.then(|| json!([pair[0], pair[1], {"to":ours,"from":theirs}]))
            };
            // An older merge folded repeated entries of the source into one.
            let id = pair[1]["entry_id"].as_str().unwrap_or_default();
            let folded = self::pair(merge, "facts", id).is_some();
            let kept = copies(&pair).is_some() || id.is_empty() || folded;
            let made = if kept { None } else { make() };
            made.unwrap_or(pair)
        });
        let shared = shared.collect::<Vec<_>>();
        let merge = &mut journal_mut(&mut board.memory)[n];
        merge[STATUS] = now;
        merge[TARGET] = json!(own);
        if !shared.is_empty() {
            merge["shared"] = json!(shared);
        }
    }
}

/// Give the destination its own account back.
pub(super) fn restore(dest: &mut Topic, merge: &Value) {
    let Ok(own) = serde_json::from_value::<Topic>(merge[TARGET].clone()) else {
        return;
    };
    let mut put = |key: &str| match own.fields.get(key) {
        Some(value) => drop(dest.fields.insert(key.into(), value.clone())),
        None => drop(dest.fields.remove(key)),
    };
    ACCOUNT.into_iter().for_each(&mut put);
    // A summary written since then stays.
    if !dest.fields.contains_key("summary")
        && let Some(summary) = own.fields.get("summary")
    {
        dest.fields.insert("summary".into(), summary.clone());
    }
    dest.detail = own.detail;
    dest.quote = own.quote;
    if dest.fields.get("manual") != Some(&json!(true)) && json!(dest.status) == merge[STATUS] {
        dest.status = own.status;
        match own.fields.get("manual") {
            Some(value) => drop(dest.fields.insert("manual".into(), value.clone())),
            None => drop(dest.fields.remove("manual")),
        }
    }
}

/// Progress follows the questions a topic has left.
pub(super) fn progress(topic: &mut Topic, status: &Value, saved: &Value) {
    // A status set by the user says nothing about progress.
    let manual = topic.fields.get("manual") == Some(&json!(true));
    if !manual && topic.questions.iter().any(SpokenQuestion::pending) {
        return;
    }
    let now = json!(topic.status);
    // Without a question only the topic's own gaps can leave it partial.
    let gaps = topic.fields.get("gaps").and_then(Value::as_array);
    let settled = *saved == "partial" && gaps.is_none_or(Vec::is_empty);
    if !manual && (now != *status || settled) {
        topic.fields.insert("progress".into(), now);
    } else if saved.is_null() {
        topic.fields.remove("progress");
    } else {
        topic.fields.insert("progress".into(), saved.clone());
    }
}
