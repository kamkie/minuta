//! Fold quoted facts into the same durable rows as manually tracked subjects.
use super::{
    actions, conversation, hint_key,
    store::{Highlight, Kind, MeetingTopics, Topic, TopicStatus, TranscriptTurn},
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

// A brief interruption or a speaker switch isn't narration. Look for sustained
// playback under multiple distinct mic turns, and let the signal age out.
pub(super) fn commentary(rows: &[TranscriptTurn]) -> bool {
    let Some(end) = rows
        .iter()
        .rev()
        .take(12)
        .filter_map(|r| r.span.map(|s| s.end))
        .max()
    else {
        return false;
    };
    let start = end.saturating_sub(45000);
    let spans = rows
        .iter()
        .rev()
        .filter_map(|r| r.span)
        .take_while(|s| s.end > start)
        .collect::<Vec<_>>();
    let remote = spans.iter().filter(|s| s.source == 1).collect::<Vec<_>>();
    let duration = remote
        .iter()
        .map(|s| s.end.saturating_sub(start.max(s.start)))
        .sum::<u64>();
    if duration < 15000 {
        return false;
    }
    let mut count = 0;
    let mut overlap = 0;
    for mic in spans.iter().filter(|s| s.source == 0) {
        let together = remote
            .iter()
            .map(|s| {
                s.end
                    .min(mic.end)
                    .saturating_sub(s.start.max(mic.start).max(start))
            })
            .sum::<u64>();
        if together >= 1200 {
            count += 1;
            overlap += together;
        }
    }
    count >= 2 && overlap >= 5500 && (duration * 3 >= 2 * (end - start) || overlap >= 10000)
}

pub(super) fn mic_only(rows: &[TranscriptTurn]) -> bool {
    !rows.is_empty() && rows.iter().all(|r| r.span.is_some_and(|s| s.source == 0))
}

pub(super) fn focus(rows: &[TranscriptTurn]) -> Option<&TranscriptTurn> {
    if !commentary(rows) {
        return None;
    }
    rows.iter()
        .rev()
        .find(|r| r.span.is_some_and(|s| s.source == 0))
}

pub(super) fn local(topic: &Topic) -> bool {
    ["question", "asked", "evidence"]
        .iter()
        .any(|key| topic.fields.get(*key).is_some_and(|e| e["speaker"] == "Ja"))
}

pub(super) fn keywords(s: &str) -> HashSet<String> {
    hint_key(s)
        .split_whitespace()
        .filter(|w| {
            w.chars().count() >= 4
                && !matches!(
                    *w,
                    "this"
                        | "that"
                        | "they"
                        | "there"
                        | "their"
                        | "would"
                        | "should"
                        | "about"
                        | "with"
                        | "from"
                        | "have"
                        | "into"
                        | "when"
                        | "what"
                        | "were"
                        | "will"
                        | "also"
                        | "says"
                        | "speaker"
                        | "presenter"
                        | "plans"
                        | "very"
                        | "just"
                        | "than"
                        | "then"
                        | "more"
                        | "only"
                        | "other"
                        | "something"
                        | "teraz"
                        | "jest"
                        | "jako"
                        | "które"
                        | "tego"
                        | "żeby"
                        | "przez"
                )
        })
        .map(|w| w.trim_end_matches('s').chars().take(7).collect())
        .collect()
}

fn affinity(topic: &Topic, h: &Highlight, words: &HashSet<String>, mic: bool) -> usize {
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
    // Only observations use fuzzy matching. Two separate actions or questions
    // can share the same words, deadline or even a transcript turn.
    if h.kind != Kind::Observation || !h.subject.is_empty() {
        return 0;
    }
    let count = |s: &str| keywords(s).intersection(words).count();
    let score = count(&topic.title)
        .max(count(&topic.detail))
        .max(count(&topic.quote))
        .max(
            topic
                .related
                .iter()
                .map(|v| count(&v.text).max(count(&v.quote)))
                .max()
                .unwrap_or_default(),
        );
    if score >= 2 { score.min(50) } else { 0 }
}

fn attach(topic: &mut Topic, mut h: Highlight, evidence: Value) {
    let replaces = std::mem::take(&mut h.replaces);
    h.topic.clear();
    h.subject.clear();
    if let Some(old) = topic
        .related
        .iter_mut()
        .find(|old| old.text == replaces || hint_key(&old.text) == hint_key(&h.text))
    {
        if topic.fields.get("standalone") == Some(&Value::Bool(true))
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

pub(super) fn consolidate(
    state: &mut MeetingTopics,
    rows: &[TranscriptTurn],
    transcript: &str,
    manual: &str,
    legacy: bool,
) {
    if state.highlights.is_empty() && !legacy {
        return;
    }
    let indexed = rows
        .iter()
        .zip(transcript.lines())
        .enumerate()
        .map(|(i, (r, line))| (r.turn_id, (i, r, line)))
        .collect::<HashMap<_, _>>();
    // A previous build could mark a mic question as answered by an unrelated
    // background clip. Preserve manual decisions and the original question.
    if legacy {
        for t in &mut state.topics {
            if matches!(t.status, TopicStatus::Covered)
                && t.fields.get("manual") == Some(&Value::Bool(false))
                && let Some(q) = t
                    .fields
                    .get("question")
                    .filter(|q| q["speaker"] == "Ja")
                    .cloned()
                && let Some(e) = t.fields.get("evidence")
                && e["speaker"].as_str().is_some_and(|s| s.ends_with("(?)"))
                && let Some((i, _, _)) = e["turn_id"].as_u64().and_then(|id| indexed.get(&id))
                && commentary(&rows[..=*i])
            {
                t.status = TopicStatus::Open;
                t.detail.clear();
                t.quote = q["quote"].as_str().unwrap_or_default().into();
                t.fields.insert("evidence".into(), q);
                t.fields.insert("progress".into(), json!("open"));
                t.fields.remove("known");
            }
        }
    }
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
        let words = keywords(&format!("{} {}", h.text, h.quote));
        let best = state
            .topics
            .iter()
            .enumerate()
            .map(|(n, t)| (affinity(t, &h, &words, mic), n))
            .filter(|(score, _)| *score > 0)
            .max();
        if let Some((score, n)) = best {
            let target = &mut state.topics[n];
            if legacy || conversation::open(target) {
                attach(target, h, evidence);
                continue;
            }
            // Respect closed subjects without swallowing a new, loosely related fact.
            if score >= 80 {
                continue;
            }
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
        fields.insert("standalone".into(), json!(true));
        fields.insert("kind".into(), json!(h.kind));
        fields.insert("evidence".into(), evidence.clone());
        let mut topic = Topic {
            title: title.clone(),
            detail: String::new(),
            quote: h.quote.clone(),
            status: TopicStatus::Open,
            fields,
            related: vec![],
        };
        attach(&mut topic, h, evidence);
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
    fn commentary_requires_repeated_overlap_and_expires() {
        let (_, mut rows) = sample();
        assert!(!commentary(&rows[..2]));
        assert_eq!(focus(&rows).unwrap().turn_id, 3);
        rows[3].span = Some(TurnSpan {
            source: 1,
            start: 60000,
            end: 80000,
        });
        assert!(!commentary(&rows));
    }

    #[test]
    fn updates_share_one_lifecycle_and_retain_distinct_evidence() {
        let (text, rows) = sample();
        let mut state:MeetingTopics=serde_json::from_value(json!({"topics":[],"highlights":[
            {"kind":"observation","turn_id":2,"text":"Add search filters","quote":"search filters"},
            {"kind":"observation","turn_id":3,"text":"Remember search filters","quote":"Search filters"},
            {"kind":"question","turn_id":3,"text":"Who owns the search filters?","quote":"Search filters"},
            {"kind":"action","turn_id":2,"text":"Text I already wrote","quote":"better"}
        ]})).unwrap();
        consolidate(&mut state, &rows, &text, "• Text I already wrote", false);
        assert_eq!(state.topics.len(), 2);
        assert_eq!(state.topics[0].related.len(), 2);
        let id = state.topics[0].fields["id"].clone();
        let update = json!({"kind":"observation","turn_id":3,"topic":id,"text":"Keep the last query","quote":"last query","replaces":"Remember search filters"});
        state
            .highlights
            .push(serde_json::from_value(update.clone()).unwrap());
        consolidate(&mut state, &rows, &text, "", false);
        assert_eq!(state.topics[0].related[1].text, "Keep the last query");
        state.topics[0].status = TopicStatus::Deferred;
        state
            .highlights
            .push(serde_json::from_value(update).unwrap());
        consolidate(&mut state, &rows, &text, "", false);
        assert!(matches!(state.topics[0].status, TopicStatus::Deferred));
        assert_eq!(state.topics.len(), 2);
    }
}
