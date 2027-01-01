//! Fold quoted facts into the same durable rows as manually tracked subjects.
use super::{
    actions, conversation, hint_key,
    store::{Highlight, MeetingTopics, Topic, TopicStatus, TranscriptTurn},
};
use serde_json::{Value, json};
use std::collections::HashMap;

pub(super) fn overlap(rows: &[TranscriptTurn]) -> bool {
    let Some(last) = rows.last().and_then(|r| r.span) else {
        return false;
    };
    rows.iter().rev().skip(1).any(|r| {
        r.span
            .is_some_and(|s| s.source != last.source && s.start < last.end && last.start < s.end)
    })
}

pub(super) fn mic_only(rows: &[TranscriptTurn]) -> bool {
    let Some(last) = rows.last().and_then(|r| r.span) else {
        return false;
    };
    let since = last.start.saturating_sub(15_000);
    last.source == 0
        && rows
            .iter()
            .rev()
            .all(|r| r.span.is_some_and(|s| s.source == 0 || s.end < since))
}

pub(super) fn topic_key(topic: &Topic) -> String {
    topic
        .fields
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&topic.title)
        .to_owned()
}

fn affinity(topic: &Topic, h: &Highlight, mic: bool) -> usize {
    if !h.topic.is_empty() && topic.fields.get("id") == Some(&json!(h.topic)) {
        return 100;
    }
    let same_channel = topic
        .fields
        .get("evidence")
        .is_none_or(|e| (e["speaker"] == "Ja") == mic);
    if !same_channel {
        return 0;
    }
    let same_title = hint_key(&topic.title) == hint_key(&h.text)
        || !h.subject.is_empty() && hint_key(&topic.title) == hint_key(&h.subject);
    if same_title {
        return 90;
    }
    if !h.replaces.is_empty() && topic.related.iter().any(|old| old.text == h.replaces) {
        return 85;
    }
    if topic.fields.get("standalone") != Some(&Value::Bool(true))
        && topic.fields.get("evidence").is_some_and(|e| {
            e["turn_id"] == h.turn_id
                && e["quote"]
                    .as_str()
                    .is_some_and(|q| q.contains(&h.quote) || h.quote.contains(q))
        })
    {
        return 80;
    }
    0
}

pub(super) struct Ambiguous;

// Independent actions can have identical text after Undo. Only competing
// actions require an explicit ID. Other facts keep their first text match.
pub(super) fn target(
    rows: &[Highlight],
    id: &str,
    replaces: &str,
    text: &str,
) -> Result<Option<usize>, Ambiguous> {
    if !id.is_empty()
        && let Some(i) = rows.iter().position(|old| old.entry_id == id)
    {
        return Ok(Some(i));
    }
    fn select(
        rows: &[Highlight],
        matches: impl Fn(&Highlight) -> bool,
    ) -> Result<Option<usize>, Ambiguous> {
        let mut first = None;
        let mut saw_action = false;
        for (i, row) in rows.iter().enumerate().filter(|(_, h)| matches(h)) {
            first.get_or_insert(i);
            if row.kind == super::store::Kind::Action {
                if saw_action {
                    return Err(Ambiguous);
                }
                saw_action = true;
            }
        }
        Ok(first)
    }
    if !replaces.is_empty()
        && let Some(i) = select(rows, |h| h.text == replaces)?
    {
        return Ok(Some(i));
    }
    let key = hint_key(text);
    select(rows, |h| hint_key(&h.text) == key)
}

