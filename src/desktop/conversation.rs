//! Apply proposed changes only against the completed turns sent for analysis.
use super::{
    actions, hint_key,
    store::{Highlight, Kind, MeetingTopics, Topic, TopicStatus},
};
use serde_json::{Value, json};
use std::ops::Range;

fn field(v: &Value, key: &str, limit: usize) -> String {
    v[key]
        .as_str()
        .unwrap_or_default()
        .trim()
        .chars()
        .take(limit)
        .collect()
}
fn evidence(turn: &Value, quote: &str) -> Value {
    json!({"turn_id":turn["turn_id"],"quote":quote,"time":turn["time"],"speaker":turn["speaker"],"index":turn["index"]})
}
fn new_id(topics: &[Topic], reviews: &[Value]) -> String {
    let mut n = topics.len() + 1;
    loop {
        let id = format!("item-{n}");
        if !topics
            .iter()
            .any(|t| t.fields.get("id").is_some_and(|s| *s == id))
            && !reviews.iter().any(|r| r["id"] == id)
        {
            return id;
        }
        n += 1;
    }
}
pub(super) fn open(topic: &Topic) -> bool {
    matches!(topic.status, TopicStatus::Open)
}
pub(super) fn removed(memory: &Value, title: &str) -> bool {
    let key = hint_key(title);
    memory["removed"]
        .as_array()
        .is_some_and(|list| list.iter().any(|s| *s == key))
}

pub(super) fn duplicates_note(text: &str, notes: &str) -> bool {
    let key = hint_key(text);
    notes.lines().any(|line| hint_key(line) == key)
}

#[derive(serde::Deserialize, serde::Serialize)]
struct SpokenNote {
    turn_id: u64,
    quote: String,
    text: String,
}

fn merge_notes(memory: &mut Value, turns: &[Value], data: &Value) {
    for item in data["spoken_notes"].as_array().into_iter().flatten() {
        let Ok(note) = serde_json::from_value::<SpokenNote>(item.clone()) else {
            continue;
        };
        if note.text.trim().is_empty()
            || note.text.chars().count() > 1000
            || note.quote.trim().is_empty()
            || note.quote.chars().count() > 1000
            || !turns.iter().any(|t| {
                t["turn_id"] == note.turn_id
                    && t["speaker"] == "Ja"
                    && t["text"].as_str().is_some_and(|s| s.contains(&note.quote))
            })
        {
            continue;
        }
        if !memory["spoken_notes"].is_array() {
            memory["spoken_notes"] = json!([]);
        }
        let notes = memory["spoken_notes"].as_array_mut().unwrap();
        if let Some(old) = notes
            .iter_mut()
            .find(|old| old["turn_id"] == note.turn_id && old["quote"] == note.quote)
        {
            *old = json!(note);
        } else {
            notes.push(json!(note));
        }
    }
}

fn merge_highlights(items: &mut Vec<Highlight>, turns: &[Value], new: Range<usize>, data: &Value) {
    for h in data["highlights"].as_array().into_iter().flatten() {
        let Some(id) = h["turn_id"].as_u64() else {
            continue;
        };
        let Some(raw) = turns
            .get(new.clone())
            .unwrap_or_default()
            .iter()
            .find(|t| t["turn_id"] == id)
            .and_then(|t| t["text"].as_str())
        else {
            continue;
        };
        let text = field(h, "text", 480);
        let quote = field(h, "quote", 600);
        let Ok(kind) = serde_json::from_value(h["kind"].clone()) else {
            continue;
        };
        if hint_key(&text).is_empty() || hint_key(&quote).is_empty() || !raw.contains(&quote) {
            continue;
        }
        let detail = |key| {
            if kind == Kind::Action {
                field(h, key, 120)
            } else {
                String::new()
            }
        };
        let item = Highlight {
            subject: field(h, "subject", 120),
            topic: field(h, "topic", 120),
            replaces: field(h, "replaces", 480),
            kind,
            text,
            turn_id: id,
            quote,
            owner: detail("owner"),
            deadline: detail("deadline"),
        };
        if !items
            .iter()
            .any(|old| old.turn_id == id && hint_key(&old.text) == hint_key(&item.text))
        {
            items.push(item);
        }
    }
}

