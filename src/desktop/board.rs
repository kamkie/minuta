//! Fold quoted facts into the same durable rows as manually tracked subjects.
use super::{
    actions, conversation, hint_key,
    store::{Highlight, Kind, MeetingTopics, Topic, TopicStatus, TranscriptTurn},
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub(super) fn spoken_note(raw: &str) -> Option<&str> {
    static NOTE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)^(?:(?:proszę|please|minuta)[, ]+)?(?:zanotuj|zapisz(?: w notat(?:ce|kach)|,? że)|zrób notatkę|note (?:down|that)|take a note|(?:czy )?(?:mógłbyś|mogłabyś|możesz)\b.{0,75}?\b(?:w notatce|zanotować|zapisać).{0,35}?napisać(?:,? od razu)?)[,: ]+(?:(?:że|that)\s+)?(?:od razu,? że )?(.+)$").unwrap()
    });
    let fact = NOTE
        .captures(raw.trim())?
        .get(1)?
        .as_str()
        .trim()
        .trim_end_matches('?')
        .trim();
    (!fact.is_empty()).then_some(fact)
}
pub(super) fn ui_command(text: &str) -> bool {
    matches!(
        hint_key(text).as_str(),
        "zrób countdown"
            | "zrób odliczanie"
            | "uruchom odliczanie"
            | "start countdown"
            | "start a countdown"
            | "start the countdown"
    )
}

pub(super) fn spoken_notes(rows: &[TranscriptTurn], text: &str) -> Vec<Value> {
    rows.iter()
        .zip(text.lines())
        .filter_map(|(r, line)| {
            if !r
                .span
                .map_or_else(|| actions::split_line(line).1 == "Ja", |s| s.source == 0)
            {
                return None;
            }
            let fact = spoken_note(r.visible())?;
            Some(json!({"turn_id":r.turn_id,"text":fact}))
        })
        .collect()
}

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
    !rows.is_empty() && rows.iter().all(|r| r.span.is_some_and(|s| s.source == 0))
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
    fn spoken_measurements_are_notes_not_commands() {
        let text = "Czy mógłbyś mi gdzieś tam w action albo w notatce napisać, że od razu, że to było 30 sekund?";
        assert_eq!(spoken_note(text), Some("to było 30 sekund"));
        assert_eq!(
            spoken_note("Zanotuj, że test trwał 2 s."),
            Some("test trwał 2 s.")
        );
        assert!(ui_command("Zrób countdown."));
        assert!(spoken_note("Nie zapisuj nic").is_none());
        assert!(spoken_note("Zapisz plik").is_none());
        assert!(spoken_note("Note the difference").is_none());
    }
    #[test]
    fn overlapping_remote_is_a_participant() {
        let (_, rows) = sample();
        assert!(mic_only(&rows[1..3]));
        assert!(!mic_only(&rows));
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
