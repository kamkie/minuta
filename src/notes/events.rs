//! Minuta v1. The local snapshot remains authoritative. Each event is a tag
//! and a JSON array, so speech (including newlines) stays in one string.
use serde_json::{Value, json};
use std::collections::HashMap;

pub(super) const SCHEMA: &str = r#"
Minuta v1 input. Each batch updates the same meeting. Keep unchanged state across batches. Apply events in order, then give one sparse board response using the output schema.
T[turn_id,index,speaker,text,time,display_text?,muted?,dialogue?] adds or corrects a transcript turn. J means Ja, R means Rozmówcy. Text is evidence, display_text is the corrected rendering. Dialogue lists the successive speakers within that turn with start in milliseconds, speaker and text. Use each part's speaker for its words and the original turn_id for evidence. The latest three audible turns supply recent_evidence.
H[id,text,metadata] defines a hint. An integer instead of text copies the text at that zero-based position in your immediately preceding hints response. Metadata holds the app's accepted intent, kind and topic. M[id,patch] updates its metadata.
S[list,ids] replaces an ordered list of H ids. active = active_hints, shown = guidance.current, recent = recent_hints. Use the zero-based position in active for addressed and in shown for update. H ids identify records across list changes.
O[history,details] updates an opportunity by history index. Its hint field is the H id. R[id,details] records resolved evidence. D[direction] sets private_direction. A null direction clears it.
P[topic_id,patch] updates a topic. C[patch] updates other meeting fields, G[patch] updates guidance. Patches merge recursively by field. Questions and related entries can be keyed by intent and entry_id. Arrays replace values. {"$delete":true} removes the corresponding field or record.
B[first_new,hint_mode] completes the batch. Use T indices from first_new onward for new evidence, citing turn_id in your answer. A batch can request help without fresh speech. Use the latest local state to reconcile your previous suggestions."#;

#[derive(Default)]
pub(super) struct State {
    // IDs are local to the authenticated response chain.
    ids: HashMap<String, usize>,
    metadata: Vec<Value>,
    recent: HashMap<String, usize>,
    topics: Value,
    controls: Value,
    guidance: Value,
    lists: Value,
    proposals: Vec<Value>,
}

impl State {
    pub(super) fn completed(&mut self, response: &Value) {
        self.proposals = super::response_text("openai", response, "memory")
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|data| data["hints"].as_array().cloned())
            .unwrap_or_default();
    }
}

fn indexed(array: &Value, key: &str) -> Option<Value> {
    let rows = array.as_array()?;
    let mut map = serde_json::Map::new();
    for row in rows {
        let id = row.get(key)?.as_str()?.to_owned();
        if id.is_empty() || map.insert(id, row.clone()).is_some() {
            return None;
        }
    }
    Some(Value::Object(map))
}

// Omitted fields persist, so null and deletion must have distinct meanings.
fn patch(old: &Value, new: &Value) -> Option<Value> {
    if old == new {
        return None;
    }
    let (Some(a), Some(b)) = (old.as_object(), new.as_object()) else {
        return Some(new.clone());
    };
    let mut out = serde_json::Map::new();
    for (k, v) in b {
        if let Some(value) = match a.get(k) {
            Some(prev) => patch(prev, v),
            None => Some(v.clone()),
        } {
            out.insert(k.clone(), value);
        }
    }
    for k in a.keys().filter(|k| !b.contains_key(*k)) {
        out.insert(k.clone(), json!({"$delete":true}));
    }
    Some(Value::Object(out))
}

fn records(events: &mut Vec<String>, tag: char, old: &Value, new: &Value) {
    if let Some(Value::Object(changes)) = patch(old, new) {
        for (id, value) in changes {
            let id = if tag == 'P' {
                json!(id)
            } else {
                json!(id.parse::<usize>().unwrap())
            };
            events.push(format!("{tag}{}", json!([id, value])));
        }
    }
}