pub(super) fn attach(memory: &mut Value, topic: &mut Topic, mut h: Highlight, evidence: Value) {
    let replaces = std::mem::take(&mut h.replaces);
    h.topic.clear();
    h.subject.clear();
    let rows = &mut topic.related;
    let Ok(target) = target(rows, &h.entry_id, &replaces, &h.text) else {
        return;
    };
    if let Some(i) = target {
        h.entry_id.clone_from(&rows[i].entry_id);
        if h.kind == super::store::Kind::Action && h.intent.is_empty() {
            h.intent.clone_from(&rows[i].intent);
        }
    }
    if h.entry_id.is_empty() {
        let next = topic.fields.entry("next_entry").or_insert(json!(0));
        let slot = next.as_u64().unwrap_or_default();
        h.entry_id = format!("e{}-{slot}", h.turn_id);
        *next = json!(slot.saturating_add(1));
    }
    if let Some(index) = target {
        let prior = &topic.related[index];
        let changed = prior.text != h.text || prior.turn_id != h.turn_id || prior.quote != h.quote;
        if changed || prior.kind != h.kind {
            conversation::deferral::forget(memory, topic, index);
        }
        let old = &mut topic.related[index];
        if h.kind == super::store::Kind::Action {
            h.folded_tasks = std::mem::take(&mut old.folded_tasks);
        }
        if changed
            && let Some(previous) = topic
                .fields
                .get_mut("timeline")
                .and_then(Value::as_array_mut)
                .and_then(|rows| {
                    rows.iter_mut()
                        .find(|v| v["turn_id"] == old.turn_id && v["quote"] == old.quote)
                })
        {
            if !previous["revisions"].is_array() {
                previous["revisions"] = json!([]);
            }
            // A change of source alone transfers ownership of the original
            // quote. Only a change in wording has earlier text to display.
            let mut revision = json!({"entry_id":h.entry_id});
            if old.text != h.text {
                revision["text"] = json!(old.text);
            }
            let revisions = previous["revisions"].as_array_mut().unwrap();
            if !revisions.contains(&revision) {
                revisions.push(revision);
            }
        }
        let tracked = topic.fields.contains_key("question")
            || topic.fields.contains_key("asked")
            || topic.fields.contains_key("known")
            || topic
                .fields
                .get("gaps")
                .and_then(Value::as_array)
                .is_some_and(|g| !g.is_empty());
        if !tracked
            && topic
                .fields
                .get("evidence")
                .is_some_and(|e| e["turn_id"] == old.turn_id && e["quote"] == old.quote)
        {
            if topic.title == old.text {
                topic.title = h.text.clone();
            }
            topic.fields.insert("kind".into(), json!(h.kind));
            topic.fields.insert("evidence".into(), evidence);
            topic.quote.clone_from(&h.quote);
        }
        *old = h;
    } else {
        topic.related.push(h);
    }
}

