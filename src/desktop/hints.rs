//! Rank complete model records against stable identities from the request snapshot.
use super::{
    assistant::{Hint, hint_from, snapshot},
    conversation, hint_key,
    store::MeetingTopics,
};
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct HintRun {
    pub timing: crate::diagnostics::HintTiming,
    pub prior: Vec<(usize, Hint)>,
    pub preview: Vec<usize>,
    pub priority: String,
    pub microphone_active: bool,
    pub invited: bool,
    pub checks_only: bool,
    pub review_followup: bool,
    pub commentary: bool,
    pub requested: bool,
    pub skip_reply: bool,
    pub reword: bool,
    pub echoes: HashSet<String>,
    pub goal: String,
}
fn wording(text: &str) -> String {
    let key = hint_key(text);
    for phrase in [
        "sprawdźmy czy ",
        "sprawdź czy ",
        "let s check whether ",
        "let s check if ",
        "check whether ",
        "check if ",
        "can you please ",
        "could you please ",
        "would you please ",
        "can you ",
        "could you ",
        "would you ",
        "please ",
        "proszę ",
    ] {
        if let Some(t) = key.strip_prefix(phrase) {
            return t.to_owned();
        }
    }
    key
}
pub(super) fn spoken(text: &str) -> HashSet<String> {
    let tail = &text[text.ceil_char_boundary(text.len().saturating_sub(6000))..];
    tail.lines()
        .flat_map(|l| {
            l.split_once('·')
                .map_or(l, |(_, s)| s)
                .split_inclusive(['.', '!', '?'])
        })
        .filter(|s| !s.trim().is_empty())
        .map(wording)
        .collect()
}
fn same(x: &Hint, y: &Hint) -> bool {
    wording(&x.text) == wording(&y.text)
        || !x.intent.is_empty() && hint_key(&x.intent) == hint_key(&y.intent)
}
pub(super) fn subject_open(state: &MeetingTopics, h: &Hint) -> bool {
    h.topic.is_empty()
        || state
            .topics
            .iter()
            .any(|t| t.fields.get("id").is_some_and(|id| *id == h.topic) && conversation::open(t))
}
pub(super) fn records(raw: &str) -> Vec<Value> {
    if raw.trim() == "NOOP" {
        return vec![json!({"checks":[]})];
    }
    let valid =
        |v: &Value| v["checks"].is_array() || v["dismiss"].is_u64() || hint_from(v).is_some();
    let mut records: Vec<_> = raw
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .filter(valid)
        .collect();
    if records.is_empty()
        && let Ok(v) = serde_json::from_str::<Value>(raw)
        && valid(&v)
    {
        records.push(v);
    }
    records
}
pub(super) fn remember(state: &mut MeetingTopics, h: &Hint, ms: u64) {
    if !state.memory.is_object() {
        state.memory = json!({});
    }
    if !state.memory["history"].is_array() {
        state.memory["history"] = json!([]);
    }
    let mut stored = snapshot(h);
    stored["at"] = json!(ms);
    state.memory["history"].as_array_mut().unwrap().push(stored);
}

pub(super) fn remember_resolution(state: &mut MeetingTopics, h: &Hint, turn_id: u64, quote: &str) {
    if !state.memory.is_object() {
        state.memory = json!({});
    }
    let records = &mut state.memory["resolved_hints"];
    if !records.is_array() {
        *records = json!([]);
    }
    let items = records.as_array_mut().unwrap();
    items.retain(|v| v["text"] != h.text);
    items.push(json!({"text":h.text, "intent":h.intent, "topic":h.topic,
        "turn_id":turn_id,"quote":quote.split_whitespace().take(32).collect::<Vec<_>>().join(" ")}));
    items.drain(..items.len().saturating_sub(12));
}

fn resolved(state: &MeetingTopics, h: &Hint) -> bool {
    state.memory["resolved_hints"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|item| {
            item["text"]
                .as_str()
                .is_some_and(|s| wording(s) == wording(&h.text))
                || !h.intent.is_empty() && item["topic"] == h.topic && item["intent"] == h.intent
        })
}