fn hint(state: &mut State, prev: &State, events: &mut Vec<String>, row: &Value) -> usize {
    let text = row["text"].as_str().unwrap_or_default();
    let mut fields = json!({});
    // The local timer pauses during reading. Visibility changes are authoritative;
    // a countdown derived from elapsed meeting time would drift.
    for key in [
        "intent",
        "kind",
        "topic",
        "experiment",
        "subject",
        "why",
        "ttl_s",
    ] {
        if let Some(v) = row.get(key).filter(|v| !v.is_null() && *v != "") {
            fields[key] = v.clone();
        }
    }
    if fields.get("topic").is_none()
        && let Some(id) = row["id"].as_str().filter(|s| !s.is_empty())
    {
        fields["topic"] = json!(id);
    }
    // Visible, pending and resolved views carry different optional fields.
    let key = json!([text, fields["intent"], fields["topic"]]).to_string();
    let next = state.ids.len();
    if let Some(&id) = state.ids.get(&key) {
        let known = &mut state.metadata[id];
        let changes = fields.as_object_mut().unwrap();
        changes.retain(|k, v| known.get(k) != Some(v));
        if !changes.is_empty() {
            known.as_object_mut().unwrap().extend(changes.clone());
            events.push(format!("M{}", json!([id, fields])));
        }
        return id;
    }
    state.ids.insert(key, next);
    let proposal = prev.proposals.iter().position(|v| v["text"] == text);
    let mut known = fields.clone();
    if let Some(i) = proposal {
        // A visible cue from a fresh snapshot or a fork needs its own
        // rationale. The board already has these fields for its own reply.
        for key in ["why", "ttl_s"] {
            if known.get(key).is_none()
                && let Some(v) = prev.proposals[i].get(key)
            {
                known[key] = v.clone();
            }
        }
    }
    state.metadata.push(known);
    let source = proposal.map_or_else(|| json!(text), |index| json!(index));
    events.push(format!("H{}", json!([next, source, fields])));
    next
}

fn project_hints(state: &mut State, prev: &State, events: &mut Vec<String>) {
    let mut recent = prev.recent.clone();
    let mut lists = json!({});
    for name in ["active", "shown", "opportunities", "resolved"] {
        let rows = match name {
            "active" => state
                .controls
                .as_object_mut()
                .unwrap()
                .remove("active_hints"),
            "shown" => state.guidance.as_object_mut().unwrap().remove("current"),
            _ => state.guidance.as_object_mut().unwrap().remove(name),
        };
        let mut order = Vec::new();
        let mut details = json!({});
        let mut unlinked = Vec::new();
        for row in rows
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            // Legacy evidence can predate hint IDs and text. Keep those
            // rows in guidance instead of merging them into one empty H.
            if name == "resolved" && row["text"].as_str().is_none_or(str::is_empty) {
                unlinked.push(row.clone());
                continue;
            }
            let id = hint(state, prev, events, row);
            order.push(id);
            if let Some(text) = row["text"].as_str() {
                let mut label = text.chars().take(480).collect::<String>();
                if let Some(intent) = row["intent"].as_str().filter(|s| !s.is_empty()) {
                    label.push_str(&format!(" [{intent}]"));
                }
                recent.insert(label, id);
            }
            if matches!(name, "opportunities" | "resolved") {
                let mut data = row.as_object().cloned().unwrap_or_default();
                for key in ["text", "intent", "kind", "topic", "experiment", "subject"] {
                    data.remove(key);
                }
                let key = if name == "opportunities" {
                    data.insert("hint".into(), json!(id));
                    data.remove("history")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(id as u64)
                } else {
                    id as u64
                };
                details[key.to_string()] = Value::Object(data);
            }
        }
        if !unlinked.is_empty() {
            state.guidance["resolved"] = Value::Array(unlinked);
        }
        match name {
            "opportunities" | "resolved" => {
                let tag = if name == "resolved" { 'R' } else { 'O' };
                records(events, tag, &prev.lists[name], &details);
                lists[name] = details;
            }
            _ => {
                lists[name] = json!(order);
            }
        }
    }
    let history = state
        .controls
        .as_object_mut()
        .unwrap()
        .remove("recent_hints");
    let mut ids = Vec::new();
    for text in history
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let id = recent
            .get(text)
            .copied()
            .unwrap_or_else(|| hint(state, prev, events, &json!({"text":text})));
        state.recent.insert(text.to_owned(), id);
        ids.push(id);
    }
    lists["recent"] = json!(ids);
    for name in ["active", "shown", "recent"] {
        if prev.lists[name] != lists[name] {
            events.push(format!("S{}", json!([name, lists[name]])));
        }
    }
    state.lists = lists;
}