/// Import the flat notes in older saved meetings. Live updates go through conversation::merge.
pub(super) fn import_notes(
    state: &mut MeetingTopics,
    rows: &[TranscriptTurn],
    transcript: &str,
    manual: &str,
) {
    if state.highlights.is_empty() {
        return;
    }
    let indexed = rows
        .iter()
        .zip(transcript.lines())
        .enumerate()
        .map(|(i, (r, line))| (r.turn_id, (i, r, line)))
        .collect::<HashMap<_, _>>();
    for h in std::mem::take(&mut state.highlights) {
        let Some(&(i, row, line)) = indexed.get(&h.turn_id) else {
            continue;
        };
        if !row.raw_text.contains(&h.quote) || conversation::duplicates_note(&h.text, manual) {
            continue;
        }
        let (time, speaker, _) = actions::split_line(line);
        let title = if h.subject.is_empty() {
            &h.text
        } else {
            &h.subject
        };
        if conversation::removed(&state.memory, title)
            || conversation::removed(&state.memory, &h.text)
        {
            continue;
        }
        let evidence =
            json!({"index":i,"turn_id":h.turn_id,"speaker":speaker,"time":time,"quote":h.quote});
        let mic = speaker == "Ja";
        let best = state
            .topics
            .iter()
            .enumerate()
            .map(|(n, t)| (affinity(t, &h, mic), n))
            .filter(|(score, _)| *score > 0)
            .max();
        if let Some((_, n)) = best {
            let target = &mut state.topics[n];
            attach(&mut state.memory, target, h, evidence);
            continue;
        }
        let mut fields = serde_json::Map::new();
        let mut serial = 0;
        let id = loop {
            let id = format!("note-{}-{serial}", h.turn_id);
            if !state
                .topics
                .iter()
                .any(|t| t.fields.get("id").is_some_and(|v| *v == id))
            {
                break id;
            }
            serial += 1;
        };
        fields.insert("id".into(), json!(id));
        fields.insert("standalone".into(), json!(true)); // compatibility for old flat notes only
        fields.insert("kind".into(), json!(h.kind));
        fields.insert("evidence".into(), evidence.clone());
        let mut topic = Topic {
            title: title.clone(),
            detail: String::new(),
            quote: h.quote.clone(),
            status: TopicStatus::Open,
            fields,
            related: vec![],
            questions: vec![],
        };
        attach(&mut state.memory, &mut topic, h, evidence);
        state.topics.push(topic);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::store::TurnSpan;
    pub(in crate::desktop) fn sample() -> (String, Vec<TranscriptTurn>) {
        let rows = [
            (1, 0, 18000, "This lecture continues."),
            (0, 4000, 8000, "We need better search filters."),
            (
                0,
                12000,
                17000,
                "Search filters should remember the last query.",
            ),
            (1, 18000, 26000, "We have approved the lunch menu."),
        ];
        let text = rows
            .iter()
            .map(|(src, start, _, s)| {
                format!(
                    "[00:{:02}] {} · {s}",
                    start / 1000,
                    if *src == 0 { "Ja" } else { "Ada" }
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let turns = rows
            .into_iter()
            .enumerate()
            .map(|(i, (source, start, end, s))| {
                let mut r = TranscriptTurn::new(i as u64 + 1, s);
                r.span = Some(TurnSpan { start, end, source });
                r
            })
            .collect();
        (text, turns)
    }

    #[test]
    fn overlapping_remote_is_a_participant() {
        let (_, rows) = sample();
        assert!(mic_only(&rows[1..3]));
        assert!(!mic_only(&rows));
        let mut returning = rows.clone();
        let mut local = rows[1].clone();
        local.span = Some(TurnSpan {
            source: 0,
            start: 48_000,
            end: 49_000,
        });
        returning.push(local);
        assert!(mic_only(&returning));
    }

    #[test]
    fn correcting_a_fact_preserves_the_open_question() {
        let mut topic: Topic = serde_json::from_value(json!({
            "title":"Search","status":"open","kind":"question","quote":"filters",
            "gaps":["Which filters?"],"evidence":{"turn_id":2,"quote":"filters"},
            "related":[{"kind":"observation","turn_id":2,"text":"Search","quote":"filters"}]
        }))
        .unwrap();
        let fact=serde_json::from_value(json!({"kind":"observation","turn_id":3,"text":"Last query","quote":"last query","replaces":"Search"})).unwrap();
        attach(
            &mut Value::Null,
            &mut topic,
            fact,
            json!({"turn_id":3,"quote":"last query"}),
        );
        assert_eq!(topic.related[0].turn_id, 3);
        assert_eq!(topic.title, "Search");
        assert_eq!(topic.fields["kind"], "question");
        assert_eq!(topic.fields["evidence"]["turn_id"], 2);
        assert_eq!(topic.quote, "filters");
    }
    #[test]
    fn legacy_flat_notes_retain_distinct_evidence() {
        let (text, rows) = sample();
        let mut state:MeetingTopics=serde_json::from_value(json!({"topics":[],"highlights":[
            {"kind":"observation","turn_id":2,"subject":"Search","text":"Add search filters","quote":"search filters"},
            {"kind":"observation","turn_id":3,"subject":"Search","text":"Remember search filters","quote":"Search filters"},
            {"kind":"question","turn_id":3,"text":"Who owns the search filters?","quote":"Search filters"},
            {"kind":"action","turn_id":2,"text":"Text I already wrote","quote":"better"}
        ]})).unwrap();
        import_notes(&mut state, &rows, &text, "• Text I already wrote");
        assert_eq!(state.topics.len(), 2);
        assert_eq!(state.topics[0].related.len(), 2);
        let id = state.topics[0].fields["id"].clone();
        let update = json!({"kind":"observation","turn_id":3,"topic":id,"text":"Keep the last query","quote":"last query","replaces":"Remember search filters"});
        state
            .highlights
            .push(serde_json::from_value(update.clone()).unwrap());
        import_notes(&mut state, &rows, &text, "");
        assert_eq!(state.topics[0].related[1].text, "Keep the last query");
    }
}