pub(super) fn supported_answer(
    hint: &str,
    quote: &str,
    rows: &[super::store::TranscriptTurn],
    turn: u64,
) -> bool {
    if addresses(hint, quote) {
        return true;
    }
    let q = hint_key(quote);
    let h = hint_key(hint);
    if !matches!(q.as_str(), "yes" | "no" | "tak" | "nie" | "tak zgoda")
        || !matches!(
            h.split_whitespace().next(),
            Some("czy" | "should" | "can" | "will" | "is" | "are" | "do" | "does" | "did")
        )
    {
        return false;
    }
    rows.windows(2).any(|pair| {
        pair[1].turn_id == turn
            && hint_key(pair[1].visible()) == q
            && pair[0].visible().ends_with('?')
            && addresses(hint, pair[0].visible())
    })
}

pub(super) fn addresses(hint: &str, quote: &str) -> bool {
    let q = hint_key(quote);
    let h = hint_key(hint);
    if matches!(h.split_whitespace().next(), Some("who" | "kto"))
        && [
            " will handle it",
            " owns it",
            " is responsible",
            " się tym zajmie",
            " zajmie się tym",
            " to zrobi",
        ]
        .iter()
        .any(|ending| {
            q.strip_suffix(ending)
                .is_some_and(|s| !s.is_empty() && s.split_whitespace().count() <= 3)
        })
    {
        return true;
    }
    let significant = |w: &str| {
        w.len() >= 4
            && !matches!(
                w,
                "dobra"
                    | "teraz"
                    | "okej"
                    | "okay"
                    | "jest"
                    | "tak"
                    | "this"
                    | "that"
                    | "should"
                    | "will"
                    | "then"
                    | "with"
                    | "when"
                    | "what"
                    | "which"
                    | "have"
                    | "does"
                    | "just"
                    | "sprawdz"
                    | "sprawdź"
                    | "sprawdźmy"
                    | "check"
                    | "test"
                    | "already"
            )
    };
    if !q
        .split_whitespace()
        .any(|w| significant(w) || w.chars().any(|c| c.is_ascii_digit()))
    {
        return false;
    }
    if h.split_whitespace()
        .any(|w| matches!(w, "kiedy" | "when" | "date"))
        && q.split_whitespace().any(|w| {
            w.chars().any(|c| c.is_ascii_digit())
                || matches!(
                    w,
                    "piątek" | "monday" | "friday" | "jutro" | "tomorrow" | "today" | "dzisiaj"
                )
        })
    {
        return true;
    }
    let stem = |s: &str| s.chars().take(5).collect::<String>();
    let keys = h
        .split_whitespace()
        .filter(|w| significant(w))
        .map(stem)
        .collect::<HashSet<_>>();
    let shared = q
        .split_whitespace()
        .filter(|w| significant(w))
        .map(stem)
        .filter(|k| keys.contains(k))
        .collect::<HashSet<_>>();
    !shared.is_empty()
        && (keys.len() <= 3
            || shared.len() >= 2
            || q.split_whitespace().any(|w| {
                matches!(
                    w,
                    "rejected"
                        | "cancelled"
                        | "irrelevant"
                        | "odrzucam"
                        | "nieaktualne"
                        | "wyłączyłem"
                        | "zrobiłem"
                        | "odtworzyłem"
                        | "nagrałem"
                )
            }))
}

fn redundant_mic_check(text: &str) -> bool {
    let s = hint_key(text);
    (s.contains("mikrofon") || s.contains("microphone") || s.contains(" mic "))
        && [
            "wybran",
            "reaguje",
            "selected",
            "responding",
            "enabled",
            "włączon",
            "podłączon",
            "connected",
            "wykrywa głos",
            "is working",
            "mic works",
        ]
        .iter()
        .any(|v| s.contains(v))
}

impl HintRun {
    pub fn dismiss(
        &self,
        items: &[Value],
        sent: &[super::store::TranscriptTurn],
        current: &[super::store::TranscriptTurn],
        state: &mut MeetingTopics,
        live: &mut [Hint],
    ) {
        for item in items {
            let (Some(index), Some(turn), Some(quote)) = (
                item["dismiss"].as_u64(),
                item["turn_id"].as_u64(),
                item["quote"].as_str(),
            ) else {
                continue;
            };
            let Some((id, old)) = self.prior.get(index as usize) else {
                continue;
            };
            let Some(h) = live
                .iter_mut()
                .find(|h| h.hint_id == *id && !h.pinned && !h.hidden && h.text == old.text)
            else {
                continue;
            };
            let key = hint_key(quote);
            let evidence = |row: &super::store::TranscriptTurn| {
                row.turn_id == turn
                    && format!(" {} ", hint_key(row.visible())).contains(&format!(" {key} "))
            };
            if supported_answer(&h.text, quote, sent, turn)
                && supported_answer(&h.text, quote, current, turn)
                && sent.iter().rev().take(3).any(evidence)
                && current.iter().any(evidence)
            {
                h.hidden = true;
                remember_resolution(state, h, turn, &key);
            }
        }
    }