fn user(text: String) -> Value {
    json!({"role":"user","content":text})
}

pub(super) fn batch(snapshot: &Value, previous: Option<(&Value, &State)>) -> (State, Vec<Value>) {
    let empty = State::default();
    let (old, prev) = previous.unwrap_or((&Value::Null, &empty));
    let mut state = State {
        ids: prev.ids.clone(),
        metadata: prev.metadata.clone(),
        controls: snapshot.clone(),
        ..State::default()
    };
    let data = state.controls.as_object_mut().unwrap();
    let turns = data.remove("transcript").unwrap_or_default();
    let first = data.remove("first_new").unwrap_or_default();
    let direction = data.remove("private_direction");
    let mut events = Vec::new();
    if direction.as_ref() != old.get("private_direction") {
        events.push(format!("D{}", json!([direction])));
    }
    if let Some(mut topics) = data.get("topics").and_then(|v| indexed(v, "id")) {
        data.remove("topics");
        for topic in topics.as_object_mut().unwrap().values_mut() {
            for (field, key) in [("questions", "intent"), ("related", "entry_id")] {
                if let Some(map) = indexed(&topic[field], key) {
                    topic[field] = map;
                }
            }
        }
        state.topics = topics;
    } else {
        state.topics = json!({});
    }
    records(&mut events, 'P', &prev.topics, &state.topics);
    state.guidance = data
        .remove("guidance")
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let guidance = state.guidance.as_object_mut().unwrap();
    let mode = guidance
        .remove("hint_mode")
        .unwrap_or_else(|| json!("auto"));
    guidance.remove("recent_evidence");
    if let Some(coach) = guidance.get_mut("coaching").and_then(Value::as_object_mut) {
        for key in ["role", "purpose"] {
            if coach.get(key) == snapshot["context"].get(key) {
                coach.remove(key);
            }
        }
        if coach.get("goal") == snapshot.get("goal") {
            coach.remove("goal");
        }
    }
    if let Some(row) = guidance.get_mut("commentary")
        && let Some(id) = row["turn_id"].as_u64()
    {
        *row = json!({"turn_id":id});
    }
    if let Some(m) = guidance.get_mut("minuta").and_then(Value::as_object_mut) {
        m.remove("elapsed_ms");
        if let Some(models) = m.get_mut("models").and_then(Value::as_array_mut) {
            for model in models.iter_mut().filter_map(Value::as_object_mut) {
                model.remove("last_ms");
                model.remove("input_cache_rate");
            }
        }
    }
    project_hints(&mut state, prev, &mut events);
    for (tag, prev, current) in [
        ('C', &prev.controls, &state.controls),
        ('G', &prev.guidance, &state.guidance),
    ] {
        if let Some(p) = patch(prev, current) {
            events.push(format!("{tag}{}", json!([p])));
        }
    }
    let mut messages = Vec::new();
    let known = old["transcript"].as_array();
    for t in turns.as_array().into_iter().flatten() {
        if known.is_some_and(|seen| seen.contains(t)) {
            continue;
        }
        let speaker = match t["speaker"].as_str() {
            Some("Ja") => json!("J"),
            Some("Rozmówcy") => json!("R"),
            _ => t["speaker"].clone(),
        };
        let mut row = json!([t["turn_id"], t["index"], speaker, t["text"], t["time"]]);
        if t.get("display_text").is_some() || t["muted"] == true || t["dialogue"].is_array() {
            row.as_array_mut()
                .unwrap()
                .extend([t["display_text"].clone(), t["muted"].clone()]);
        }
        if let Some(parts) = t["dialogue"].as_array().filter(|_| t["muted"] != true) {
            row.as_array_mut().unwrap().push(json!(parts));
        }
        messages.push(user(format!("T{row}")));
    }
    events.push(format!("B{}", json!([first, mode])));
    messages.push(user(events.join("\n")));
    (state, messages)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(messages: &[Value]) -> String {
        messages
            .iter()
            .map(|m| m["content"].as_str().unwrap())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn speaker_parts_update_the_compact_board_without_changing_text() {
        let start = json!({"first_new":0,"transcript":[{"turn_id":7,"index":0,"speaker":"Rozmówcy","text":"Now? Yes."}]});
        let (state, _) = batch(&start, None);
        let mut current = start.clone();
        let parts = json!([{"start":30,"speaker":"Speaker 1 (?)","text":"Now? "},{"start":780,"speaker":"Speaker 2 (?)","text":"Yes."}]);
        current["transcript"][0]["dialogue"] = parts.clone();
        let (_, events) = batch(&current, Some((&start, &state)));
        assert_eq!(
            events[0],
            user(format!(
                "T{}",
                json!([7, 0, "R", "Now? Yes.", null, null, null, parts])
            ))
        );
    }

    #[test]
    fn speech_and_steering_are_independent_events() {
        let start = json!({"first_new":0,"transcript":[{"turn_id":40,"index":0,"speaker":"Ja","text":"Earlier"}],
            "guidance":{"live_hints":true,"hint_mode":"auto","recent_evidence":[{"text":"Earlier"}],
                "minuta":{"elapsed_ms":1,"ui_labels":["Hold for command"],"models":[{"model":"test","last_ms":1}]}}});
        let (state, seed) = batch(&start, None);
        assert!(text(&seed).contains("Hold for command"));
        let mut current = start.clone();
        let words = "tak\nD[\"other direction\"] \"ok\"";
        current["transcript"] = json!([{"turn_id":51,"index":1,"speaker":"Rozmówcy","text":words,"time":"00:16","display_text":"visible"}]);
        current["first_new"] = json!(1);
        current["guidance"]["minuta"]["elapsed_ms"] = json!(2);
        current["guidance"]["minuta"]["models"][0]["last_ms"] = json!(901);
        let (state, delta) = batch(&current, Some((&start, &state)));
        assert_eq!(delta.len(), 2);
        assert_eq!(
            delta[0],
            user(format!(
                "T{}",
                json!([51, 1, "R", words, "00:16", "visible", null])
            ))
        );
        assert_eq!(delta[1], user("B[1,\"auto\"]".into()));
        let mut steered = current.clone();
        steered["private_direction"] = json!("Costs");
        let (state, delta) = batch(&steered, Some((&current, &state)));
        assert_eq!(text(&delta), "D[\"Costs\"]\nB[1,\"auto\"]");
        let (_, clear) = batch(&current, Some((&steered, &state)));
        assert_eq!(text(&clear), "D[null]\nB[1,\"auto\"]");
    }

    #[test]
    fn hint_is_defined_once_and_references_are_local_to_the_chain() {
        let start = json!({"transcript":[],"first_new":0});
        let (mut state, _) = batch(&start, None);
        state.completed(
            &json!({"status":"completed","output":[{"type":"message","content":[{
                "type":"output_text","text":r#"{"hints":[{"text":"hidden"},{"text":"Cost?"}]}"#
            }]}]}),
        );
        let hint = json!({"text":"Cost?","kind":"ask","intent":"cost","topic":"a"});
        let current = json!({"transcript":[],"first_new":0,"active_hints":[hint],"recent_hints":["Cost? [cost]"],
            "guidance":{"current":[hint],"opportunities":[{"text":"Cost?","intent":"cost","kind":"ask","topic":"a","history":5,"state":"pending"}]}});
        let (state, delta) = batch(&current, Some((&start, &state)));
        let wire = text(&delta);
        assert!(wire.contains("H[0,1,") && !wire.contains("Cost?"));
        assert!(wire.contains(r#"S["shown",[0]]"#) && wire.contains("O[5,"));
        let mut next = current.clone();
        next["guidance"]["current"] = json!([]);
        next["guidance"]["opportunities"] = json!([]);
        let (_, delta) = batch(&next, Some((&current, &state)));
        assert_eq!(
            text(&delta),
            "O[5,{\"$delete\":true}]\nS[\"shown\",[]]\nB[0,\"auto\"]"
        );
        let (_, recovered) = batch(&current, None);
        assert_eq!(text(&recovered).matches("Cost?").count(), 1);
    }

    #[test]
    fn legacy_resolutions_with_no_hint_keep_distinct_evidence() {
        let snapshot = json!({"guidance":{"resolved":[{"turn_id":1,"quote":"First"},{"turn_id":9,"quote":"Second"}]}});
        let (state, seed) = batch(&snapshot, None);
        assert_eq!(state.guidance["resolved"], snapshot["guidance"]["resolved"]);
        assert!(!text(&seed).contains("H["));
        let (_, next) = batch(
            &json!({"guidance":{"resolved":[]}}),
            Some((&snapshot, &state)),
        );
        assert!(text(&next).contains(r#""resolved":{"$delete":true}"#));
    }

    #[test]
    fn restored_hint_metadata_is_sent_once_and_countdown_stays_local() {
        let visible = json!({"active_hints":[{"text":"When?"}],"guidance":{"current":[
            {"text":"When?","why":"Need a date","ttl_s":45,"remaining_s":39}]}});
        let (state, seed) = batch(&visible, None);
        assert!(text(&seed).contains("Need a date") && text(&seed).contains("ttl_s"));
        let mut next = visible.clone();
        next["guidance"]["current"][0]["remaining_s"] = json!(30);
        assert_eq!(
            text(&batch(&next, Some((&visible, &state))).1),
            "B[null,\"auto\"]"
        );
        let prev = State {
            proposals: vec![visible["guidance"]["current"][0].clone()],
            ..State::default()
        };
        let wire = text(&batch(&visible, Some((&json!({}), &prev))).1);
        assert!(!wire.contains("Need a date") && !wire.contains("When?"));
    }

    #[test]
    fn equal_wording_preserves_separate_opportunities() {
        let rows = json!({"guidance":{"opportunities":[
            {"history":7,"text":"Who?","state":"pending"},
            {"history":8,"text":"Who?","state":"unaddressed"}]}});
        let (state, seed) = batch(&rows, None);
        assert_eq!(text(&seed).matches("Who?").count(), 1);
        assert!(text(&seed).contains("O[7,") && text(&seed).contains("O[8,"));
        let mut next = rows.clone();
        next["guidance"]["opportunities"]
            .as_array_mut()
            .unwrap()
            .remove(0);
        let (_, events) = batch(&next, Some((&rows, &state)));
        assert_eq!(text(&events), "O[7,{\"$delete\":true}]\nB[null,\"auto\"]");
    }

    #[test]
    fn optional_hint_fields_do_not_split_one_hint_across_views() {
        let base = json!({"text":"When?","topic":"a","intent":"date","kind":"ask"});
        let live = json!({"active_hints":[base],"guidance":{"current":[
            {"id":"a","text":"When?","intent":"date","kind":"ask","subject":"Timing"}]}});
        let (state, seed) = batch(&live, None);
        assert_eq!(text(&seed).matches("When?").count(), 1);
        assert!(text(&seed).contains(r#"M[0,{"subject":"Timing"}]"#));
        let resolved = json!({"guidance":{"resolved":[{"text":"When?","intent":"date","topic":"a","turn_id":5}]}});
        let (_, next) = batch(&resolved, Some((&live, &state)));
        assert!(text(&next).contains(r#"R[0,{"turn_id":5}]"#));
        assert!(!text(&next).contains("When?"));
    }

    #[test]
    fn topic_patch_tracks_removal_null_and_individual_evidence_changes() {
        let old = json!({"topics":[{"id":"7","related":[{"entry_id":"e1","text":"Keep"},{"entry_id":"e2","text":"Old"}],
            "owner":"Jo","when":"Friday"},{"id":"b"}]});
        let (prev, _) = batch(&old, None);
        let current = json!({"topics":[{"id":"7","related":[{"entry_id":"e1","text":"Keep"},{"entry_id":"e2","text":"New"}],"owner":null}]});
        let (_, messages) = batch(&current, Some((&old, &prev)));
        let wire = text(&messages);
        assert!(wire.contains(r#"P["7","#) && !wire.contains("Keep"));
        let patch: Value = serde_json::from_str(&wire.lines().next().unwrap()[1..]).unwrap();
        assert_eq!(
            patch[1],
            json!({"related":{"e2":{"text":"New"}},"owner":null,"when":{"$delete":true}})
        );
        assert!(wire.contains(r#"P["b",{"$delete":true}]"#));
    }
}
