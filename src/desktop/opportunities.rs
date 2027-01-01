//! An opportunity is a versioned row in the meeting's append-only hint history.
//! The live list is a projection. Each suggestion keeps its own timer, pin and draft.
use super::{
    assistant::{hint_from, snapshot},
    *,
};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Stage {
    Pending,
    Live,
    Unaddressed,
    Addressed,
    Dismissed,
    Revised,
    SourceChanged,
}

pub(super) fn history(state: &store::MeetingTopics) -> &[Value] {
    state.memory["history"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

pub(super) fn stage(row: &Value) -> Option<Stage> {
    serde_json::from_value(row["state"].clone()).ok()
}

pub(super) fn waiting(row: &Value) -> bool {
    matches!(stage(row), Some(Stage::Pending | Stage::Unaddressed))
}

// Expired hints can still be promoted and dismissed ones can be undone.
// History outlives the live list, so invalidate these rows directly.
pub(super) fn retire_hidden(
    state: &mut store::MeetingTopics,
    changed: &std::collections::BTreeSet<u64>,
) -> bool {
    let mut dirty = false;
    let Some(rows) = state
        .memory
        .get_mut("history")
        .and_then(Value::as_array_mut)
    else {
        return false;
    };
    for row in rows {
        if matches!(stage(row), Some(Stage::Unaddressed | Stage::Dismissed))
            && row["source_turn_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
                .any(|id| changed.contains(&id))
        {
            row["state"] = json!(Stage::SourceChanged);
            dirty = true;
        }
    }
    dirty
}

pub(super) fn outdated(state: &store::MeetingTopics, h: &Hint) -> bool {
    h.record.and_then(|i| history(state).get(i)).and_then(stage) == Some(Stage::SourceChanged)
}

// Keep the caption links local to history. An unchanged card can acquire
// different sources without getting a new history row.
fn save_sources(row: &mut Value, h: &Hint) {
    if !h.source_turn_ids.is_empty() || row.get("source_turn_ids").is_some() {
        row["source_turn_ids"] = json!(h.source_turn_ids);
    }
}

pub(super) fn change(state: &mut store::MeetingTopics, h: &Hint, next: Stage) {
    if let Some(i) = h.record
        && let Some(row) = state.memory["history"].get_mut(i)
    {
        row["state"] = json!(next);
        if next == Stage::Live {
            save_sources(row, h);
        }
        row["id"] = json!(h.topic);
        row["qa"] = json!(h.qa);
    }
}

pub(super) fn same_subject(h: &Hint, subject: &Value) -> bool {
    !h.topic.is_empty() || hint_key(subject.as_str().unwrap_or_default()) == hint_key(&h.subject)
}

fn matches_row(v: &Value, h: &Hint) -> bool {
    !h.experiment.is_empty()
        && v["experiment"] == h.experiment
        && stage(v) != Some(Stage::Revised)
        && v["resolution"]["outcome"] != "tested_unknown"
        || v["id"] == h.topic
            && same_subject(h, &v["subject"])
            && (v["text"] == h.text || !h.intent.is_empty() && v["intent"] == h.intent)
}

pub(super) fn link_subject(state: &store::MeetingTopics, h: &mut Hint) {
    if h.topic.is_empty()
        && !h.subject.is_empty()
        && !conversation::removed(&state.memory, &h.subject)
    {
        let title = hint_key(&h.subject);
        if let Some(t) = state
            .topics
            .iter()
            .find(|t| conversation::open(t) && hint_key(&t.title) == title)
        {
            h.topic = board::topic_key(t);
        }
    }
}

pub(super) fn record(
    state: &mut store::MeetingTopics,
    h: &mut Hint,
    ms: u64,
    previous: Option<usize>,
    status: Stage,
) {
    link_subject(state, h);
    if !state.memory.is_object() {
        state.memory = json!({});
    }
    if !state.memory["history"].is_array() {
        state.memory["history"] = json!([]);
    }
    let rows = state.memory["history"].as_array_mut().unwrap();
    let prior = previous.or_else(|| rows.iter().rposition(|v| waiting(v) && matches_row(v, h)));
    let mut row = snapshot(h);
    save_sources(&mut row, h);
    if status == Stage::Live {
        row["at"] = json!(ms);
    }
    row["state"] = json!(status);
    row["qa"] = json!(h.qa);
    if let Some(i) = prior
        && let Some(old) = rows.get_mut(i)
    {
        if old["id"] == h.topic && old["intent"] == h.intent {
            if old["question_intent"].is_string() {
                row["question_intent"] = old["question_intent"].clone();
            }
            if stage(old) == Some(Stage::Pending) {
                row["source"] = old["source"].take();
                *old = row;
                h.record = Some(i);
                return;
            }
        }
        old["state"] = json!(Stage::Revised);
    }
    row["previous"] = json!(prior);
    h.record = Some(rows.len());
    rows.push(row);
}

pub(super) fn propose(
    state: &mut store::MeetingTopics,
    topic: &str,
    data: &Value,
    turn: &Value,
    question: Option<&str>,
) {
    let Some(mut h) = hint_from(data) else { return };
    h.topic = topic.into();
    if h.intent.is_empty() {
        return;
    }
    let rows = history(state);
    let prior = rows
        .iter()
        .rposition(|r| matches_row(r, &h) && stage(r).is_some())
        .filter(|&i| {
            stage(&rows[i]) != Some(Stage::Addressed)
                || rows[i]["text"] == h.text
                || !hints::open_follow_up(state, &h)
        });
    if let Some(i) = prior {
        let row = &rows[i];
        // A speaker may add evidence over several turns before the first pause.
        if stage(row) != Some(Stage::Pending)
            || row["id"] != topic
            || row["intent"] != h.intent
            || turn["index"].as_u64().or_else(|| turn["turn_id"].as_u64())
                <= row["source"]["index"]
                    .as_u64()
                    .or_else(|| row["source"]["turn_id"].as_u64())
        {
            return;
        }
    }
    record(state, &mut h, 0, prior, Stage::Pending);
    let row = &mut state.memory["history"][h.record.unwrap()];
    row["source"] = turn.clone();
    if let Some(intent) = question {
        row["question_intent"] = json!(intent);
    }
}

pub(super) fn resolve(state: &mut store::MeetingTopics, h: &Hint, turn_id: u64, quote: &str) {
    change(state, h, Stage::Addressed);
    if let Some(i) = h.record {
        state.memory["history"][i]["resolution"] = json!({"turn_id":turn_id,"quote":quote});
    }
}

pub(super) fn linked_question<'a>(
    state: &'a store::MeetingTopics,
    row: &Value,
) -> Option<&'a store::SpokenQuestion> {
    let intent = row["question_intent"]
        .as_str()
        .or_else(|| row["intent"].as_str())
        .filter(|s| !s.is_empty())?;
    state
        .topics
        .iter()
        .find(|t| t.fields.get("id") == Some(&row["id"]))?
        .questions
        .iter()
        .find(|q| q.intent == intent)
}

// Expired cues stay addressable for late answers and manual promotion.
pub(super) fn drafts(state: &store::MeetingTopics) -> impl Iterator<Item = (usize, &Value)> {
    pending(state).filter(|(_, row)| stage(row) == Some(Stage::Pending))
}

pub(super) fn follow_up(row: &Value) -> bool {
    stage(row) == Some(Stage::Pending)
        && matches!(row["kind"].as_str(), Some("ask" | "clarify" | "challenge"))
}

// Hidden opportunities still need to be considered when a participant returns to a subject.
pub(super) fn pending(state: &store::MeetingTopics) -> impl Iterator<Item = (usize, &Value)> {
    history(state).iter().enumerate().rev().filter(|(_, r)| {
        waiting(r)
            && linked_question(state, r).is_none_or(store::SpokenQuestion::pending)
            && (r["id"] == ""
                || state.topics.iter().any(|t| {
                    t.fields.get("id") == Some(&r["id"])
                        && (conversation::open(t)
                            || r["covered_follow_up"] == true
                                && hints::covered_gap(t, r["intent"].as_str().unwrap_or_default()))
                }))
    })
}

impl Desktop {
    pub(super) fn include_waiting(&mut self) -> Vec<(usize, String, String)> {
        let mut active = Vec::new();
        for (i, row) in pending(&self.topics).take(12) {
            if let Some(h) = self.hints.iter_mut().find(|h| h.record == Some(i)) {
                if h.hidden {
                    // Pending wording can evolve in place while the same record is queued.
                    if stage(row) == Some(Stage::Pending)
                        && let Some(mut updated) = hint_from(row)
                    {
                        updated.hint_id = h.hint_id;
                        updated.record = Some(i);
                        updated.hidden = true;
                        *h = updated;
                    }
                    active.push((h.hint_id, h.text.clone(), h.intent.clone()));
                }
            } else if let Some(mut h) = hint_from(row) {
                h.record = Some(i);
                h.hidden = true;
                active.push((h.hint_id, h.text.clone(), h.intent.clone()));
                self.hints.push(h);
            }
        }
        active
    }

    pub(super) fn promote(&mut self, i: usize, cx: &App) -> Result<()> {
        let Some((_, row)) = pending(&self.topics).find(|(index, _)| *index == i) else {
            return Ok(());
        };
        let Some(mut h) = hint_from(row) else {
            return Ok(());
        };
        if !self.recording || !hints::subject_open(&self.topics, &h) {
            return Ok(());
        }
        h.record = Some(i);
        h.qa = row["qa"].as_u64().map(|n| n as usize);
        let mut next = self.topics.clone();
        change(&mut next, &h, Stage::Live);
        next.memory["history"][i]["at"] = json!(self.ms());
        self.commit_topics(next, cx)?;
        self.ui.no_hints = false;
        if let Some(current) = self.hints.iter_mut().find(|v| v.record == Some(i)) {
            h.hint_id = current.hint_id;
            h.requested = current.requested;
            *current = h;
        } else {
            self.hints.push(h);
        }
        self.ui.hint_scroll.scroll_to_bottom();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Stage, conversation, hints, history, json, pending, store};
    #[test]
    fn only_a_missing_result_allows_a_different_check_on_the_same_experiment() {
        for (stage, outcome, allowed) in [
            (Stage::Dismissed, "", false),
            (Stage::Addressed, "tested_passed", false),
            (Stage::Addressed, "tested_failed", false),
            (Stage::Addressed, "tested_unknown", true),
            (Stage::Pending, "", false),
        ] {
            let mut board = store::MeetingTopics {
                memory: json!({"history":[
                    {"state":"revised","experiment":"reload","intent":"earlier"},
                    {"state":stage,"experiment":"reload","intent":"retry","resolution":{"outcome":outcome}}
                ]}),
                ..Default::default()
            };
            super::propose(
                &mut board,
                "a",
                &json!({"kind":"ask","text":"What happened?","intent":"result","experiment":"reload"}),
                &json!({"turn_id":2}),
                None,
            );
            assert_eq!(history(&board).len(), if allowed { 3 } else { 2 });
        }
    }

    #[test]
    fn standalone_subjects_keep_separate_owners() {
        let mut state = store::MeetingTopics::default();
        let mut live = vec![];
        let mut run = hints::HintRun {
            invited: true,
            ..Default::default()
        };
        let budget =
            r#"{"kind":"ask","subject":"Budget","intent":"owner","text":"Who owns the budget?"}"#;
        let release =
            r#"{"kind":"ask","subject":"Release","intent":"owner","text":"Who owns the release?"}"#;
        run.publish(budget, &mut state, &mut live, 1);
        run.publish(
            &budget.replace("Budget", "Budget approval"),
            &mut state,
            &mut live,
            2,
        );
        assert_eq!(live.len(), 1);
        run.prior = vec![(live[0].hint_id, live[0].clone())];
        run.publish(release, &mut state, &mut live, 2);
        assert_eq!(live.iter().filter(|h| !h.hidden).count(), 2);
        assert!(state.topics.is_empty());
        let mut state = store::MeetingTopics::default();
        live.clear();
        run.prior.clear();
        run.publish(budget, &mut state, &mut live, 1);
        live[0].hidden = true;
        super::change(&mut state, &live[0], Stage::Unaddressed);
        run.publish(release, &mut state, &mut live, 2);
        assert_eq!(pending(&state).count(), 1);
        assert!(history(&state)[1]["previous"].is_null());
    }
    #[test]
    fn restored_hint_matches_a_topic_added_after_ranking() {
        let mut state = store::MeetingTopics::default();
        let mut h =
            super::hint_from(&json!({"subject":"Cloud","kind":"ask","text":"What changed?"}))
                .unwrap();
        let turns =
            [json!({"index":0,"speaker":"Ada","text":"Costs rose","turn_id":1,"time":"00:01"})];
        let change = json!({"phase":"discussion","changes":[{"title":"Cloud","turn_id":1,"quote":"Costs rose","text":"Higher spend"}]});
        conversation::merge(&mut state, &[], &turns, 0..1, &change, Some("")).unwrap();
        super::record(&mut state, &mut h, 1000, None, Stage::Addressed);
        assert_eq!(h.topic, "item-1");
        assert_eq!(history(&state)[0]["id"], "item-1");
    }
    #[test]
    fn pending_to_live_to_late_answer_with_retracted_evidence() {
        let mut state = store::MeetingTopics::default();
        let turns = [
            json!({"index":0,"speaker":"Ada","text":"Costs rose","turn_id":1,"time":"00:01"}),
            json!({"index":1,"speaker":"Ada","text":"More nodes","turn_id":2,"time":"00:02"}),
        ];
        let change = json!({"phase":"discussion","changes":[{"title":"Cloud","turn_id":1,"quote":"Costs rose","text":"Higher spend","summary":"Costs rose","opportunity":{"intent":"why","kind":"ask","text":"What changed?"}},{"title":"Cloud","turn_id":1,"quote":"Costs rose","text":"New fact"}]});
        conversation::merge(&mut state, &[], &turns, 0..1, &change, Some("")).unwrap();
        assert_eq!(pending(&state).count(), 1);
        assert_eq!(state.topics[0].fields["summary"], "Costs rose");
        let mut live = vec![];
        hints::HintRun::default().publish(r#"{"kind":"clarify","topic":"item-1","intent":"why","text":"Can you explain the increase?"}"#,&mut state,&mut live,2000);
        assert_eq!(pending(&state).count(), 0);
        assert_eq!(history(&state).len(), 1);
        assert!(history(&state)[0]["previous"].is_null());
        assert_eq!(history(&state)[0]["at"], 2000);
        assert_eq!(history(&state)[0]["source"]["turn_id"], 1);
        super::change(&mut state, &live[0], Stage::Unaddressed);
        let mut state: store::MeetingTopics =
            serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();
        assert_eq!(pending(&state).count(), 1);
        let before = state.topics.clone();
        let answer = json!({"phase":"discussion","changes":[{"id":"item-1","state":"answered","known":"Extra nodes","summary":"Extra nodes increased spending","turn_id":2,"quote":"More nodes","gaps":[]}]});
        conversation::merge(&mut state, &before, &turns, 1..2, &answer, Some("")).unwrap();
        hints::remember_resolution(&mut state, &live[0], 2, "More nodes", false);
        assert_eq!(
            state.topics[0].fields["timeline"].as_array().unwrap().len(),
            2
        );
        assert_eq!(history(&state)[0]["resolution"]["quote"], "More nodes");
        let text = "[00:01] Ada · Costs rose\n[00:02] Ada · Still checking";
        conversation::reconcile_turns(&mut state, text, &store::TranscriptTurn::legacy(text));
        assert_eq!(pending(&state).count(), 1);
        assert!(!state.topics[0].fields.contains_key("summary"));
        assert!(history(&state)[0]["resolution"].is_null());
    }

    #[test]
    fn private_metadata_is_separate_from_the_answer() {
        assert_eq!(
            crate::notes::visible_answer("Maybe.\n<!--minuta-top"),
            "Maybe."
        );
        let mut answer =
            "Maybe.\n<!--minuta-topic:missing-->.\n<!--minuta-topic:second-->".to_owned();
        assert!(crate::notes::take_topic(&mut answer, &[], &mut None).is_none());
        assert_eq!(answer, "Maybe.");
    }
}