pub(super) fn merge(
    state: &mut MeetingTopics,
    before: &[Topic],
    turns: &[Value],
    new: Range<usize>,
    data: &Value,
) -> Option<()> {
    let changes = match data.get("changes") {
        Some(list) => list.as_array()?.as_slice(),
        None if data["spoken_notes"].is_array()
            || data["discoveries"].is_array()
            || data["highlights"].is_array()
            || data["addressed"].is_array()
            || data["corrections"].is_array() =>
        {
            &[]
        }
        None => return None,
    };
    let phase = field(data, "phase", 24).to_lowercase();
    if !matches!(
        phase.as_str(),
        "discussion" | "tangent" | "listening" | "waiting" | "return"
    ) {
        return None;
    }
    if !state.memory.is_object() {
        state.memory = json!({});
    }
    crate::discovery::merge(
        &mut state.memory,
        turns.get(new.clone()).unwrap_or_default(),
        data,
    );
    merge_notes(
        &mut state.memory,
        turns.get(new.clone()).unwrap_or_default(),
        data,
    );
    merge_highlights(&mut state.highlights, turns, new.clone(), data);
    let memory = &mut state.memory;
    memory["phase"] = json!(phase);
    for key in ["focus", "role", "purpose"] {
        let text = field(data, key, 600);
        if !text.is_empty() {
            memory[key] = json!(text);
        }
    }
    if phase == "listening"
        && state.goal.trim().is_empty()
        && !turns.iter().take(new.end).any(|t| t["speaker"] == "Ja")
    {
        memory["purpose"] = memory["focus"].clone();
    }
    if phase == "tangent" {
        return Some(());
    }
    let mut reviews = memory["reviews"].as_array().cloned().unwrap_or_default();
    for change in changes {
        let status = field(change, "state", 16);
        let resolved = match status.as_str() {
            "answered" | "negative" | "deferred" => true,
            "open" | "partial" => false,
            _ => continue,
        };
        let Some(index) = change["turn"]
            .as_u64()
            .map(|n| n as usize)
            .filter(|n| new.contains(n))
        else {
            continue;
        };
        let Some(turn) = turns.get(index) else {
            continue;
        };
        let quote = field(change, "quote", 600);
        if hint_key(&quote).is_empty() || !turn["text"].as_str().is_some_and(|s| s.contains(&quote))
        {
            continue;
        }
        let title = field(change, "title", 180);
        let key = hint_key(&title);
        let old = before
            .iter()
            .find(|t| change["id"].is_string() && t.fields.get("id") == Some(&change["id"]))
            .or_else(|| {
                before
                    .iter()
                    .find(|t| !key.is_empty() && hint_key(&t.title) == key)
            });
        let current = old.and_then(|prior| {
            state.topics.iter().position(|t| {
                t.fields.get("id") == prior.fields.get("id") && t.title == prior.title
            })
        });
        if let Some(prior) = old
            && (!open(prior)
                || current.is_none_or(|i| {
                    !open(&state.topics[i])
                        || state.topics[i].fields.get("manual") != prior.fields.get("manual")
                }))
        {
            continue;
        }
        let asked = change["asked"]
            .as_u64()
            .map(|n| n as usize)
            .filter(|&n| n >= new.start.saturating_sub(3) && n <= index)
            .and_then(|n| turns.get(n))
            .map(|t| evidence(t, t["text"].as_str().unwrap_or_default()))
            .or_else(|| old.and_then(|t| t.fields.get("asked").cloned()));
        let intent = field(change, "intent", 600);
        let remote = old.is_none()
            && turn["speaker"] != "Ja"
            && asked.as_ref().is_none_or(|q| q["speaker"] != "Ja");
        // An ongoing presentation is a topic in its own right. Use the
        // quoted transcript, not a generated hint, as evidence for it.
        let listening = phase == "listening" && !resolved;
        if old.is_none()
            && (key.is_empty()
                || intent.is_empty()
                || removed(memory, &title)
                || state.topics.iter().any(|t| hint_key(&t.title) == key)
                || (remote && !listening && state.goal.trim().is_empty()))
        {
            continue;
        }
        let gaps = change["gaps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|s| s.trim().chars().take(240).collect::<String>())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let known = field(change, "known", 600);
        if !resolved && gaps.is_empty() && (!listening || known.is_empty()) {
            continue;
        }
        if resolved
            && (known.is_empty()
                || !gaps.is_empty()
                || turn["speaker"].as_str().is_some_and(|s| s.ends_with("(?)"))
                || status != "deferred"
                    && asked.as_ref().is_some_and(|q| {
                        q["index"] == index && q["quote"].as_str().is_some_and(|s| s.contains('?'))
                    }))
        {
            continue;
        }
        let mut item = old.cloned().unwrap_or_else(|| {
            let mut fields = serde_json::Map::new();
            fields.insert("id".into(), json!(new_id(&state.topics, &reviews)));
            Topic {
                title,
                status: TopicStatus::Open,
                related: vec![],
                detail: String::new(),
                quote: String::new(),
                fields,
            }
        });
        if let Some(q) = asked.as_ref() {
            item.fields.entry("question").or_insert(q.clone());
            item.fields.insert("asked".into(), q.clone());
        }
        item.fields.entry("intent").or_insert(json!(intent));
        if current.is_none() && !remote && resolved && asked.is_some() {
            item.detail = intent;
            state.topics.push(item.clone());
        }
        let proposed = if status == "deferred" {
            Kind::Deferred
        } else {
            serde_json::from_value(change["kind"].clone()).unwrap_or(Kind::Observation)
        };
        item.fields.insert("kind".into(), json!(proposed));
        item.fields.insert("manual".into(), json!(false));
        item.fields
            .insert("evidence".into(), evidence(turn, &quote));
        item.quote = quote;
        item.detail = if gaps.is_empty() {
            known.clone()
        } else {
            gaps.join(" · ")
        };
        if !known.is_empty() {
            item.fields.insert("known".into(), json!(known));
        }
        item.fields.insert("gaps".into(), json!(gaps));
        item.fields.insert("progress".into(), json!(status));
        if resolved || (remote && !listening) {
            item.status = if !resolved {
                TopicStatus::Open
            } else if status == "deferred" {
                TopicStatus::Deferred
            } else {
                TopicStatus::Covered
            };
            let review = json!(item);
            reviews.retain(|old| !same_review(old, &review));
            reviews.push(review);
        } else if let Some(i) = current {
            state.topics[i] = item;
        } else {
            state.topics.push(item);
        }
    }
    memory["reviews"] = json!(reviews);
    Some(())
}

fn same_review(a: &Value, b: &Value) -> bool {
    a["id"] == b["id"]
        && a["evidence"]["turn_id"] == b["evidence"]["turn_id"]
        && a["quote"] == b["quote"]
}

#[cfg(test)]
pub(super) fn verify(state: &mut MeetingTopics, before: &[Topic], checks: &[Value]) {
    let sent = state.memory["reviews"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    verify_sent(state, before, checks, &sent)
}

pub(super) fn verify_sent(
    state: &mut MeetingTopics,
    before: &[Topic],
    checks: &[Value],
    sent: &[Value],
) {
    let reviews = state.memory["reviews"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for review in reviews
        .iter()
        .filter(|r| sent.iter().any(|old| same_review(old, r)))
    {
        let Some(check) = checks.iter().find(|c| {
            c["id"].is_string()
                && c["id"] == review["id"]
                && (c["turn_id"].is_null() || c["turn_id"] == review["evidence"]["turn_id"])
                && c["proof"]
                    .as_str()
                    .is_some_and(|p| review["quote"].as_str().is_some_and(|q| q.contains(p)))
        }) else {
            continue;
        };
        let proof = field(check, "proof", 600);
        if check["relevant"] != true
            || hint_key(&proof).is_empty()
            || !review["quote"].as_str().is_some_and(|s| s.contains(&proof))
        {
            continue;
        }
        if review["status"] != "open"
            && (check["complete"] != true || field(check, "reason", 600).is_empty())
        {
            continue;
        }
        let Ok(candidate) = serde_json::from_value::<Topic>(review.clone()) else {
            continue;
        };
        let matches = |t: &Topic| t.fields.get("id") == Some(&review["id"]);
        if let Some(old) = before.iter().find(|t| matches(t)) {
            if let Some(item) = state.topics.iter_mut().find(|t| matches(t))
                && open(item)
                && open(old)
                && item.fields == old.fields
                && item.quote == old.quote
            {
                let related = std::mem::take(&mut item.related);
                *item = candidate;
                item.related = related;
            }
        } else if !removed(&state.memory, &candidate.title)
            && !state
                .topics
                .iter()
                .any(|t| matches(t) || hint_key(&t.title) == hint_key(&candidate.title))
        {
            state.topics.push(candidate);
        }
    }
    if state.memory.is_object() {
        state.memory["reviews"] = Value::Array(
            reviews
                .into_iter()
                .filter(|r| !sent.iter().any(|old| same_review(old, r)))
                .collect(),
        );
    }
}

fn refresh(v: &mut Value, lines: &[&str], rows: &[crate::store::TranscriptTurn]) -> bool {
    let Some(quote) = v["quote"].as_str() else {
        return true;
    };
    let index = if let Some(id) = v["turn_id"].as_u64() {
        rows.iter().position(|row| row.turn_id == id)
    } else {
        v["index"].as_u64().map(|n| n as usize)
    };
    let Some(i) = index.filter(|&i| {
        rows.get(i).is_some_and(|r| r.raw_text.contains(quote))
            && lines.get(i).is_some_and(|l| {
                let (time, speaker, _) = actions::split_line(l);
                !crate::live::muted_line(l)
                    && v["time"] == time
                    && (v["speaker"] == "Ja") == (speaker == "Ja")
            })
    }) else {
        return false;
    };
    v["turn_id"] = json!(rows[i].turn_id);
    v["index"] = json!(i);
    v["speaker"] = json!(actions::split_line(lines[i]).1);
    true
}

#[cfg(test)]
fn reconcile(state: &mut MeetingTopics, text: &str) {
    reconcile_turns(state, text, &crate::store::TranscriptTurn::legacy(text))
}

pub(super) fn reconcile_turns(
    state: &mut MeetingTopics,
    text: &str,
    rows: &[crate::store::TranscriptTurn],
) {
    let muted: std::collections::BTreeSet<_> = rows
        .iter()
        .zip(text.lines())
        .filter(|(_, line)| crate::live::muted_line(line))
        .map(|(r, _)| r.turn_id)
        .collect();
    if let Some(notes) = state
        .memory
        .get_mut("spoken_notes")
        .and_then(Value::as_array_mut)
    {
        notes.retain(|note| {
            rows.iter().any(|r| {
                !muted.contains(&r.turn_id)
                    && note["turn_id"] == r.turn_id
                    && note["quote"]
                        .as_str()
                        .is_none_or(|q| r.manual_edit.as_deref().unwrap_or(&r.raw_text).contains(q))
            })
        });
    }
    if let Some(resolved) = state
        .memory
        .get_mut("resolved_hints")
        .and_then(Value::as_array_mut)
    {
        resolved.retain(|item| {
            rows.iter().rev().any(|r| {
                !muted.contains(&r.turn_id) && item["turn_id"] == r.turn_id
                    && item["quote"].as_str().is_some_and(|quote| {
                        let source = r.manual_edit.as_deref().unwrap_or(&r.raw_text);
                        !quote.trim().is_empty() && (source.contains(quote) || r.visible().contains(quote)
                            // Old archives stored a punctuation-free, normalized quote.
                            || (item["exact"]!=true && format!(" {} ",hint_key(source)).contains(&format!(" {quote} "))))
                    })
            })
        });
    }
    state.highlights.retain(|h| {
        rows.iter().any(|r| {
            !muted.contains(&r.turn_id) && r.turn_id == h.turn_id && r.raw_text.contains(&h.quote)
        })
    });
    let lines = text.lines().collect::<Vec<_>>();
    for topic in &mut state.topics {
        topic.related.retain(|h| {
            rows.iter().any(|r| {
                !muted.contains(&r.turn_id)
                    && r.turn_id == h.turn_id
                    && r.raw_text.contains(&h.quote)
            })
        });
        let mut valid = true;
        for key in ["question", "asked", "evidence"] {
            if let Some(v) = topic.fields.get_mut(key)
                && !refresh(v, &lines, rows)
            {
                topic.fields.remove(key);
                valid = false;
            }
        }
        if !valid {
            if topic.fields.get("manual") != Some(&Value::Bool(true)) {
                topic.status = TopicStatus::Open;
            }
            topic.detail.clear();
            topic.quote.clear();
            for key in ["known", "progress", "gaps", "evidence", "asked", "kind"] {
                topic.fields.remove(key);
            }
        }
    }
    if let Some(reviews) = state
        .memory
        .get_mut("reviews")
        .and_then(Value::as_array_mut)
    {
        reviews.retain_mut(|r| {
            ["question", "asked", "evidence"]
                .iter()
                .all(|&key| r.get_mut(key).is_none_or(|v| refresh(v, &lines, rows)))
        });
    }
}

pub(super) fn corrections(
    data: &Value,
    sent: &[crate::store::TranscriptTurn],
) -> Vec<crate::store::TranscriptTurn> {
    let mut updates = vec![];
    for candidate in data["corrections"].as_array().into_iter().flatten() {
        let Some(confidence) = candidate["confidence"]
            .as_f64()
            .filter(|n| (0.95..=1.).contains(n))
        else {
            continue;
        };
        let vocabulary = match candidate.get("vocabulary") {
            Some(Value::Bool(v)) => *v,
            None => false,
            _ => continue,
        };
        let heard = field(candidate, "heard", 120);
        let likely = field(candidate, "likely", 120);
        let reason = field(candidate, "reason", 300);
        if heard == likely
            || hint_key(&heard).is_empty()
            || hint_key(&likely).is_empty()
            || reason.is_empty()
            || likely.contains(['\n', '\r'])
            || likely.split_whitespace().count() > 6
        {
            continue;
        }
        let Some(row) = sent.iter().find(|r| {
            r.turn_id == candidate["turn_id"].as_u64().unwrap_or(0)
                && r.manual_edit.is_none()
                && r.correction.is_none()
                && r.raw_text.matches(&heard).count() == 1
        }) else {
            continue;
        };
        if updates
            .iter()
            .any(|r: &crate::store::TranscriptTurn| r.turn_id == row.turn_id)
        {
            continue;
        }
        let (left, right) = row.raw_text.split_once(&heard).unwrap();
        if left.ends_with(char::is_alphanumeric) || right.starts_with(char::is_alphanumeric) {
            continue;
        }
        let mut next = row.clone();
        next.display_text = format!("{left}{likely}{right}");
        next.correction = Some(crate::store::Correction {
            vocabulary,
            heard,
            likely,
            reason,
            confidence,
            source: "memory".into(),
        });
        updates.push(next);
    }
    updates
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_resolutions_survive_reopen_but_new_evidence_is_exact() {
        let mut state = MeetingTopics {
            memory: json!({"resolved_hints":[
              {"turn_id":1,"quote":"ada signs off"},{"turn_id":1,"quote":"ada signs off","exact":true}
            ]}),
            ..Default::default()
        };
        reconcile(&mut state, "[00:02] Ada · Ada signs off.");
        assert_eq!(state.memory["resolved_hints"].as_array().unwrap().len(), 1);
        assert!(state.memory["resolved_hints"][0]["exact"].is_null());
        reconcile(&mut state, "[00:02] Ada · No approval.");
        assert!(
            state.memory["resolved_hints"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn correction_requires_a_model_vocabulary_decision() {
        let row = crate::store::TranscriptTurn::new(73, "Example");
        for (likely, expected) in [
            ("prompt od hintów", false),
            ("Nvidia", true),
            ("pyannote", true),
            ("Terra", true),
            ("den neuen Dienst", false),
            ("v nové verzi", false),
        ] {
            let mut data = json!({"corrections":[{"turn_id":73,"heard":"Example","likely":likely,"confidence":0.99,"reason":"context","vocabulary":expected}]});
            let rows = std::slice::from_ref(&row);
            let accepted = corrections(&data, rows);
            assert_eq!(accepted[0].visible(), likely);
            assert_eq!(
                accepted[0].correction.as_ref().unwrap().vocabulary,
                expected
            );
            data["corrections"][0]["vocabulary"] = json!("true");
            assert!(corrections(&data, rows).is_empty());
            data["corrections"][0]
                .as_object_mut()
                .unwrap()
                .remove("vocabulary");
            let legacy = corrections(&data, rows);
            assert_eq!(legacy[0].visible(), likely);
            assert!(!legacy[0].correction.as_ref().unwrap().vocabulary);
        }
    }

    #[test]
    fn multilingual_notes_require_exact_local_evidence() {
        for fact in [
            "Test trwał 30 sekund",
            "It took 30 seconds",
            "Es dauerte 30 Sekunden",
            "Trvalo to 30 sekund",
        ] {
            let mut s = MeetingTopics::default();
            let turns = [
                json!({"speaker":"Ja","turn_id":1,"text":fact}),
                json!({"speaker":"Ada","turn_id":2,"text":fact}),
            ];
            let data = json!({"phase":"discussion","changes":[],"spoken_notes":[
                {"turn_id":1,"quote":fact,"text":fact},
                {"turn_id":2,"quote":fact,"text":fact},
                {"turn_id":3,"quote":fact,"text":"x"},
                {"turn_id":1,"quote":" ","text":"x"},
                {"turn_id":1,"quote":"unquoted","text":"x"},
                {"turn_id":1,"quote":fact,"text":"  "}],
                "highlights":[{"turn_id":2,"kind":"observation","text":fact,"quote":fact}]});
            for _ in 0..2 {
                merge(&mut s, &[], &turns, 0..2, &data).unwrap();
            }
            assert_eq!(
                s.memory["spoken_notes"],
                json!([{"turn_id":1,"quote":fact,"text":fact}])
            );
            assert_eq!(s.highlights.len(), 1);
            let mut stale = MeetingTopics::default();
            merge(&mut stale, &[], &turns, 1..2, &data).unwrap();
            assert!(stale.memory["spoken_notes"].is_null());
        }
    }

    #[test]
    fn typed_highlights_validate_quotes_and_survive_reopen() {
        let mut state = MeetingTopics::default();
        let data = json!({"phase":"discussion","changes":[],"highlights":[
            {"turn_id":77,"quote":"fix this","kind":"action","text":"Repair search","owner":"Ada","deadline":"Friday"},
            {"turn_id":77,"quote":"unspoken","kind":"decision","text":"Approved"},
            {"turn_id":99,"quote":"fix this","kind":"action","text":"Other turn"},
            {"turn_id":77,"quote":"fix this","kind":"guess","text":"Invalid"}
        ]});
        let turns = [json!({"turn_id":77,"text":"Ada, could you fix this by Friday?"})];
        for _ in 0..2 {
            merge(&mut state, &[], &turns, 0..1, &data).unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        crate::store::save_topics(dir.path(), &state).unwrap();
        let mut state = crate::store::topics(dir.path()).unwrap();
        assert_eq!(state.highlights.len(), 1);
        let h = &state.highlights[0];
        assert_eq!(h.kind, Kind::Action);
        assert_eq!(
            (&*h.owner, &*h.deadline, h.turn_id, &*h.quote),
            ("Ada", "Friday", 77, "fix this")
        );
        assert!(duplicates_note(&h.text, "Other\n- Repair search."));
        reconcile_turns(&mut state, "", &[]);
        assert!(state.highlights.is_empty());
    }
    fn turns() -> Vec<Value> {
        vec![
            json!({"index":0,"time":"49:43","speaker":"Ja","text":"Which databases? Who designed the schema?"}),
            json!({"index":1,"time":"49:59","speaker":"Adam","text":"I use PostgreSQL."}),
        ]
    }
    fn change(title: &str) -> Value {
        json!({"title":title,"intent":title,"asked":0,"turn":1,"quote":"I use PostgreSQL.","state":"answered","known":"Uses PostgreSQL","gaps":[]})
    }
    fn analyze(changes: Vec<Value>) -> MeetingTopics {
        let mut state = MeetingTopics::default();
        merge(
            &mut state,
            &[],
            &turns(),
            0..2,
            &json!({"phase":"discussion","changes":changes}),
        )
        .unwrap();
        state
    }
    #[test]
    fn only_sent_review_keys_retire() {
        let mut state = analyze(vec![change("Database")]);
        let before = state.topics.clone();
        let sent = state.memory["reviews"].as_array().unwrap().clone();
        let mut later = sent[0].clone();
        later["evidence"]["turn_id"] = json!(42);
        let mut other = sent[0].clone();
        other["quote"] = json!("Another quote");
        state.memory["reviews"]
            .as_array_mut()
            .unwrap()
            .extend([later.clone(), other.clone()]);
        verify_sent(&mut state, &before, &[], &sent);
        assert_eq!(state.memory["reviews"], json!([later, other]));
    }

    #[test]
    fn one_question_has_independent_gaps_and_checks() {
        let mut state = analyze(vec![
            change("Database"),
            change("Schema design"),
            change("Index design"),
            change("Index design!"),
        ]);
        assert_eq!(state.topics.len(), 3);
        assert_eq!(state.memory["reviews"].as_array().unwrap().len(), 3);
        let before = state.topics.clone();
        let checks=(0..3).map(|i|json!({"id":before[i].fields["id"],"proof":"PostgreSQL","complete":i!=1,"relevant":true,"reason":if i==2{""}else{"Confirmed"}})).collect::<Vec<_>>();
        verify(&mut state, &before, &checks);
        assert!(!open(&state.topics[0]));
        assert!(open(&state.topics[1]) && open(&state.topics[2]));
        assert_eq!(state.topics[0].fields["question"]["time"], "49:43");
        assert_eq!(state.topics[0].fields["evidence"]["time"], "49:59");
    }
    #[test]
    fn manual_state_wins_and_corrected_automatic_evidence_reopens() {
        let mut state = analyze(vec![change("Database"), change("Schema")]);
        let before = state.topics.clone();
        state.topics[1].status = TopicStatus::Deferred;
        state.topics[1].fields.insert("manual".into(), json!(true));
        let checks=before.iter().map(|t|json!({"id":t.fields["id"],"proof":"PostgreSQL","complete":true,"relevant":true,"reason":"Answered"})).collect::<Vec<_>>();
        verify(&mut state, &before, &checks);
        assert!(matches!(state.topics[1].status, TopicStatus::Deferred));
        let text = "[49:43] Ja · Which databases? Who designed the schema?\n[49:59] Ewa · I use PostgreSQL.";
        reconcile(&mut state, text);
        assert_eq!(state.topics[0].fields["evidence"]["speaker"], "Ewa");
        assert!(!open(&state.topics[0]));
        reconcile(&mut state, &text.replace("PostgreSQL", "MySQL"));
        assert!(open(&state.topics[0]));
        assert!(matches!(state.topics[1].status, TopicStatus::Deferred));
    }
    #[test]
    fn tangent_and_unrelated_remote_answers_do_not_create_an_agenda() {
        let mut state = MeetingTopics::default();
        let mut remote = turns();
        remote[0]["speaker"] = json!("Ada");
        for phase in ["listening", "tangent", "discussion"] {
            merge(&mut state,&[],&remote,0..2,&json!({"phase":phase,"focus":"Now","purpose":"Old","changes":[change("Unrelated")]})).unwrap();
            assert!(state.topics.is_empty());
            if phase == "listening" {
                assert_eq!(state.memory["purpose"], "Now");
            }
        }
        assert!(
            merge(
                &mut state,
                &[],
                &remote,
                0..2,
                &json!({"phase":"invalid","changes":[]})
            )
            .is_none()
        );
    }
    #[test]
    fn listening_topics_keep_evidence_without_a_goal_and_update_in_place() {
        let mut state = MeetingTopics::default();
        let turns = vec![
            json!({"index":0,"turn_id":34,"speaker":"Ada","text":"The library opens on Tuesday."}),
            json!({"index":1,"turn_id":35,"speaker":"Ada","text":"The opening moved to Wednesday."}),
        ];
        let first = json!({"title":"Library opening","intent":"Track the opening date","turn":0,"quote":"opens on Tuesday","known":"Opening on Tuesday","state":"open","gaps":[]});
        let mut unsupported = first.clone();
        unsupported["title"] = json!("Unrelated");
        unsupported["quote"] = json!("never said");
        merge(
            &mut state,
            &[],
            &turns,
            0..1,
            &json!({"phase":"listening","changes":[unsupported,first]}),
        )
        .unwrap();
        assert_eq!(state.topics.len(), 1);
        assert!(open(&state.topics[0]));
        assert_eq!(state.topics[0].fields["evidence"]["turn_id"], 34);
        let before = state.topics.clone();
        let update = json!({"id":before[0].fields["id"],"turn":1,"quote":"moved to Wednesday","known":"Opening on Wednesday","state":"partial","gaps":["At what time?"]});
        merge(
            &mut state,
            &before,
            &turns,
            1..2,
            &json!({"phase":"listening","changes":[update]}),
        )
        .unwrap();
        assert_eq!(state.topics.len(), 1);
        assert_eq!(state.topics[0].fields["evidence"]["turn_id"], 35);
        assert_eq!(state.topics[0].detail, "At what time?");
    }
    #[test]
    fn quoted_negative_answer_requires_a_second_pass() {
        let mut state = analyze(vec![change("Design")]);
        let before = state.topics.clone();
        let mut turns = turns();
        turns.push(json!({"index":2,"speaker":"Adam","time":"50:18","text":"I did not."}));
        let changes = json!({"phase":"return","changes":[{"id":before[0].fields["id"],"state":"negative","turn":2,"known":"Someone else did","quote":"I did not."}]});
        merge(&mut state, &before, &turns, 2..3, &changes).unwrap();
        assert!(open(&state.topics[0]));
        verify(
            &mut state,
            &before,
            &[
                json!({"id":before[0].fields["id"],"relevant":true,"complete":true,"proof":"did not","reason":"Explicit negative"}),
            ],
        );
        assert_eq!(state.topics[0].fields["progress"], "negative");
        assert!(!open(&state.topics[0]));
    }
}