    fn target(&self, item: &Value, h: &Hint) -> Option<&(usize, Hint)> {
        if let Some(index) = item["update"].as_u64() {
            return self.prior.get(index as usize);
        }
        self.prior.iter().find(|(_, old)| same(old, h)).or_else(|| {
            self.prior.iter().find(|(_, old)| {
                // An inferred subject links evidence but does not identify a replacement.
                (item["topic"] == h.topic || item["id"] == h.topic)
                    && !h.topic.is_empty()
                    && old.topic == h.topic
                    && (old.intent.is_empty() || h.intent.is_empty())
            })
        })
    }
    fn ranked(
        &self,
        items: &[Value],
        state: &MeetingTopics,
        live: &[Hint],
        partial: bool,
    ) -> Vec<(Option<usize>, Hint)> {
        let memory = &state.memory;
        let history = memory["history"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let recent = if self.reword || !self.priority.is_empty() {
            &[][..]
        } else {
            &history[history.len().saturating_sub(60)..]
        };
        let silent = !self.invited
            && matches!(
                memory["phase"].as_str(),
                Some("listening" | "waiting" | "tangent")
            );
        let mut proposals = vec![];
        for item in items {
            let Some(mut h) = hint_from(item) else {
                continue;
            };
            if item["update"].is_null() && h.topic.is_empty() && h.kind != "reply" {
                let words = super::board::keywords(&h.text);
                let mut matches = state
                    .topics
                    .iter()
                    .filter(|t| conversation::open(t))
                    .filter(|t| {
                        let subject = super::board::keywords(&format!("{} {}", t.title, t.quote));
                        subject.intersection(&words).take(2).count() == 2
                    });
                if let Some(t) = matches.next()
                    && matches.next().is_none()
                    && let Some(id) = t.fields.get("id").and_then(Value::as_str)
                {
                    h.topic = id.into();
                }
            }
            if self.microphone_active && redundant_mic_check(&h.text) {
                continue;
            }
            if self.checks_only
                || (!self.requested
                    && h.kind != "reply"
                    && h.kind != "revisit"
                    && resolved(state, &h))
                || ((self.skip_reply || self.commentary) && h.kind == "reply")
                || (self.review_followup && !matches!(h.kind.as_str(), "ask" | "clarify"))
            {
                continue;
            }
            let target = self.target(item, &h);
            if item["update"].is_number() && target.is_none() {
                continue;
            }
            if let Some((index, old)) = target {
                if partial
                    || live
                        .iter()
                        .find(|v| v.hint_id == *index)
                        .is_none_or(|now| now.pinned || now.hidden || now.text != old.text)
                {
                    continue;
                }
                if h.topic.is_empty() {
                    h.topic = old.topic.clone();
                }
                if h.intent.is_empty() {
                    h.intent = old.intent.clone();
                }
                if item["ttl_s"].is_null() && item["importance"].is_null() {
                    h.lifetime = old.lifetime;
                    h.remaining = h.lifetime;
                }
            }
            let priority = !self.priority.is_empty() && self.priority == h.topic;
            if silent && !priority || !subject_open(state, &h) {
                continue;
            }
            if h.topic.is_empty()
                && target.is_none()
                && !matches!(
                    h.kind.as_str(),
                    "reply" | "suggest" | "challenge" | "remind"
                )
                && !(self.invited && matches!(h.kind.as_str(), "ask" | "clarify"))
            {
                continue;
            }
            let key = wording(&h.text);
            if key.is_empty()
                || self.echoes.contains(&key)
                || memory["dismissed"].as_array().is_some_and(|a| {
                    a.iter()
                        .any(|v| v.as_str().is_some_and(|s| wording(s) == key))
                })
            {
                continue;
            }
            if !h.intent.is_empty()
                && target.is_none()
                && h.kind != "revisit"
                && memory["phase"] != "return"
                && recent.iter().rev().take(12).any(|p| {
                    p["intent"]
                        .as_str()
                        .is_some_and(|s| hint_key(s) == hint_key(&h.intent))
                })
            {
                continue;
            }
            if recent.iter().any(|p| {
                p["text"].as_str().is_some_and(|s| {
                    wording(s) == key && !self.prior.iter().any(|(_, v)| v.text == s)
                })
            }) {
                continue;
            }
            let index = target.map(|p| p.0);
            if live.iter().any(|other| {
                let i = other.hint_id;
                Some(i) != index && !other.hidden && !self.preview.contains(&i) && same(other, &h)
            }) {
                continue;
            }
            if self
                .preview
                .iter()
                .filter_map(|i| live.iter().find(|v| v.hint_id == *i))
                .any(|p| (p.hidden || p.pinned) && same(p, &h))
            {
                continue;
            }
            let rank = if priority {
                0
            } else if h.kind == "reply" {
                1
            } else {
                self.prior
                    .iter()
                    .position(|(_, old)| {
                        if h.topic.is_empty() {
                            old.kind == h.kind
                        } else {
                            old.topic == h.topic
                        }
                    })
                    .unwrap_or(self.prior.len())
                    + 2
            };
            proposals.push((rank, index, h));
        }
        proposals.sort_by_key(|r| r.0);
        let mut selected = vec![];
        let mut replaced = HashSet::new();
        for (_, index, h) in proposals {
            if selected.iter().any(|(_, other)| same(&h, other)) {
                continue;
            }
            if let Some(index) = index
                && !replaced.insert(index)
            {
                continue;
            }
            selected.push((index, h));
        }
        selected
    }
    pub fn preview(&mut self, raw: &str, state: &MeetingTopics, live: &mut Vec<Hint>) {
        for (_, h) in self.ranked(&records(raw), state, live, true) {
            if live
                .iter()
                .any(|p| self.preview.contains(&p.hint_id) && same(p, &h))
            {
                continue;
            }
            self.timing.shown += 1;
            self.preview.push(h.hint_id);
            live.push(h);
        }
    }
    pub fn discard(&self, live: &mut [Hint]) {
        for i in &self.preview {
            if let Some(h) = live.iter_mut().find(|v| v.hint_id == *i)
                && !h.pinned
            {
                h.hidden = true;
            }
        }
    }
    pub fn publish(
        &mut self,
        raw: &str,
        state: &mut MeetingTopics,
        live: &mut Vec<Hint>,
        ms: u64,
    ) -> &'static str {
        let items = records(raw);
        let selected = self.ranked(&items, state, live, false);
        let outcome = if !selected.is_empty() || self.timing.first_visible_ms.is_some() {
            "shown"
        } else if self.checks_only {
            "checks_only"
        } else if items.iter().any(|v| v["kind"].is_string()) {
            "filtered"
        } else {
            "silent"
        };
        self.timing.shown = self.timing.shown.max(selected.len());
        self.discard(live);
        if !selected.is_empty() {
            self.timing.visible();
        }
        for (target, mut h) in selected {
            if let Some(id) = target {
                let Some(i) = live.iter().position(|v| v.hint_id == id) else {
                    continue;
                };
                if live[i].text != h.text {
                    remember(state, &h, ms);
                    let mut old = std::mem::replace(&mut live[i], h);
                    old.hidden = true;
                    live.push(old);
                } else {
                    h.remaining = h.remaining.min(live[i].remaining);
                    h.hint_id = id;
                    live[i] = h;
                }
            } else if let Some(p) = live
                .iter_mut()
                .find(|p| self.preview.contains(&p.hint_id) && p.text == h.text)
            {
                p.hidden = false;
                remember(state, p, ms);
            } else {
                remember(state, &h, ms);
                live.push(h);
            }
        }
        outcome
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specific_hint_evidence_and_live_state() {
        assert!(!addresses(
            "Nagram krótką próbkę i odsłucham",
            "No dobra, teraz okej"
        ));
        assert!(!addresses(
            "Wyłącz na chwilę dźwięk odtwarzania i sprawdź mikrofon",
            "tak mikrofon jest wybrany reaguje na głos"
        ));
        assert!(addresses("Who signs off?", "Ada signs off"));
        assert!(addresses("Who owns the migration?", "Ada will handle it"));
        let rows = [
            super::super::store::TranscriptTurn::new(1, "Should we launch?"),
            super::super::store::TranscriptTurn::new(2, "Yes."),
        ];
        assert!(supported_answer("Should we launch?", "Yes", &rows, 2));
        assert!(!supported_answer("Should we migrate?", "Yes", &rows, 2));
        assert!(redundant_mic_check(
            "Sprawdź, czy mikrofon jest wybrany i reaguje na głos"
        ));
        assert!(!redundant_mic_check(
            "Porównaj jakość mikrofonu z nagraniem"
        ));
    }

    #[test]
    fn dismiss_requires_current_evidence_and_respects_pins() {
        let old = hint_from(&json!({"kind":"ask","text":"Which date?"})).unwrap();
        let mut live = vec![old.clone()];
        let mut state = MeetingTopics::default();
        let run = HintRun {
            prior: vec![(old.hint_id, old)],
            ..Default::default()
        };
        let items = records(r#"{"dismiss":0,"turn_id":4,"quote":"date is irrelevant"}"#);
        let rows = [super::super::store::TranscriptTurn::new(
            4,
            "The Date, is irrelevant.",
        )];
        run.dismiss(&items, &rows, &[], &mut state, &mut live);
        assert!(!live[0].hidden);
        live[0].pinned = true;
        run.dismiss(&items, &rows, &rows, &mut state, &mut live);
        assert!(!live[0].hidden);
        live[0].pinned = false;
        run.dismiss(&items, &rows, &rows, &mut state, &mut live);
        assert!(live[0].hidden);
        assert_eq!(state.memory["resolved_hints"][0]["turn_id"], 4);
    }

    #[test]
    fn commentary_uses_unique_open_subject() {
        let mut state:MeetingTopics=serde_json::from_value(json!({"topics":[{"id":"audio","status":"open","title":"Speaker attribution","quote":"compare overlapping voices","question":{"speaker":"Ja"}}]})).unwrap();
        let mut live = vec![];
        let mut run = HintRun {
            invited: true,
            commentary: true,
            ..Default::default()
        };
        let raw = r#"{"kind":"suggest","text":"Compare overlapping voices with separate tracks.","importance":"low","ttl_s":120}"#;
        run.preview(raw, &state, &mut live);
        assert_eq!(live.len(), 1);
        run.publish(raw, &mut state, &mut live, 12);
        assert_eq!(live[0].topic, "audio");
        assert_eq!(live[0].remaining.as_secs(), 30);
        live[0].intent = "compare".into();
        let mut separate = HintRun {
            prior: vec![(live[0].hint_id, live[0].clone())],
            ..Default::default()
        };
        separate.publish(
            r#"{"kind":"suggest","text":"Measure latency for overlapping voices."}"#,
            &mut state,
            &mut live,
            13,
        );
        assert_eq!(
            live.iter()
                .filter(|h| !h.hidden && h.topic == "audio")
                .count(),
            2
        );
        remember_resolution(&mut state, &live[0], 4, "already done");
        let mut next = vec![];
        HintRun::default().publish(
            r#"{"kind":"suggest","intent":"compare","text":"Test overlapping voices again."}"#,
            &mut state,
            &mut next,
            14,
        );
        assert!(next.is_empty());
    }

    #[test]
    fn does_not_block_hints_by_wording_prefixes() {
        let mut state = MeetingTopics::default();
        let mut live = vec![];
        let mut run = HintRun {
            invited: true,
            ..Default::default()
        };
        let raw = r#"{"kind":"clarify","text":"Czy chcesz zanotować, że to działa?"}
{"kind":"clarify","text":"Would you like to note this?"}"#;
        run.publish(raw, &mut state, &mut live, 12);
        assert_eq!(live.len(), 2);
    }

    #[test]
    fn resolved_intents_survive_reopen_until_the_evidence_changes() {
        let mut state = MeetingTopics::default();
        let old =
            hint_from(&json!({"kind":"ask","text":"Who signs off?","intent":"approver"})).unwrap();
        remember_resolution(&mut state, &old, 1, "ada signs off");
        let mut loaded: MeetingTopics =
            serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();
        let mut run = HintRun {
            invited: true,
            ..Default::default()
        };
        let mut live = vec![];
        let again = r#"{"kind":"ask","text":"Who approves this?","intent":"approver"}"#;
        run.publish(again, &mut loaded, &mut live, 1);
        assert!(live.is_empty());
        let text = "[00:01] Ja · We still need approval.";
        conversation::reconcile_turns(
            &mut loaded,
            text,
            &crate::store::TranscriptTurn::legacy(text),
        );
        run.publish(again, &mut loaded, &mut live, 2);
        assert_eq!(live.len(), 1);
    }

    #[test]
    fn streams_complete_records_once_and_keeps_interactive_changes() {
        assert_eq!(records("{\n  \"checks\": []\n}").len(), 1);
        let mut run = HintRun::default();
        let mut state = MeetingTopics::default();
        let mut live = vec![];
        let part = r#"{"kind":"reply","text":"First","ttl_s":205}
invalid
{"kind":"suggest","text":"Second"#;
        run.preview(part, &state, &mut live);
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].remaining.as_secs(), 120);
        live[0].pinned = true;
        let full = format!("{part}\"}}");
        run.preview(&full, &state, &mut live);
        assert_eq!(live.len(), 2);
        live[1].hidden = true;
        run.publish(&full, &mut state, &mut live, 100);
        assert_eq!(live.len(), 2);
        assert!(live[0].pinned && !live[0].hidden && live[1].hidden);
    }

    #[test]
    fn refresh_addresses_the_original_slot_and_skips_a_new_pin() {
        let old = hint_from(&json!({"kind":"ask","text":"Old","importance":"high"})).unwrap();
        let mut live = vec![
            hint_from(&json!({"kind":"ask","text":"Old"})).unwrap(),
            old.clone(),
        ];
        live[0].hidden = true;
        let mut run = HintRun {
            prior: vec![(old.hint_id, old)],
            invited: true,
            ..Default::default()
        };
        let mut state = MeetingTopics::default();
        let raw = r#"{"kind":"ask","text":"New","update":0}"#;
        live[1].pinned = true;
        run.publish(raw, &mut state, &mut live, 42);
        assert_eq!(live[1].text, "Old");
        live[1].pinned = false;
        run.publish(raw, &mut state, &mut live, 43);
        assert_eq!(live[1].text, "New");
        assert_eq!(live[1].remaining.as_secs(), 60);
        assert_eq!(state.memory["history"][0]["at"], 43);
    }

    #[test]
    fn silence_and_spoken_conditions_are_successful_empty_results() {
        assert_eq!(records(" NOOP\n"), records(r#"{"checks":[]}"#));
        let run = HintRun {
            echoes: spoken("[00:01] Ja · Dopiero po testach.\n[00:02] Ada · Sprawdzę rano."),
            ..Default::default()
        };
        for words in ["Dopiero po testach!", "Sprawdzę rano"] {
            assert!(
                run.ranked(
                    &[json!({"kind":"reply","text":words})],
                    &MeetingTopics::default(),
                    &[],
                    false
                )
                .is_empty()
            );
        }
    }

    #[test]
    fn suppresses_echoes_duplicates_and_uninvited_interruptions() {
        let mut run = HintRun {
            echoes: spoken("[00:10] A · Could you please explain?"),
            ..Default::default()
        };
        let items = records(
            r#"{"kind":"ask","text":"Explain?"}
{"kind":"reply","text":"Say yes","intent":"confirm"}
{"kind":"reply","text":"Say no","intent":"confirm"}
{"kind":"reply","text":"Seen"}
{"kind":"reply","text":"Dismissed!"}"#,
        );
        for phase in ["waiting", "listening", "tangent"] {
            let state = MeetingTopics {
                memory: json!({"phase":phase,"history":[{"text":"Seen"}],"dismissed":["dismissed"]}),
                ..Default::default()
            };
            run.invited = false;
            assert!(run.ranked(&items, &state, &[], false).is_empty());
            run.invited = true;
            let ranked = run.ranked(&items, &state, &[], false);
            assert_eq!(ranked.len(), 1);
            assert_eq!(ranked[0].1.text, "Say yes");
        }
    }
}
