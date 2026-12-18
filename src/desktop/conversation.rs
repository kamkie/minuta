//! Apply proposed changes only against the completed turns sent for analysis.
use super::{
    actions, hint_key,
    store::{MeetingTopics, Topic, TopicStatus},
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
    json!({"quote":quote,"time":turn["time"],"speaker":turn["speaker"],"index":turn["index"]})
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

pub(super) fn merge(
    state: &mut MeetingTopics,
    before: &[Topic],
    turns: &[Value],
    new: Range<usize>,
    data: &Value,
) -> Option<()> {
    let changes = data["changes"].as_array()?;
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
    if matches!(phase.as_str(), "listening" | "tangent") {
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
        if old.is_none()
            && (key.is_empty()
                || intent.is_empty()
                || removed(memory, &title)
                || state.topics.iter().any(|t| hint_key(&t.title) == key)
                || (remote && state.goal.trim().is_empty()))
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
        if !resolved && gaps.is_empty() {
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
        reviews.retain(|r| {
            r["id"] != item.fields["id"]
                && hint_key(r["title"].as_str().unwrap_or_default()) != hint_key(&item.title)
        });
        if resolved || remote {
            item.status = if !resolved {
                TopicStatus::Open
            } else if status == "deferred" {
                TopicStatus::Deferred
            } else {
                TopicStatus::Covered
            };
            reviews.push(json!(item));
        } else if let Some(i) = current {
            state.topics[i] = item;
        } else {
            state.topics.push(item);
        }
    }
    memory["reviews"] = json!(reviews);
    Some(())
}

pub(super) fn verify(state: &mut MeetingTopics, before: &[Topic], checks: &[Value]) {
    let reviews = state.memory["reviews"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for review in reviews {
        let Some(check) = checks
            .iter()
            .find(|c| c["id"].is_string() && c["id"] == review["id"])
        else {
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
                *item = candidate;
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
        state.memory["reviews"] = json!([]);
    }
}

fn refresh(v: &mut Value, lines: &[&str]) -> bool {
    let Some(quote) = v["quote"].as_str() else {
        return true;
    };
    let same = |line: &str| {
        let (time, speaker, text) = actions::split_line(line);
        v["time"] == time && (v["speaker"] == "Ja") == (speaker == "Ja") && text.contains(quote)
    };
    let Some(i) = v["index"]
        .as_u64()
        .map(|n| n as usize)
        .filter(|&i| lines.get(i).is_some_and(|l| same(l)))
        .or_else(|| lines.iter().position(|l| same(l)))
    else {
        return false;
    };
    v["index"] = json!(i);
    v["speaker"] = json!(actions::split_line(lines[i]).1);
    true
}

pub(super) fn reconcile(state: &mut MeetingTopics, text: &str) {
    let lines = text.lines().collect::<Vec<_>>();
    for topic in &mut state.topics {
        let mut valid = true;
        for key in ["question", "asked", "evidence"] {
            if let Some(v) = topic.fields.get_mut(key)
                && !refresh(v, &lines)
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
            for key in ["known", "progress", "gaps", "evidence", "asked"] {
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
                .all(|&key| r.get_mut(key).is_none_or(|v| refresh(v, &lines)))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn tangent_and_passive_presentation_do_not_create_an_agenda() {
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
