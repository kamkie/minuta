//! Meeting assistant. Model replies are matched against the transcript and audio channel sent.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

#[derive(Clone, Debug)]
pub(super) struct Hint {
    pub hint_id: usize,
    pub record: Option<usize>,
    pub qa: Option<usize>,
    pub subject: String,
    pub text: String,
    pub why: String,
    pub kind: String,
    pub topic: String,
    pub intent: String,
    pub experiment: String,
    pub merge_targets: Vec<String>,
    /// Captions the card relies on, as the model read them.
    pub sources: agent_tools::Read,
    /// It answers an explicit request by the user.
    pub requested: bool,
    /// The audio editor corrected one of them after the model wrote the card.
    pub stale: bool,
    /// Astra already gets another chance to replace the stale card.
    pub retried: bool,
    pub covered_follow_up: bool,
    pub pinned: bool,
    pub hidden: bool,
    pub remaining: Duration,
    pub lifetime: Duration,
}

impl Hint {
    pub(super) fn label(&self) -> &'static str {
        t(match self.kind.as_str() {
            "reply" => "Reply",
            "ask" => "Ask",
            "clarify" => "Clarify",
            "revisit" => "Revisit",
            "challenge" => "Challenge",
            "remind" => "Remind",
            _ => "Suggest",
        })
    }
}

use store::TranscriptTurn;
pub(super) fn turns(text: &str, rows: &[TranscriptTurn], start: usize) -> Vec<Value> {
    turns_in(text, rows, start..rows.len())
}

/// Limit the output, keeping contributors beyond the cutoff available for joined captions.
pub(super) fn turns_in(
    text: &str,
    rows: &[TranscriptTurn],
    range: std::ops::Range<usize>,
) -> Vec<Value> {
    text.lines()
        .zip(rows)
        .enumerate()
        .take(range.end)
        .skip(range.start)
        .map(|(index, (line, row))| {
            let (time, speaker, _) = actions::split_line(line);
            // Keep physical indices for cursors and revision checks. The
            // outgoing batch omits these slots.
            if row.hidden() {
                return json!({"turn_id":row.turn_id,"index":index,"hidden":true,"text":""});
            }
            if matches!(speaker, live::MUTED | live::COMMAND) {
                return json!({"turn_id":row.turn_id,"index":index,"time":time,"speaker":speaker,"text":"","muted":true});
            }
            let mut turn = json!({
                "turn_id":row.turn_id,"index":index,"time":time,"speaker":speaker,"text":row.evidence_text()
            });
            let parts = row.timed_parts(rows);
            if let Some(span) = parts.iter().map(|(_, s)| *s).reduce(store::TurnSpan::cover) {
                turn["range"] = json!(span.range());
                if parts.len() > 1 {
                    turn["recording_parts"] = parts.iter()
                        .map(|(text, span)| json!([span.range(), text.trim()])).collect();
                }
            }
            if speaker=="Ja" {turn["role"]=json!("self");}
            if !row.parts(line).is_empty(){turn["dialogue"]=json!(row.parts(line));}
            if row.manual_edit.is_none() && row.correction.as_ref().is_some_and(|c| c.source=="memory") {
                turn["memory_edit"]=json!(true);
            }
            if row.manual_edit.is_none() && row.correction.as_ref().is_some_and(|c| c.source=="repair" || c.source=="reinterpret") {
                turn["audio_verified"]=json!(true);
            } else if row.manual_edit.as_deref() == Some(row.evidence_text()) && row.correction.as_ref().is_some_and(|c| c.source=="reinterpret") {
                turn["user_verified"]=json!(true);
            }
            // Accepted reinterpretations and edits restoring the original
            // wording also count as reviewed, even if both strings match.
            if row.manual_edit.is_some() || row.correction.is_some() || row.visible() != row.evidence_text() {
                turn["display_text"] = json!(row.visible());
            }
            turn
        })
        .collect()
}

/// Live questions and updates must use the same visible transcript. Keep
/// physical slots for cursor comparisons when a mute covers part of a row.
pub(super) fn agent_turns(text: &str, rows: &[TranscriptTurn]) -> Vec<Value> {
    let mut document = turns(text, rows, 0);
    for (turn, row) in document.iter_mut().zip(rows) {
        if row.private_audio {
            *turn = json!({"hidden":true,"turn_id":row.turn_id,"index":turn["index"]});
        } else if row.resegment.is_some() {
            turn["resegmented"] = json!(true);
        }
    }
    document
}

fn corrected_guidance(
    guidance: &mut Value,
    i: usize,
    text: &str,
    rows: &[TranscriptTurn],
    topics: &[store::Topic],
) {
    let row = &rows[i];
    if row.short_reference() {
        guidance["spelling_context"] = json!(
            text.lines()
                .zip(rows)
                .skip(i + 1)
                .take(16)
                .filter(|(line, _)| !live::muted_line(line))
                .map(|(_, r)| r.visible())
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(900)
                .collect::<String>()
        );
        guidance["spelling_review"] = json!(
            "Check the short audio reading against the preceding transcript and the following spelling_context. Separate run-together titles, names and places. If the pronunciation and context strongly identify the standard spelling, return a corrections entry for corrected_turn with the affected words copied exactly from corrected_text in heard and the close spelling in likely. Use the spelling in the summary, quoting corrected_text for evidence. Keep ordinary phrases generic."
        );
    }
    guidance["corrected_turn"] = json!(row.turn_id);
    guidance["original_asr"] = json!(row.original_wording(rows));
    guidance["corrected_text"] = json!(row.visible());
    let contributed = |id| {
        id == row.turn_id
            || row
                .resegment
                .as_ref()
                .is_some_and(|s| s.group.contains(&id))
    };
    // Older entries may have fallen outside the compact live topic window.
    guidance["affected_entries"] = json!(
        topics
            .iter()
            .flat_map(|t| t.related.iter().filter(|h| contributed(h.turn_id)).map(
                move |h| json!({"id":board::topic_key(t),"entry_id":h.entry_id,"text":h.text})
            ))
            .collect::<Vec<_>>()
    );
    guidance["review"] = json!(
        "Compare affected_entries and answers with corrected_text. For each changed fact use the same topic id, replaces_id, and an exact quote from corrected_text. Update the cumulative summary and the matching answer by intent."
    );
    guidance["affected_topics"] = json!(
        topics
            .iter()
            .filter(|t| t.related.iter().any(|h| contributed(h.turn_id))
                || t.fields
                    .get("timeline")
                    .and_then(Value::as_array)
                    .is_some_and(|events| events
                        .iter()
                        .any(|e| e["turn_id"].as_u64().is_some_and(contributed))))
            .map(board::topic_key)
            .collect::<Vec<_>>()
    );
}

// A repair on a hidden contributor needs the complete visible reading.
pub(super) fn repaired_caption(row: &TranscriptTurn, rows: &[TranscriptTurn]) -> bool {
    !row.hidden()
        && (row.automatically_repaired()
            || row.resegment.as_ref().is_some_and(|join| {
                rows.iter().any(|r| {
                    r.hidden() && join.group.contains(&r.turn_id) && r.automatically_repaired()
                })
            }))
}

// The intervening transcript is context, not another batch of new speech.
fn repair_batch(
    queue: &mut std::collections::VecDeque<u64>,
    rows: &[TranscriptTurn],
    lines: &[String],
) -> Vec<u64> {
    let mut ids = Vec::new();
    let mut bytes = 0;
    queue.retain(|id| rows.iter().any(|r| r.turn_id == *id));
    for (row, line) in rows.iter().zip(lines) {
        if !ids.is_empty() {
            bytes += line.len();
        }
        if queue.front() != Some(&row.turn_id) {
            continue;
        }
        if ids.len() >= 16 || bytes > 16_000 {
            break;
        }
        queue.pop_front();
        if row.manual_edit.is_none() && !live::muted_line(line) && repaired_caption(row, rows) {
            if ids.is_empty() {
                bytes = line.len();
            }
            ids.push(row.turn_id);
        }
    }
    ids
}

fn repair_guidance(
    guidance: &mut Value,
    ids: &[u64],
    first: usize,
    text: &str,
    rows: &[TranscriptTurn],
    topics: &[store::Topic],
) {
    if ids.len() < 2 {
        corrected_guidance(guidance, first, text, rows, topics);
        return;
    }
    let mut entries = Vec::new();
    for (i, row) in rows.iter().enumerate().skip(first) {
        if ids.contains(&row.turn_id) {
            let mut item = json!({});
            corrected_guidance(&mut item, i, text, rows, topics);
            item.as_object_mut().unwrap().remove("review");
            entries.push(item);
        }
    }
    guidance["repairs"] = json!(entries);
    guidance["review"] = json!(
        "Recheck the listed repairs as one batch. The turns between them supply context. Compare each affected entry and answer with its corrected_text. For changed facts use the existing topic id, replaces_id, corrected_turn as turn_id and an exact quote from corrected_text. Replace unsupported claims with the supported observation and update cumulative summaries. Return spelling corrections for any spelling_review."
    );
}

// Include the complete turn straddling the normal HTTP byte boundary.
fn history_start(text: &str, budget: usize) -> usize {
    let start = text.len().saturating_sub(budget);
    text.as_bytes()[..start]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
}

// The model sees dense indices. Resolve them once against the submitted IDs.
pub(super) struct Addressed {
    hint_id: usize,
    text: String,
    turn_id: u64,
    quote: String,
    attempted: bool,
}
impl Addressed {
    pub(super) fn valid(&self, rows: &[TranscriptTurn]) -> bool {
        rows.iter().any(|r| {
            r.turn_id == self.turn_id
                && r.manual_edit
                    .as_deref()
                    .unwrap_or(r.evidence_text())
                    .contains(&self.quote)
        })
    }
}
pub(super) fn addressed_hints(
    data: &Value,
    active: &[(usize, String, String)],
    rows: &[TranscriptTurn],
    new: std::ops::Range<usize>,
) -> Vec<Addressed> {
    data["addressed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let (hint_id, text, intent) =
                active.get(usize::try_from(entry["index"].as_u64()?).ok()?)?;
            if !hints::resolves(entry, intent) {
                return None;
            }
            let id = entry["turn_id"].as_u64()?;
            let i = rows.iter().position(|r| r.turn_id == id)?;
            let row = rows.get(i)?;
            let quote = entry["quote"].as_str()?;
            if !new.contains(&i)
                || quote.trim().is_empty()
                || quote.chars().count() > 600
                || !row.evidence_text().contains(quote)
            {
                return None;
            }
            Some(Addressed {
                attempted: entry["resolution"] == "attempted",
                hint_id: *hint_id,
                text: text.clone(),
                turn_id: row.turn_id,
                quote: quote.to_owned(),
            })
        })
        .collect()
}
pub(super) struct MemoryContext<'a> {
    pub live: Option<&'a Desktop>,
    pub active: &'a [(usize, String, String)],
    pub before: &'a [store::Topic],
    pub notes: Option<&'a str>,
}
pub(super) struct BoardUpdate {
    audio_checks: crate::quality::AudioChecks,
    delta_fields: usize,
    addressed: Vec<Addressed>,
    corrections: Vec<TranscriptTurn>,
    hints: Vec<Value>,
    hint_skip: Option<&'static str>,
}

fn analysis_body(raw: &str) -> Option<Value> {
    let start = raw.find('{')?;
    // Providers sometimes wrap the object in a fence or a short explanation.
    // Preserve the outer shape when a reply contains an array of objects.
    if raw[..start].trim_end().ends_with('[') {
        return None;
    }
    serde_json::from_str(raw.get(start..=raw.rfind('}')?)?).ok()
}

pub(super) fn merge_memory(
    topics: &mut store::MeetingTopics,
    transcript: &str,
    rows: &[TranscriptTurn],
    raw: &str,
    new: std::ops::Range<usize>,
    context: MemoryContext<'_>,
) -> Result<BoardUpdate> {
    let targets = context
        .live
        .filter(|v| v.session.recheck_request.is_some())
        .map(|v| v.session.recheck_batch.as_slice())
        .unwrap_or_default();
    merge_targeted(topics, transcript, rows, raw, new, context, targets)
}

fn merge_targeted(
    topics: &mut store::MeetingTopics,
    transcript: &str,
    rows: &[TranscriptTurn],
    raw: &str,
    new: std::ops::Range<usize>,
    context: MemoryContext<'_>,
    targets: &[u64],
) -> Result<BoardUpdate> {
    let bad = tr(
        "Invalid conversation analysis.",
        "Nieprawidłowa analiza rozmowy.",
    );
    let mut data = analysis_body(raw).ok_or(bad)?;
    if !targets.is_empty() {
        let mut restrict_to_batch = |field: &str| {
            if let Some(items) = data.get_mut(field).and_then(Value::as_array_mut) {
                items.retain(|v| {
                    v["turn_id"]
                        .as_u64()
                        .is_some_and(|id| targets.contains(&id))
                });
            }
        };
        restrict_to_batch("changes");
        restrict_to_batch("spoken_notes");
        restrict_to_batch("corrections");
        restrict_to_batch("discoveries");
    }
    let first = if context
        .live
        .is_some_and(|v| v.session.drafts.listener.is_some())
    {
        new.start.saturating_sub(12)
    } else {
        crate::notes::correction_start(new.start)
    };
    let recent = first..new.end;
    let mut corrections = conversation::corrections(&data, &rows[recent.clone()]);
    let mut anchor = |field: &str| {
        if let Some(entries) = data.get_mut(field).and_then(Value::as_array_mut) {
            for entry in entries {
                if (field == "addressed" || entry["state"].is_string() && entry["state"] != "open")
                    && let Some(row) = corrections.iter().find(|r| entry["turn_id"] == r.turn_id)
                {
                    super::citations::anchor_answer(row, &mut entry["quote"]);
                }
            }
        }
    };
    anchor("addressed");
    anchor("changes");
    let addressed = addressed_hints(&data, context.active, rows, new.clone());
    // Resolve the original cue on the staged board before merging its successor.
    if let Some(live) = context.live {
        live.resolve_before_drafting(topics, &addressed);
    }
    let mut turns = turns(transcript, &rows[..new.end], 0);
    conversation::trace_joins(&mut turns, rows);
    let prior = topics.topics.clone();
    let rewritten = conversation::merge(
        topics,
        context.before,
        &turns,
        new.clone(),
        &data,
        context.notes,
    )
    .ok_or(bad)?;
    let replaced = conversation::replaced_facts(&prior, &topics.topics);
    for topic in &mut topics.topics {
        let id = board::topic_key(topic);
        // A summary that changed after this request was sent is newer.
        let sent = context.before.iter().find(|t| board::topic_key(t) == id);
        if replaced.contains(&id)
            && !rewritten.contains(&id)
            && sent.is_some_and(|t| t.fields.get("summary") == topic.fields.get("summary"))
        {
            topic.fields.remove("summary");
        }
    }
    let mut audio_checks =
        crate::quality::audio_checks(&data, turns.get(recent).unwrap_or_default());
    if new.len() == 1 || !targets.is_empty() {
        for i in new {
            if let Some(row) = rows.get(i)
                && row.short_reference()
                && (targets.is_empty() || targets.contains(&row.turn_id))
                && turns.get(i).is_some_and(|t| t["muted"] != true)
                && let Some(update) = conversation::reference_spelling(&data, row)
            {
                corrections.push(update);
            }
        }
    }
    crate::quality::check_shortened_references(&mut audio_checks, &corrections);
    let (hints, hint_skip) = match data["hints"].as_array() {
        Some(items) if !items.is_empty() => (items.clone(), None),
        _ => (
            vec![],
            crate::notes::HINT_SKIPS
                .into_iter()
                .find(|code| data["hint_skip"] == *code),
        ),
    };
    Ok(BoardUpdate {
        audio_checks,
        delta_fields: data.as_object().map_or(0, |fields| fields.len()),
        addressed,
        corrections,
        hints,
        hint_skip,
    })
}

fn lifetime(item: &Value) -> Duration {
    let seconds = item["ttl_s"]
        .as_f64()
        .or_else(|| item["ttl_s"].as_str()?.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .map(|v| v.round() as u64);
    let (min, max) = match item["importance"].as_str() {
        Some("high") => (60, 120),
        Some("low") => (15, 30),
        Some("normal") => (30, 60),
        _ => match seconds {
            Some(0..=29) => (15, 30),
            Some(60..) => (60, 120),
            _ => (30, 60),
        },
    };
    Duration::from_secs(seconds.unwrap_or(min).clamp(min, max))
}

pub(super) fn hint_from(item: &Value) -> Option<Hint> {
    let text = item["text"].as_str()?.trim();
    if text.is_empty()
        || !matches!(
            item["kind"].as_str(),
            Some("reply" | "ask" | "clarify" | "revisit" | "challenge" | "suggest" | "remind")
        )
    {
        return None;
    }
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
    Some(Hint {
        hint_id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        record: None,
        covered_follow_up: item["covered_follow_up"] == true,
        qa: None,
        subject: item["subject"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .chars()
            .take(180)
            .collect(),
        text: text.chars().take(600).collect(),
        why: item["why"].as_str().unwrap_or_default().into(),
        kind: item["kind"].as_str().unwrap_or("suggest").into(),
        topic: item["topic"]
            .as_str()
            .or_else(|| item["id"].as_str())
            .unwrap_or_default()
            .into(),
        merge_targets: if item["operation"] == "merge_topics" {
            item["targets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        } else {
            vec![]
        },
        experiment: item["experiment"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .chars()
            .take(120)
            .collect(),
        intent: item["intent"].as_str().unwrap_or_default().into(),
        sources: item["source_turn_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
            .map(|id| (id, 0))
            .collect(),
        requested: false,
        stale: false,
        retried: false,
        hidden: false,
        pinned: false,
        lifetime: lifetime(item),
        remaining: lifetime(item),
    })
}
pub(super) fn snapshot(h: &Hint) -> Value {
    let mut row = json!({"kind":h.kind,"text":h.text,"id":h.topic,"why":h.why,"intent":h.intent,"ttl_s":h.lifetime.as_secs(),"remaining_s":h.remaining.as_secs()});
    if !h.merge_targets.is_empty() {
        row["operation"] = json!("merge_topics");
        row["targets"] = json!(h.merge_targets);
    }
    if h.covered_follow_up {
        row["covered_follow_up"] = json!(true);
    }
    if !h.experiment.is_empty() {
        row["experiment"] = json!(h.experiment);
    }
    if !h.subject.is_empty() {
        row["subject"] = json!(h.subject);
    }
    if !h.sources.is_empty() {
        row["source_turn_ids"] = json!(h.sources.keys().collect::<Vec<_>>());
    }
    if h.requested {
        row["requested"] = json!(true);
    }
    if h.stale {
        row["stale"] = json!(true);
    }
    if h.retried {
        row["retried"] = json!(true);
    }
    row
}

fn turn_hash(line: &str, words: &str) -> i32 {
    let (time, speaker, _) = actions::split_line(line);
    let channel = if live::muted_line(line) {
        " muted "
    } else if live::local(speaker) {
        " mic "
    } else {
        " remote "
    };
    time.encode_utf16()
        .chain(channel.encode_utf16())
        .chain(words.encode_utf16())
        .fold(2166136261u32, |h, v| {
            (h ^ u32::from(v)).wrapping_mul(16777619)
        }) as i32
}
// Display edits and speaker labels leave the raw ASR cursor intact.
fn batch(
    text: &str,
    rows: &[TranscriptTurn],
    memory: &Value,
) -> (Vec<Value>, usize, Vec<i32>, bool) {
    let turns = turns(text, rows, 0);
    let hashes = text
        .lines()
        .zip(rows)
        .map(|(l, r)| turn_hash(l, &r.raw_text))
        .collect::<Vec<_>>();
    let first = hashes
        .iter()
        .zip(memory["cursor"].as_array().into_iter().flatten())
        .take_while(|(a, b)| b.as_i64() == Some(i64::from(**a)))
        .count();
    let mut end = first;
    let mut size = 0;
    while end < turns.len() && size < 8000 {
        size += turns[end]["text"]
            .as_str()
            .unwrap_or_default()
            .encode_utf16()
            .count()
            + 32;
        end += 1;
    }
    (
        turns[first.saturating_sub(12)..end].to_vec(),
        first,
        hashes[..end].to_vec(),
        end < turns.len(),
    )
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) struct RequestTag {
    meeting_generation: u64,
    pub(super) request_id: u64,
    pub(super) snapshot_revision: u64,
}

struct Sent {
    tag: RequestTag,
    rows: Arc<Vec<TranscriptTurn>>,
    mode: &'static str,
    snapshot: String,
    goal: String,
    before: Vec<store::Topic>,
    active: Vec<(usize, String, String)>,
    first: usize,
    cursor: Vec<i32>,
    more: bool,
}
impl Sent {
    fn compatible(&self, live: &[TranscriptTurn]) -> bool {
        // Ordered subsets allow a late turn from the other channel to
        // arrive anywhere without matching by timestamp or formatted text.
        let mut current = live.iter();
        let limit = if self.mode == "memory" {
            self.cursor.len()
        } else {
            self.rows.len()
        };
        self.rows.iter().take(limit).all(|r| {
            current.any(|now| {
                now.turn_id == r.turn_id
                    && now.raw_text == r.raw_text
                    && now.manual_edit == r.manual_edit
            })
        })
    }
}
fn hint_focus<'a>(
    rows: &'a [TranscriptTurn],
    preview: &str,
    requested: bool,
) -> Option<&'a TranscriptTurn> {
    if board::mic_only(rows) {
        if requested && !preview.is_empty() {
            return None;
        }
        return rows
            .iter()
            .rev()
            .find(|r| !r.hidden())
            .filter(|_| !remote_preview(preview));
    }
    None
}

fn remote_speech(preview: &str) -> impl Iterator<Item = &str> {
    preview.lines().filter_map(|line| {
        let (who, words) = line.split_once(" · ")?;
        (!live::local(who)).then_some(words)
    })
}

fn remote_preview(preview: &str) -> bool {
    remote_speech(preview)
        .any(|words| words.split_whitespace().count() >= 3 || actions::question_mark(words))
}

impl Desktop {
    pub(super) fn restore_hints(&mut self) {
        self.hints.clear();
        let m = &self.topics.memory;
        for (index, data) in opportunities::history(&self.topics)
            .iter()
            .enumerate()
            .rev()
        {
            if let Some(mut hint) = hint_from(data) {
                hint.hidden = true;
                hint.record = Some(index);
                hint.requested = data["requested"] == true;
                hint.stale = data["stale"] == true;
                hint.retried = data["retried"] == true;
                hint.qa = data["qa"].as_u64().map(|n| n as usize);
                self.hints.push(hint);
            }
        }
        for item in m["pins"].as_array().into_iter().flatten() {
            if let Some(h) = self
                .hints
                .iter_mut()
                .find(|h| item["text"] == h.text || item.as_str().is_some_and(|id| id == h.topic))
            {
                h.pinned = true;
                h.hidden = false;
            } else if let Some(mut h) = hint_from(item) {
                h.pinned = true;
                self.hints.push(h)
            }
        }
        for h in &self.hints {
            if h.hidden
                && h.record
                    .and_then(|i| opportunities::history(&self.topics).get(i))
                    .and_then(opportunities::stage)
                    == Some(Stage::Live)
            {
                opportunities::change(&mut self.topics, h, Stage::Unaddressed);
            }
        }
    }
    pub(super) fn persist_pins(&mut self, cx: &App) -> Result<()> {
        if !self.topics.memory.is_object() {
            self.topics.memory = json!({});
        }
        self.topics.memory["pins"] = Value::Array(
            self.hints
                .iter()
                .filter(|h| h.pinned && !h.hidden)
                .map(snapshot)
                .collect(),
        );
        self.save_topics(cx)
    }
    pub(super) fn hint_topic(&self, i: usize) -> Option<usize> {
        let id = &self.hints.get(i)?.topic;
        self.topics.topics.iter().position(|v| {
            v.fields.get("id").and_then(Value::as_str) == Some(id.as_str()) && !id.is_empty()
        })
    }
    pub(super) fn hint_placeholder(&self) -> &'static str {
        if self.streams.contains_key("memory") && self.session.hint_run.is_some() {
            return tr("Preparing a hint…", "Przygotowuję podpowiedź…");
        }
        if let Some(reason) = self.session.hint_notice {
            return t(reason);
        }
        if !self.prefs.listen
            && self.meter["preview"]
                .as_str()
                .is_some_and(|p| !p.trim().is_empty())
        {
            return t("The speaker is still talking. Select “Get hint” to use the live caption.");
        }
        t(match self.topics.memory["phase"].as_str() {
            Some("waiting") => "Waiting for the answer. Select “Get hint” to ask now.",
            Some("tangent") => "The subject changed. Select “Get hint” for a suggestion.",
            Some("listening") if !self.prefs.listen => {
                "Listening. Select “Get hint” for a follow-up."
            }
            _ if !self.prefs.automatic => "Select “Get hint” for a suggestion.",
            _ if self.transcript.is_empty() => "Listening for a useful moment to speak.",
            _ => "Nothing to add right now.",
        })
    }
    pub(super) fn sync_hints(&mut self) {
        for h in &mut self.hints {
            if !h.pinned
                && (!hints::subject_open(&self.topics, h)
                    || h.record
                        .and_then(|i| opportunities::history(&self.topics).get(i))
                        .and_then(opportunities::stage)
                        == Some(Stage::Addressed))
            {
                h.hidden = true;
            }
        }
        if !self.session.priority.is_empty()
            && !self.topics.topics.iter().any(|t| {
                t.fields
                    .get("id")
                    .is_some_and(|id| *id == self.session.priority)
                    && conversation::open(t)
            })
        {
            self.session.priority.clear();
        }
    }
    pub(super) fn output(&self, mode: &str) -> &str {
        let out = self.streams.get(mode).map_or("", |s| s.output.as_str());
        if mode == "ask" {
            crate::notes::visible_answer(out)
        } else {
            out
        }
    }
    pub(super) fn can_ask(&self) -> bool {
        !self.session.queued.contains_key("ask")
            && !self.session.handing_off
            && !self.streams.contains_key("final")
            && self.busy.is_none()
            && !self.session.finishing
    }
    pub(super) fn question_state(&self, cx: &App) -> workspace::QuestionDraft {
        workspace::QuestionDraft {
            request_id: None,
            text: self.get("question", cx),
            image: self.session.image.clone(),
            reply: self.reply,
            topic_id: self.session.ask_topic.clone(),
            account: self.prefs.account.clone(),
            model: self.question_model(cx),
        }
    }
    // The pointer can stay in the list while its last timed item is pinned or replaced.
    pub(super) fn reading_hints(&self) -> bool {
        self.hover && self.hints.iter().any(|h| !h.hidden && !h.pinned)
    }

    pub(super) fn preview_hints(&mut self, cx: &mut Context<Self>) {
        let (Some(stream), Some(run)) =
            (self.streams.get("memory"), self.session.hint_run.as_ref())
        else {
            return;
        };
        if run.preview_at.is_some() || stream.output.len() <= run.preview_offset {
            return;
        }
        if self.paused
            || !self.recording
            || self.session.finishing
            || self.session.stopping
            || self.hold_presentation()
            || self
                .session
                .active
                .get("memory")
                .is_none_or(|tag| tag.snapshot_revision != self.session.revision)
        {
            return;
        }
        let ms = self.ms();
        if run.goal != self.get("goal", cx) {
            return;
        }
        let items = crate::notes::streamed_hints(&stream.output, run.preview_offset);
        let run = self.session.hint_run.as_mut().unwrap();
        run.preview_offset = stream.output.len();
        if let Some(items) = items {
            run.preview_items(&items, &self.topics, &mut self.hints, ms);
            cx.notify();
        }
    }

    pub(super) fn hold_presentation(&self) -> bool {
        self.hover && (!self.session.held_hints.is_empty() || self.hints.iter().any(|h| !h.hidden))
    }

    pub(super) fn retire_addressed(&mut self) {
        for answer in self.session.addressed.drain(..) {
            if answer.valid(&self.turns)
                && let Some(h) = self.hints.iter_mut().find(|h| h.hint_id == answer.hint_id)
                && !h.pinned
                && h.text == answer.text
            {
                h.hidden = true;
            }
        }
    }
    pub(super) fn hint_blocked(&mut self, kind: &'static str, reason: &'static str) {
        if self.session.hint_block != Some(reason) {
            self.session.hint_block = Some(reason);
            self.log_fields(json!({"kind":kind,"mode":"hint","reason":reason,"phase":self.topics.memory["phase"]}));
        }
    }
    pub(super) fn discard_held_hints(&mut self) {
        for (items, mut run) in std::mem::take(&mut self.session.held_hints) {
            run.discard(&mut self.hints);
            run.skipped(&items, "stale");
            self.log_hint(&run, "stale");
        }
    }
    pub(super) fn switch_analysis_model(&mut self) {
        self.session.socket = Default::default();
        self.session.active.remove("memory");
        self.session.goal_requested = false;
        self.session.queued.remove("memory");
        self.streams.remove("memory");
        self.session.failed.retain(|v| *v != "memory");
        if let Some(run) = self.session.hint_run.take() {
            run.discard(&mut self.hints);
        }
        self.discard_held_hints();
        self.session.analysis_misses = 0;
        self.session.retry_analysis_at = None;
        self.session.hint_due = Some(self.ms());
    }
    fn audible_preview<'a>(&self, preview: &'a str) -> std::borrow::Cow<'a, str> {
        if self.prefs.voice_commands {
            // In-progress microphone drafts have no confirmed end timestamp.
            std::borrow::Cow::Owned(
                preview
                    .lines()
                    .filter(|l| {
                        !l.split_once(" · ")
                            .is_some_and(|(name, _)| live::local(name))
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        } else {
            live::meeting_speech(preview)
        }
    }

    pub(super) fn hint_status(&self, _cx: &App) -> String {
        let now = self.ms();
        if self.session.failed.contains(&"memory") {
            return tr("Failed", "Błąd").into();
        }
        if self.agent().is_some_and(crate::quality::Agent::delayed) {
            return tr("Live updates delayed", "Opóźnione aktualizacje na żywo").into();
        }
        if self.session.retry_analysis_at.is_some() {
            return tr("Retrying", "Ponawiam").into();
        }
        if !self.prefs.automatic {
            return tr("Manual", "Ręcznie").into();
        }
        if self.meter["interrupted"] == true {
            return tr("Overlap", "Nakładanie").into();
        }
        let preview = self.meter["preview"].as_str().unwrap_or_default();
        if preview.lines().any(|l| l.starts_with("Ja · ")) {
            return tr("Speaking", "Mówisz").into();
        }
        if self.prefs.metrics {
            let at = self
                .session
                .note_due
                .into_iter()
                .chain(self.session.hint_due.filter(|_| self.prefs.automatic))
                .min();
            if let Some(ms) = at.filter(|at| *at > now) {
                return format!("{} s", (ms - now).div_ceil(1000));
            }
        }
        tr("Listening", "Słucham").into()
    }
    pub(super) fn has_meeting_speech(&self) -> bool {
        self.lines
            .iter()
            .rev()
            .any(|line| !line.trim().is_empty() && !live::muted_line(line))
    }
    pub(super) fn automate(&mut self, dt: Duration, w: &mut Window, cx: &mut Context<Self>) {
        if !self.session.addressed.is_empty() {
            self.retire_addressed();
            cx.notify();
        }
        if !self.hold_presentation() && !self.session.held_hints.is_empty() {
            let mut topics = self.topics.clone();
            let ms = self.ms();
            let previous = self.hints.clone();
            let mut results = Vec::new();
            for (raw, mut run) in std::mem::take(&mut self.session.held_hints) {
                let outcome =
                    if run.goal == self.get("goal", cx) && self.recording && self.busy.is_none() {
                        run.echoes.extend(hints::spoken(&self.transcript));
                        run.publish_items(&raw, &mut topics, &mut self.hints, ms)
                    } else {
                        run.discard(&mut self.hints);
                        run.skipped(&raw, "stale");
                        "stale"
                    };
                results.push((run, outcome));
            }
            let saved = self.commit_topics(topics, cx);
            if let Err(e) = &saved {
                self.hints = previous;
                self.message = e.clone();
            }
            for (run, outcome) in results {
                if saved.is_err() && outcome != "stale" {
                    self.log_hint_save_failure(run);
                } else {
                    self.log_hint(&run, outcome);
                }
            }
            cx.notify();
        }
        self.withdraw_stale_hints(cx);
        self.reveal_queued_hints();
        if !self.reading_hints() && !self.paused && self.recording {
            let mut expired = Vec::new();
            for h in &mut self.hints {
                if !h.hidden && !h.pinned {
                    h.remaining = h.remaining.saturating_sub(dt);
                    h.hidden = h.remaining.is_zero();
                    if h.hidden
                        && let Some(history) = h.record
                    {
                        opportunities::change(&mut self.topics, h, Stage::Unaddressed);
                        if let Some(row) = self.topics.memory["history"].get_mut(history) {
                            row["expired"] = json!(true);
                        }
                        expired.push((history, h.lifetime.as_secs(), h.covered_follow_up));
                    }
                }
            }
            if !expired.is_empty() {
                for (history, ttl, covered) in expired {
                    self.log_fields(json!({"kind":"hint_expired","history":history,"ttl_s":ttl,"covered_follow_up":covered}));
                }
                if let Err(e) = self.save_topics(cx) {
                    self.message = e;
                }
                cx.notify();
            }
        }
        if self.busy.is_some() || self.session.finishing && !self.streams.is_empty() {
            return;
        }
        let mut mode = None;
        let mut suggest = false;
        if self.session.finishing {
            if let Some(agent) = self.agent() {
                agent.suspend_recovery(true);
            }
            // The last corrections belong into the final update.
            if self.analysis_enabled() && self.drive_editor(w, cx) {
                return;
            }
            let audio_due = self
                .session
                .drafts
                .listener
                .as_ref()
                .is_some_and(|l| l.take_pending())
                || self.session.retry_analysis_at.is_some()
                    && self.agent().is_some_and(crate::quality::Agent::draining);
            if audio_due {
                self.session.refresh_board = true;
            }
            // The final batch may flag measurements even on a short recording.
            if self.analysis_enabled()
                && self.transcript != self.session.initial_text
                && (self.prefs.automatic
                    || self.prefs.auto_notes
                    || self.session.drafts.listener.is_some())
                && self.has_meeting_speech()
                && (self.last_analysis != self.transcript || audio_due)
                && !self.session.failed.contains(&"memory")
            {
                mode = Some("memory");
            } else if let Some(backend) = self.session.pending_astra.take() {
                let action = crate::quality::Action::Astra {
                    backend,
                    settings: self.config(cx),
                    checks: std::mem::take(&mut self.session.audio_checks),
                    fallback_repair: std::mem::take(&mut self.session.pending_repair),
                };
                self.review(action, w, cx);
                return;
            } else if std::mem::take(&mut self.session.pending_repair) {
                let checks = std::mem::take(&mut self.session.audio_checks);
                self.review(
                    crate::quality::Action::Repair {
                        settings: self.config(cx),
                        latest: true,
                        checks,
                        id: None,
                    },
                    w,
                    cx,
                );
                return;
            } else if self.session.pending_speakers && !(self.end_after && self.astra_notes(cx)) {
                self.session.pending_speakers = false;
                self.review(crate::quality::Action::FinishSpeakers, w, cx);
                return;
            } else if self.analysis_enabled()
                && !self.session.failed.contains(&"memory")
                && let Some(id) = self.next_repaired_turn()
            {
                self.session.recheck = Some(id);
                mode = Some("memory");
            } else if std::mem::take(&mut self.end_after)
                && self.has_meeting_speech()
                && (self.meter["revision"].as_u64().unwrap_or_default() > 0
                    || self.transcript != self.session.initial_text)
            {
                if self.session.pending_speakers {
                    self.refine_in_parallel(w, cx);
                }
                mode = Some("final");
            } else if std::mem::take(&mut self.session.pending_speakers) {
                self.review(crate::quality::Action::FinishSpeakers, w, cx);
                return;
            } else {
                self.session.finishing = false;
                let listener = self.session.drafts.listener.take();
                let agent = listener.and_then(|l| l.as_agent().cloned());
                self.session.drafts.delta = None;
                self.session.drafts.agent = None;
                self.select_saved_notes(cx);
                if self.summary.is_empty()
                    && !self.topics.topics.is_empty()
                    && let Some(id) = &self.id
                    && let Err(error) = crate::export_live_notes(&self.backend, id)
                {
                    self.message = error;
                }
                self.session.socket = Default::default();
                self.set("pair", "", w, cx);
                let mut title = self.get("title", cx);
                if title.trim().is_empty() && !self.session.suggested.is_empty() {
                    let new = self.session.suggested.clone();
                    match crate::rename_meeting(
                        &self.backend,
                        self.id.clone().unwrap(),
                        new.clone(),
                    ) {
                        Ok(()) => {
                            title = new;
                            self.refresh(w, cx);
                        }
                        Err(e) => self.message = e,
                    }
                }
                if title.trim().is_empty() {
                    title = self.meeting_heading(cx);
                }
                self.set("title", title, w, cx);
                if self.message.is_empty() && !self.session.stop_failed {
                    self.ui.confirm(t("Meeting saved"));
                }
                if let Some(agent) = agent {
                    self.hand_off(agent, w, cx);
                }
                cx.notify();
                return;
            }
        } else if self.recording && !self.paused && self.analysis_enabled() {
            let ms = self.ms();
            self.maybe_draft(w, cx);
            self.drive_editor(w, cx);
            if self.streams.contains_key("memory") {
                self.preempt_agent(w, cx);
            } else {
                self.follow_up_stale_hint();
            }
            if self.auto_audio_repair()
                && !self.session.stopping
                && !self.session.audio_checks.is_empty()
                && ms >= self.session.verification_due
            {
                self.session.verification_due = ms + 1000;
                self.verify_while_recording(ms);
            }
            let preview = self.meter["preview"].as_str().unwrap_or_default();
            if !preview.is_empty()
                && self.session.drafts.listener.is_none()
                && !self.prefs.account.is_empty()
                && self.session.socket_account.is_empty()
                && self.prefs.automatic
                && crate::notes::provider(&self.get("memory_model", cx)) == "openai"
                && let Some(id) = &self.id
            {
                self.session.socket_account = self.prefs.account.clone();
                let socket = self.session.socket.clone();
                let profile = self.prefs.account.clone();
                let dir = self.backend.root.join(id);
                self.runtime
                    .spawn(async move { socket.warm(dir, profile).await });
            }
            // A partial caption can enrich a request, but only committed speech
            // and explicit events (including pending drafts) schedule work.
            // Agent Q&A already lives on this thread. Fold it into the next batch.
            let adaptive = self.agent().is_some_and(crate::quality::Agent::adaptive);
            let due = self.agent().is_none() && self.session.qa_due.is_some()
                || self.session.hint_requested
                || self.session.urgent
                || self.session.hint_due.is_some_and(|at| adaptive || ms >= at)
                || self.follow_up_ready();
            let changed = self.has_meeting_speech() && self.last_analysis != self.transcript;
            let manual = self.get("manual", cx);
            if self.session.observed_note.as_ref() != Some(&manual) {
                if self.session.observed_note.is_some() {
                    self.session.note_due = Some(ms + 700);
                }
                self.session.observed_note = Some(manual);
            }
            // The note's deadline is independent of the My notes debounce.
            // Promote it once, coalescing with any speech or hint due now.
            if let Some(delta) = &mut self.session.drafts.delta
                && delta.review_at.is_some_and(|at| ms >= at)
                && !self.streams.contains_key("memory")
            {
                delta.review_at = None;
                self.session.note_due = Some(ms);
            }
            let (backoff, retry) = self
                .agent()
                .map(|agent| agent.automatic_update(Instant::now()))
                .unwrap_or_default();
            if backoff && !self.session.hint_requested && !self.session.refresh_board {
                return;
            }
            let note_due = self.session.note_due.is_some_and(|at| ms >= at);
            if self.streams.contains_key("memory")
                || self.session.failed.contains(&"memory")
                || self
                    .session
                    .retry_analysis_at
                    .is_some_and(|at| Instant::now() < at || self.waiting_for_speech())
            {
                return;
            }
            let automatic = self.prefs.automatic || self.session.hint_requested;
            let no_preview = preview.trim().is_empty();
            suggest = automatic
                && due
                && (self.has_meeting_speech() || self.session.hint_requested && !no_preview);
            let settling = !adaptive && self.session.hint_due.is_some_and(|at| ms < at);
            let analyze = retry
                || self.session.retry_analysis_at.is_some()
                || (self.prefs.auto_notes || automatic || self.session.drafts.listener.is_some())
                    && (changed && !settling || note_due);
            // Coalesce passive narration. Local speech and direct questions clear
            // this deadline at commit. A new caption never pushes it further out.
            if !retry
                && (suggest || analyze)
                && ((!adaptive && self.batch_listening(ms, note_due))
                    || self.editor_busy(ms)
                    || adaptive && changed && !note_due && self.collect_speech(w, cx))
            {
                return;
            }
            if suggest || analyze {
                mode = Some("memory");
            } else if !due
                && !changed
                && !settling
                && !self.session.stopping
                && self.session.note_due.is_none()
                && self.session.recheck.is_none()
                && self.streams.is_empty()
                && no_preview
                && (self.prefs.automatic || self.prefs.auto_notes)
                && ms.saturating_sub(self.session.latest_change_ms) >= 10_000
                && ms >= self.session.next_live_recheck_ms
                && !self.session.repair_rechecks.is_empty()
                && self.rolling_audio_active()
                && let Some(id) = self.next_repaired_turn()
            {
                // Use a single bounded batch during a pause. Leave the rest
                // queued for another quiet period or the normal Stop pass.
                self.session.next_live_recheck_ms = ms + 90_000;
                self.session.recheck = Some(id);
                mode = Some("memory");
            }
        }
        if let Some(mode) = mode {
            self.automatic_request(mode, suggest, w, cx);
        }
    }

    /// The first caption that Topics took without live notes. Notes can be
    /// switched on while such a request is under way.
    fn missed_notes(&self) -> Option<usize> {
        let drafts = &self.session.drafts;
        if !self.prefs.auto_notes || drafts.listener.is_some() || drafts.delta.is_some() {
            return None;
        }
        self.turns
            .iter()
            .zip(self.lines.iter())
            .position(|(row, line)| {
                !row.hidden()
                    && !row.private_audio
                    && !live::muted_line(line)
                    && drafts.covered.contains(&row.turn_id)
                    && !drafts.noted.contains(&row.turn_id)
            })
    }
    /// Without new speech nothing else would bring those captions to the notes.
    fn schedule_missed_notes(&mut self) {
        if self.recording && !self.session.finishing && self.missed_notes().is_some() {
            self.session.refresh_board = true;
            self.session.note_due = Some(self.ms());
        }
    }

    fn batch_listening(&self, ms: u64, note_due: bool) -> bool {
        self.mode() == Mode::Device
            && (self.topics.memory["phase"] == "listening" || self.session.remote_batch || self.session.drafts.listener.is_some())
            && ms < self.session.listening_due
            // Punctuation can be missing on requests. Flush on a pause,
            // even while the previous reply still describes passive listening.
            && self.meter["remote_speech_end"].as_u64().is_none_or(|end| {
                self.meter["remote_processed"].as_u64().unwrap_or(ms).saturating_sub(end) < 2000
            })
            && !note_due
            && !self.session.urgent
            && !self.session.deferred_question
            && !self.session.hint_requested
            && (self.agent().is_some() || self.session.qa_due.is_none())
            && !self.session.direction_pending
            && self.session.retry_analysis_at.is_none()
            && !self.follow_up_ready()
            && !self.session.stopping
    }

    fn verify_while_recording(&mut self, now: u64) {
        let Some(id) = self.id.clone() else { return };
        let (file, offset, mut settings) = {
            let slot = self.backend.recording.lock().unwrap();
            let Some(session) = slot.as_ref().filter(|s| s.meeting.id == id) else {
                return;
            };
            let settings = session.settings.borrow().clone();
            (
                session.audio_file.clone(),
                session.meeting.duration,
                settings,
            )
        };
        if !settings.model.starts_with("gpt-") || !live::speech_model(&settings.model) {
            return;
        }
        let next = self.session.verification.candidate(
            &self.session.audio_checks,
            &self.turns,
            &self.lines,
            now,
            offset,
        );
        self.session.verification_from = self
            .session
            .verification
            .running()
            .chain(next.and_then(|row| row.span).map(|span| span.start))
            .min();
        let Some(row) = next else { return };
        let app = self.backend.clone();
        let dir = app.root.join(&id);
        crate::quality::context::for_row(
            &mut settings.context,
            row,
            &self.turns,
            &self.lines,
            offset,
        );
        self.session.verification.start(
            &self.runtime,
            row,
            dir.join(file),
            offset,
            settings,
            move |ms| {
                crate::update_bill(&app, &dir, &id, |report| {
                    report.repair(ms);
                    Ok(())
                })
            },
        );
    }

    // The quality pass can skip a clip or reject an unusable result. Revisit
    // only accepted changes, in transcript order, without rewinding the cursor.
    fn next_repaired_turn(&mut self) -> Option<u64> {
        while let Some(ids) = self.session.recheck_fallback.pop_front() {
            let mut queue = ids.into();
            let batch = repair_batch(&mut queue, &self.turns, &self.lines);
            if let Some(&first) = batch.first() {
                self.session.recheck_batch = batch;
                self.session.recheck_retried = true;
                return Some(first);
            }
        }
        self.session.recheck_retried = false;
        self.session.recheck_batch =
            repair_batch(&mut self.session.repair_rechecks, &self.turns, &self.lines);
        self.session.recheck_batch.first().copied()
    }

    fn automatic_request(
        &mut self,
        mode: &'static str,
        suggest: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(e) = self.request_with(mode, None, suggest, w, cx) {
            self.session.failed.push(mode);
            self.message = e;
            cx.notify();
        }
    }
    pub(super) fn can_suggest_goal(&self) -> bool {
        self.analysis_enabled()
            && self.has_meeting_speech()
            && self.busy.is_none()
            && !self.session.finishing
            && !self.streams.contains_key("final")
            && !self.streams.contains_key("memory")
    }
    pub(super) fn request(
        &mut self,
        mode: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.request_with(mode, None, false, w, cx)
    }
    pub(super) fn request_with(
        &mut self,
        mode: &'static str,
        retry: Option<workspace::QuestionDraft>,
        auto_suggest: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if !self.analysis_enabled() {
            return Err(t(
                "Analysis is off. Enable it in Models and account to ask questions via the API.",
            )
            .into());
        }
        let suggest = mode == "memory" && (auto_suggest || self.session.hint_requested);
        if mode == "memory"
            && !self.has_meeting_speech()
            && self.session.note_due.is_none()
            && !(suggest
                && self.meter["preview"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty()))
        {
            if suggest {
                self.hint_blocked("hint_skipped", "no_turn");
            }
            self.session.hint_requested = false;
            return Err(t("Wait for the first complete turn.").into());
        }
        let id = self
            .id
            .clone()
            .ok_or(tr("Open a meeting.", "Otwórz spotkanie."))?;
        if self.busy.is_some()
            || mode == "final" && !self.streams.is_empty()
            || self.streams.contains_key("final")
        {
            return Ok(());
        }
        if mode == "ask" && !self.can_ask() {
            return Ok(());
        }
        if self.streams.contains_key(mode) {
            if suggest {
                self.hint_blocked("hint_deferred", "busy");
            }
            let queued = if mode == "ask" {
                Some(self.take_question(&id, retry, w, cx)?)
            } else {
                None
            };
            self.session.queued.insert(mode, queued);
            return Ok(());
        }
        let submitted = (mode == "ask")
            .then(|| self.take_question(&id, retry, w, cx))
            .transpose()?;
        let question = submitted
            .as_ref()
            .map(|q| q.text.clone())
            .unwrap_or_default();
        let image = submitted
            .as_ref()
            .and_then(|q| q.image.as_ref())
            .map(|img| STANDARD.encode(img));
        if mode == "memory" {
            if self.session.drafts.delta.is_some() {
                agent_tools::ensure_ids(&mut self.topics);
            }
            self.save_topics(cx)?;
        }
        let snapshot = self.transcript.clone();
        let refreshing = self.session.refresh_board;
        // Audio can need another pass even with the text cursor at the end.
        // Its wake-up is independent of the working note's review clock.
        let draining =
            mode == "memory" && self.agent().is_some_and(crate::quality::Agent::draining);
        let pending_work = draining || self.session.note_due.is_some();
        let explicit_live_request = !self.session.finishing
            && (mode == "final" || refreshing || self.session.hint_requested);
        let replay = self
            .session
            .recheck
            .filter(|_| mode == "memory")
            .and_then(|id| self.turns.iter().position(|row| row.turn_id == id));
        let (batch, first, cursor, more) = if let Some(i) = replay {
            let end = self
                .session
                .recheck_batch
                .last()
                .and_then(|last| self.turns.iter().rposition(|r| r.turn_id == *last))
                .unwrap_or(i)
                .max(i)
                + 1;
            let cursor = snapshot
                .lines()
                .zip(self.turns.iter())
                .take(end)
                .map(|(line, row)| turn_hash(line, &row.raw_text))
                .collect();
            self.session.update_highlights = !self.session.finishing || self.prefs.auto_notes;
            (
                turns_in(&snapshot, &self.turns, i.saturating_sub(12)..end),
                i,
                cursor,
                false,
            )
        } else if mode == "memory" {
            self.session.retry_analysis_at = None;
            let (mut batch, mut first, cursor, more) =
                batch(&snapshot, &self.turns, &self.topics.memory);
            let refresh = std::mem::take(&mut self.session.refresh_board);
            self.session.update_highlights = refresh || self.prefs.auto_notes;
            if refresh {
                first = first.saturating_sub(3);
                if let Some(missed) = self.missed_notes().filter(|i| *i < first) {
                    first = missed;
                    batch = turns_in(
                        &snapshot,
                        &self.turns,
                        first.saturating_sub(12)..cursor.len(),
                    );
                }
            } else if first == cursor.len() && !pending_work && !suggest {
                self.last_analysis = snapshot.clone();
                return Ok(());
            }
            (batch, first, cursor, more)
        } else {
            (vec![], 0, vec![], false)
        };
        let priority = self.session.priority.clone();
        let requested = suggest && (self.session.hint_requested || !priority.is_empty());
        let wait_ms = self
            .session
            .waiting
            .remove(mode)
            .filter(|_| !requested || !priority.is_empty())
            .map(|from| self.ms().saturating_sub(from));
        self.session.next_request += 1;
        let tag = RequestTag {
            meeting_generation: self.generation,
            request_id: self.session.next_request,
            snapshot_revision: self.session.revision,
        };
        let mut guidance = Value::Null;
        if mode == "memory" {
            let hints = if replay.is_none()
                && suggest
                && !more
                && self.recording
                && !self.session.finishing
            {
                self.guidance(priority, requested, cx)
            } else {
                None
            };
            if !more && replay.is_none() && !self.prefs.automatic {
                self.session.hint_due = None;
                self.session.urgent = false;
                self.session.deferred_question = false;
            }
            if hints.is_none() && first == cursor.len() && !pending_work {
                self.last_analysis = snapshot;
                return Ok(());
            }
            let enabled = hints.is_some();
            guidance =
                hints.unwrap_or_else(|| json!({"hint_mode":"off","minuta":self.mic_state()}));
            guidance["live_hints"] = json!(enabled);
            self.session.recheck_request = replay.map(|_| tag.request_id);
            if replay.is_none() {
                self.session.recheck = None;
            } else {
                self.session.retry_analysis_at = None;
            }
            if let Some(i) = replay {
                repair_guidance(
                    &mut guidance,
                    &self.session.recheck_batch,
                    i,
                    &self.transcript,
                    &self.turns,
                    &self.topics.topics,
                );
                let notes = self.topics.memory["spoken_notes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|note| {
                        note["needs_review"] == true
                            && (note["turn_id"] == self.turns[i].turn_id
                                || note["turn_id"]
                                    .as_u64()
                                    .is_some_and(|id| self.session.recheck_batch.contains(&id)))
                    })
                    .collect::<Vec<_>>();
                if !notes.is_empty() {
                    guidance["prior_spoken_notes"] = json!(notes);
                    guidance["review_notes"] = json!(
                        "Recreate each entry in prior_spoken_notes from corrected_text in spoken_notes, using the corrected values and exact new quotes. Copy its prior quote into replaces_quote."
                    );
                }
            }
            if !more
                && (self.session.goal_requested
                    || refreshing && self.get("goal", cx).trim().is_empty())
            {
                guidance["suggest_goal"] = json!(true);
            }
            let now = self.ms();
            if let Some(run) = &mut self.session.hint_run {
                // A note-only pass can advance first before hint_due. Include the
                // local context carried by this batch, even when first == cursor.len().
                run.local_turns = batch
                    .iter()
                    .filter(|t| t["role"] == "self")
                    .filter_map(|t| t["turn_id"].as_u64())
                    .collect();
                run.timing = crate::diagnostics::HintTiming::start(
                    tag.request_id,
                    now,
                    wait_ms,
                    self.session.latest_change_ms,
                );
            }
        }
        let mut active = self
            .hints
            .iter()
            .filter(|h| {
                !h.hidden
                    && !h.pinned
                    && !self
                        .session
                        .addressed
                        .iter()
                        .any(|a| a.hint_id == h.hint_id)
            })
            .map(|h| (h.hint_id, h.text.clone(), h.intent.clone()))
            .collect::<Vec<_>>();
        if mode == "memory" {
            active.extend(self.include_waiting());
        }
        let sent = Sent {
            tag,
            rows: self.turns.clone(),
            mode,
            snapshot,
            before: self.topics.topics.clone(),
            goal: self.get("goal", cx),
            active,
            first,
            cursor,
            more,
        };
        let mut extra = self.extra(&sent, batch, image, guidance);
        if mode == "final" && self.session.finishing && self.live_drafts(cx) {
            extra.draft = self.session.drafts.ready.take();
        }
        extra.manual = self.get("manual", cx);
        extra.diagnostics = json!({"selected":{"speech":self.get("speech",cx),"memory":self.get("memory_model",cx),"final":self.get("final_model",cx)}});
        // Keep the full evidence locally. Continuations need the current subject,
        // recent facts and stable ids, not a growing archive of quotes.
        for topic in &mut extra.topics {
            topic.fields.remove("timeline");
            topic.fields.remove("task_origins");
            // The request needs question identities and state. Full source excerpts stay local.
            for q in &mut topic.questions {
                for proof in q.sources.iter_mut().chain(q.answer.iter_mut()) {
                    *proof = json!({"turn_id":proof["turn_id"]});
                }
            }
            topic
                .related
                .retain(|fact| fact.kind != store::Kind::Question || topic.questions.is_empty());
            for fact in &mut topic.related {
                fact.superseded.clear();
            }
            let limit = 8;
            if topic.related.len() > limit {
                topic.related.drain(..topic.related.len() - limit);
            }
            if mode == "memory" {
                topic.quote.clear();
                topic.fields.remove("next_entry");
                for fact in &mut topic.related {
                    fact.quote.clear();
                }
                if let Some(proof) = topic.fields.get_mut("evidence") {
                    *proof = json!({"turn_id":proof["turn_id"]});
                }
            }
        }
        let review_note = mode == "final"
            || self.session.finishing && !draining
            || refreshing && !self.session.finishing
            || draining && self.agent().is_some_and(crate::quality::Agent::delayed)
            || replay.is_some()
            || self.session.note_due.is_some();
        if mode == "memory" {
            extra.skip_highlights = !self.session.update_highlights;
            extra.hint_preferences = Some(self.get("hint_prompt", cx));
            self.session.observed_note = Some(extra.manual.clone());
            self.session.note_due = None;
        }
        let field = format!("{mode}_model");
        let live_session = (self.recording || self.session.finishing)
            && (mode == "memory" || mode == "final")
            && self.session.drafts.listener.is_some();
        let model = if mode == "ask" && self.agent_questions() {
            extra.listener = self.question_listener(&id);
            if self.recording {
                extra.turns = agent_turns(&sent.snapshot, &sent.rows);
            }
            extra.meeting_context = self.get("context", cx);
            self.question_model(cx)
        } else if live_session {
            extra.listener = self.session.drafts.listener.clone();
            extra.delta = self.delta_batch();
            if self.agent().is_some()
                && let Some(batch) = &mut extra.delta
            {
                let ms = self.ms();
                let drafts = &mut self.session.drafts;
                let delta = drafts.delta.as_mut().unwrap();
                delta.refreshing = refreshing;
                batch["state"]["note_due"] = json!(delta.note_due(
                    ms,
                    drafts.updated_ms,
                    review_note,
                    sent.first < sent.cursor.len(),
                ));
            }
            extra.explicit_live_request = explicit_live_request;
            extra.note_style = self.get("final_prompt", cx);
            extra.meeting_context = self.get("context", cx);
            if mode == "final"
                && let Some(draft) = &mut extra.draft
                && let Some(title) = &self.session.drafts.title
            {
                draft.text = format!("TITLE: {title}\n{}", draft.text);
            }
            self.get("final_model", cx)
        } else {
            self.get(&field, cx)
        };
        extra.effort = self.prefs.effort(&field, &model).to_owned();
        if mode == "memory" && crate::notes::provider(&model) == "gemini" {
            extra.gemini_cache = Some(self.session.gemini_cache.clone());
        }
        if extra.listener.is_none()
            && (self.recording || self.session.finishing)
            && matches!(mode, "memory" | "ask")
            && crate::notes::provider(&model) == "openai"
        {
            if self.session.socket_account != self.prefs.account {
                self.session.socket = Default::default();
                self.session.socket_account = self.prefs.account.clone();
            }
            let end = if mode == "memory" {
                sent.cursor.len()
            } else {
                sent.rows.len()
            };
            let start = match mode {
                "ask" if model == self.get("memory_model", cx) => {
                    history_start(&sent.snapshot, 48_000)
                }
                "ask" => history_start(&sent.snapshot, 6_000),
                _ => end.saturating_sub(12).min(sent.first),
            }
            .min(end);
            let recent = turns_in(&sent.snapshot, &sent.rows, start..end)
                .into_iter()
                .filter(|t| t["hidden"] != true)
                .collect();
            extra.live = Some((
                self.session
                    .socket
                    .clone()
                    .with_limit(self.prefs.compact_at),
                self.backend.root.join(&id),
                recent,
            ));
        }
        let request = crate::Request {
            snapshot: crate::store::dialogue(&sent.snapshot, &sent.rows),
            request_id: submitted.as_ref().and_then(|q| q.request_id.clone()),
            glossary: actions::entries(&self.get("words", cx)),
            account: self.prefs.account.clone(),
            model,
            mode: mode.into(),
            prompt: if mode == "memory" {
                self.get("summary_prompt", cx)
            } else {
                self.get(&format!("{mode}_prompt"), cx)
            },
            previous: self.summary.clone(),
            question,
            extra,
            reply_to: submitted.as_ref().and_then(|q| q.reply),
            topic_id: submitted.as_ref().and_then(|q| q.topic_id.clone()),
            after: !self.recording,
        };
        if mode == "ask" {
            self.ui.answer_scroll.scroll_to_bottom();
            self.session.active_question = submitted;
        }

        self.launch_request(id, request, sent, wait_ms, w, cx);
        Ok(())
    }
    pub(super) fn take_question(
        &mut self,
        id: &str,
        retry: Option<QuestionDraft>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<QuestionDraft> {
        if let Some(e) = &self.session.questions_error {
            return Err(e.clone());
        }
        let fresh = retry.is_none();
        let mut draft = retry.unwrap_or_else(|| self.question_state(cx));
        if draft.text.trim().is_empty() {
            return Err(t("Enter a question.").into());
        }
        if !self.has_meeting_speech() && draft.image.is_none() {
            if self.recording {
                return Err(t("Wait for the first complete turn or add an image.").into());
            }
            if self.summary.is_empty() && !self.questions.iter().any(|q| q.answer.is_some()) {
                return Err(t("No meeting content. Add an image to your question.").into());
            }
        }
        if draft.account.is_empty()
            || draft.model.is_empty()
            || self.prefs.account != draft.account
            || self.question_model(cx) != draft.model
        {
            return Err(t("Choose an account and a model for questions.").into());
        }
        draft.request_id.get_or_insert_with(|| {
            format!(
                "{}-{}",
                id,
                chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
            )
        });
        self.session
            .failed_questions
            .retain(|q| q.request_id != draft.request_id);
        if fresh {
            self.set("question", "", w, cx);
            self.session.image = None;
            self.reply = None;
            self.session.ask_topic = None;
        }

        Ok(draft)
    }
    fn focus_terms(&self, cx: &App) -> String {
        let mut terms = vec![self.get("goal", cx)];
        if terms[0].is_empty() {
            terms.push(
                self.topics.memory["purpose"]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
            );
        }
        terms.push(
            self.topics.memory["focus"]
                .as_str()
                .unwrap_or_default()
                .into(),
        );
        for topic in self.topics.topics.iter().filter(|t| conversation::open(t)) {
            terms.push(topic.title.clone());
            if let Some(intent) = topic.fields.get("intent").and_then(Value::as_str) {
                terms.push(intent.into())
            }
            terms.extend(
                topic
                    .fields
                    .get("gaps")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned),
            );
        }
        terms.join(" ")
    }
    fn mic_state(&self) -> Value {
        let count = self
            .lines
            .iter()
            .rev()
            .take(12)
            .filter(|line| actions::split_line(line).1 == "Ja")
            .count();
        json!({"microphone_active":count>0,"local_turn_count":count,
            "ui_labels":[t("Open"), t("Covered"), t("All"), tr("Hold for command","Polecenie głosowe"),
                tr("Hold to reply","Przytrzymaj, by odpowiedzieć"),tr("Hold to ask","Przytrzymaj, by zapytać"),
                tr("Note added","Dodano notatkę"),tr("No command recognized.","Nie rozpoznano polecenia."),t("Questions"),t("My notes")],
            "recent_status":self.session.recent_status.filter(|(at,_)| self.ms().saturating_sub(*at)<30_000).map(|(_,text)|text)
        })
    }
    pub(super) fn guidance(
        &mut self,
        priority: String,
        requested: bool,
        cx: &App,
    ) -> Option<Value> {
        let qa = self
            .session
            .qa_due
            .or_else(|| self.questions.iter().rposition(|q| q.answer.is_some()))
            .filter(|_| self.prefs.use_qa)
            .and_then(|i| {
                self.questions
                    .get(i)
                    .filter(|q| q.answer.is_some())
                    .map(|q| (i, q))
            })
            .map(|(i, q)| {
                let id = q
                    .topic_id
                    .as_deref()
                    .map(|id| merge::canonical(&self.topics, id))
                    .filter(|id| {
                        self.topics
                            .topics
                            .iter()
                            .any(|t| t.fields.get("id").is_some_and(|v| v == id))
                    })
                    .unwrap_or_default();
                (i, id.to_owned())
            });
        let explore = self.session.qa_due.is_some() && self.prefs.use_qa;
        let prior = self
            .hints
            .iter()
            .filter(|h| !h.hidden && !h.pinned)
            .map(|h| (h.hint_id, h.clone()))
            .collect::<Vec<_>>();
        let current = prior
            .iter()
            .enumerate()
            .map(|(i, (_, h))| {
                let mut data = self::snapshot(h);
                data["index"] = json!(i);
                data
            })
            .collect::<Vec<_>>();
        let preview = if self.meter["local_draft"] == true {
            ""
        } else {
            self.meter["preview"].as_str().unwrap_or_default().trim()
        };
        let audible = self.audible_preview(preview);
        let preview = audible.trim();
        let voice_request = self.session.voice_hint.take().filter(|_| requested);
        if self.prefs.voice_commands
            && voice_request.is_none()
            && preview.is_empty()
            && !self.has_meeting_speech()
        {
            self.session.hint_requested = false;
            self.hint_blocked("hint_skipped", "no_turn");
            return None;
        }
        let commentary = hint_focus(&self.turns, preview, requested)
            .filter(|_| {
                self.lines
                    .last()
                    .is_none_or(|line| actions::split_line(line).1 == "Ja")
            })
            .filter(|_| priority.is_empty() && !self.session.finishing);
        let interim = if commentary.is_none()
            && !self.session.finishing
            && (self.session.hint_requested || self.prefs.listen && remote_preview(preview))
        {
            preview
                .chars()
                .skip(preview.chars().count().saturating_sub(2000))
                .collect::<String>()
        } else {
            String::new()
        };
        let listening = !self.session.finishing
            && priority.is_empty()
            && self.prefs.listen
            && (self.topics.memory["phase"] == "listening" || !interim.is_empty());
        let steering = std::mem::take(&mut self.session.direction_pending);
        let reword = requested
            && !steering
            && voice_request.is_none()
            && priority.is_empty()
            && !prior.is_empty();
        let explicitly_requested = requested;
        let requested = requested || explore;

        self.session.priority.clear();
        self.session.hint_requested = false;
        self.session.urgent |= std::mem::take(&mut self.session.deferred_question);
        let direct = std::mem::take(&mut self.session.urgent) && commentary.is_none();
        self.session.hint_due = None;
        self.session.hinted = self.transcript.clone();
        let overlapping = board::overlap(&self.turns);
        let mut audible_lines = self.lines.iter().rev().filter(|l| !live::muted_line(l));
        let last = audible_lines.next();
        let prior_line = audible_lines.next();
        let local_speaking = self.meter["interrupted"] == true
            || preview.lines().any(|line| line.starts_with("Ja · "));
        let local_turn = last.is_some_and(|l| actions::split_line(l).1 == "Ja");
        let coach = commentary.is_some_and(|r| requested || self.prefs.listen && r.span.is_some());
        if self.session.finishing
            || !requested
                && !direct
                && !self.prefs.listen
                && (commentary.is_some() || self.topics.memory["phase"] == "listening")
        {
            self.hint_blocked(
                "hint_skipped",
                if self.session.finishing {
                    "finishing"
                } else {
                    "quiet"
                },
            );
            return None;
        }
        self.session.qa_due = None;
        let mut echoes = hints::spoken(&self.transcript);
        echoes.extend(hints::spoken(&interim));
        if self.prefs.use_qa
            && let Some(q) = self.questions.iter().rev().find(|q| q.answer.is_some())
        {
            echoes.insert(hint_key(&q.question));
        }
        self.session.hint_block = None;
        self.session.hint_notice = None;
        if coach {
            self.session.commentary_sent = commentary.map(|r| r.turn_id);
        }
        let reviewing = self.follow_up_ready();
        self.session.hint_run = Some(hints::HintRun {
            reviewing,
            commentary: coach,
            direct,
            explore,
            qa,
            prior,
            priority: priority.clone(),
            invited: overlapping
                || coach
                || requested
                || listening
                || direct
                || local_turn
                || local_speaking
                || reviewing,
            skip_reply: !direct
                && !local_turn
                && prior_line.is_some_and(|p| {
                    let (_, speaker, words) = actions::split_line(p);
                    speaker == "Ja" && actions::question_mark(words)
                }),
            requested: explicitly_requested,
            voice_request: voice_request.clone(),
            reword,
            echoes,
            goal: self.get("goal", cx),
            ..Default::default()
        });

        let models = ["memory_model"].map(|field| {
            let model = if self.session.drafts.listener.is_some(){self.get("final_model",cx)}else{self.get(field, cx)};
            let mode = field.trim_end_matches("_model");
            let effort =
                crate::notes::effort::resolve(&model, mode, self.prefs.effort(field, &model));
            let tasks = self.meter["costs"]["tasks"].as_array().map(Vec::as_slice).unwrap_or_default();
            let cache = billing::cache_rate(tasks,mode);
            let last = tasks.iter()
                .find(|task| task["mode"] == mode && task["model"] == model)
                .map(|task| &task["timing"]["last"]["total_ms"]);
            let plan = self.uses_plan() && crate::notes::provider(&model) == "openai";
            json!({"task":mode,"model":model,"effort":effort.unwrap_or("default"),"last_ms":last,"input_cache_rate":cache,
                "billing":if plan {"ChatGPT plan (no API charge)"} else {"API"}})
        });
        let mut minuta = self.mic_state();
        minuta["models"] = json!(models);
        minuta["elapsed_ms"] = json!(self.ms());
        minuta["automatic_hints"] = json!(self.prefs.automatic);
        minuta["live_notes"] = json!(self.prefs.auto_notes);
        minuta["transcription"] = json!(self.get("speech", cx));
        Some(json!({
            "recent_evidence":self.turns.iter().zip(self.lines.iter()).rev().filter(|(r,l)|!r.hidden() && !live::muted_line(l)).take(3).map(|(r,_)|json!({"turn_id":r.turn_id,"text":r.visible()})).collect::<Vec<_>>(),
            "commentary":commentary.map(|r|json!({"turn_id":r.turn_id,"text":r.visible()})),
            "hint_mode":if explicitly_requested {"manual"} else if direct && !requested {"direct"} else {"auto"},
            "direct":direct && !requested && !self.session.finishing,
            "priority":priority,"interim":interim,
            "voice_request":voice_request,
            "qa_refresh":explore,"requested":explicitly_requested,"while_listening":listening,
            "review_follow_ups":reviewing,"local_speaking":local_speaking,"local_turn":local_turn,
            "opportunities": opportunities::drafts(&self.topics).take(12).map(|(i,r)|json!({"history":i,"state":r["state"],"topic":r["id"],"kind":r["kind"],"intent":r["intent"],"text":r["text"],"question_intent":r["question_intent"],"source_turn":r["source"]["turn_id"]})).collect::<Vec<_>>(),
            "current":current,"reword":reword,"pinned":self.topics.memory["pins"],
            "dismissed":self.topics.memory["dismissed"],
            "resolved":self.topics.memory["resolved_hints"],
            "minuta":minuta
        }))
    }
    // Board continuations omit the general context. Keep the latest role, objective
    // and recently discussed gaps available even across a socket checkpoint.
    fn coaching(&self, sent: &Sent) -> Value {
        let memory = &self.topics.memory;
        let origin = if sent.goal.trim().is_empty() {
            "unset"
        } else if memory["auto_goal"] == sent.goal {
            "automatic"
        } else {
            "user"
        };
        let mut coaching = json!({
            "role":memory["role"], "purpose":memory["purpose"],
            "goal_source":origin, "goal":sent.goal.chars().take(600).collect::<String>()
        });
        if self.session.hint_run.is_some() {
            let recent = sent
                .rows
                .iter()
                .rev()
                .take(12)
                .map(|row| row.turn_id)
                .collect::<Vec<_>>();
            let mut gaps = Vec::new();
            for topic in sent.before.iter().filter(|t| conversation::open(t)) {
                for q in &topic.questions {
                    if !q.pending() || q.gaps.is_empty() {
                        continue;
                    }
                    let Some(position) = q
                        .answer
                        .iter()
                        .chain(&q.sources)
                        .filter_map(|proof| proof["turn_id"].as_u64())
                        .filter_map(|id| recent.iter().position(|&n| n == id))
                        .min()
                    else {
                        continue;
                    };
                    gaps.push((position, topic, q));
                }
            }
            gaps.sort_by_key(|entry| entry.0);
            coaching["recent_gaps"] = json!(
                gaps.into_iter()
                    .take(3)
                    .map(|(_, topic, q)| json!({
                        "topic":board::topic_key(topic), "intent":q.intent, "gaps":q.gaps
                    }))
                    .collect::<Vec<_>>()
            );
            coaching["remote_caption"] = json!(remote_preview(
                self.meter["preview"].as_str().unwrap_or_default()
            ));
        }
        coaching
    }

    fn extra(
        &self,
        sent: &Sent,
        batch: Vec<Value>,
        image: Option<String>,
        mut guidance: Value,
    ) -> crate::notes::Extra {
        let memory = &self.topics.memory;
        if sent.mode == "memory" {
            guidance["coaching"] = self.coaching(sent);
        }
        let history = memory["history"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if sent.mode == "memory" && guidance.is_object() {
            guidance["hint_history"]=Value::Array(history.iter().rev().take(8).map(|h|{
                json!({"topic":h["id"],"intent":h["intent"],"state":h["state"],"expired":h["expired"],"at":h["at"],"qa":h["qa"],"operation":h["operation"],"targets":h["targets"]})
            }).collect());
        }
        crate::notes::Extra {
            image,
            direction: if self.recording && matches!(sent.mode, "memory" | "ask") {
                self.session.direction.clone()
            } else {
                String::new()
            },
            spoken_notes: conversation::verified_notes(memory),
            goal: sent.goal.clone(),
            context: json!({"phase":memory["phase"],"focus":memory["focus"],"role":memory["role"],"purpose":memory["purpose"],
                "self_name":memory["self_name"],"actions":tasks::context(&self.topics)}),
            topics: sent.before.clone(),
            turns: batch.into_iter().filter(|t| t["hidden"] != true).collect(),
            first_new: sent.first,
            guidance,
            recent_hints: history
                .iter()
                .rev()
                .filter(|h| h["at"].is_u64())
                .take(12)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .filter_map(|h| {
                    let text = h["text"].as_str()?.chars().take(480).collect::<String>();
                    Some(match h["intent"].as_str().filter(|i| !i.is_empty()) {
                        Some(intent) => format!("{text} [{intent}]"),
                        None => text,
                    })
                })
                .collect(),
            active_hints: sent
                .active
                .iter()
                .enumerate()
                .map(|(index, (id, text, intent))| {
                    let mut data = json!({"index":index,"text":text,"intent":intent});
                    if let Some(h) = self.hints.iter().find(|h| h.hint_id == *id) {
                        data["topic"] = json!(h.topic);
                        data["kind"] = json!(h.kind);
                        if !h.experiment.is_empty() {
                            data["experiment"] = json!(h.experiment);
                        }
                    }
                    data
                })
                .collect(),
            last_qa: self
                .session
                .hint_run
                .as_ref()
                .and_then(|run| run.qa.as_ref())
                .filter(|_| sent.mode == "memory" && self.prefs.use_qa)
                .and_then(|(i, topic)| self.questions.get(*i).map(|q| (i, topic, q)))
                .map(|(i, topic, q)| {
                    format!(
                        "qa={i} topic={}\nPrivate question: {}\nAI hypothesis: {}",
                        topic,
                        q.question.chars().take(350).collect::<String>(),
                        q.answer
                            .as_deref()
                            .unwrap_or_default()
                            .chars()
                            .take(1050)
                            .collect::<String>()
                    )
                }),
            ..Default::default()
        }
    }
    fn launch_request(
        &mut self,
        id: String,
        mut request: crate::Request,
        sent: Sent,
        wait_ms: Option<u64>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = sent.mode;
        let local_save = mode == "final" && request.extra.listener.is_some();
        let model = request.model.clone();
        let after = request.after && mode == "ask";
        let fallback = (after && request.extra.listener.is_some()).then(|| {
            let model = self.get("ask_model", cx);
            let effort = self.prefs.effort("ask_model", &model).to_owned();
            (model, effort)
        });
        let (tx, rx) = mpsc::channel();
        let tx = crate::ReplyStream::new(tx);
        let first_delta = tx.first.clone();
        if mode == "memory" && self.recording && self.mode() == Mode::Device {
            self.session.listening_due = self.ms() + self.prefs.pace(16_000);
            self.session.remote_batch = true;
        }
        self.session.active.insert(mode, sent.tag);
        self.streams.insert(mode, Reply::new(rx));
        let start = Instant::now();
        let kind = match mode {
            "memory" => "analysis_started",
            _ => "request_started",
        };
        let mut event = json!({"kind":kind,"mode":mode,"request_id":sent.tag.request_id,"revision":sent.tag.snapshot_revision});
        event["model"] = json!(model);
        event["effort"] = json!(
            crate::notes::effort::resolve(&model, mode, &request.extra.effort).unwrap_or("default")
        );
        if mode == "memory"
            && let Some(run) = &self.session.hint_run
        {
            let trigger = if run.requested {
                "manual"
            } else if run.commentary {
                "commentary"
            } else if request.extra.guidance["direct"] == true {
                "direct"
            } else if request.extra.guidance["while_listening"] == true {
                "listening"
            } else {
                "automatic"
            };
            event["trigger"] = json!(trigger);
        }
        self.log_fields(event);
        let references =
            (!self.session.files.is_empty() && matches!(mode, "memory" | "ask")).then(|| {
                let focus = if mode == "ask" {
                    request.question.clone()
                } else {
                    self.focus_terms(cx)
                };
                (self.session.files.clone(), focus)
            });
        self.task(
            w,
            cx,
            |b| async move {
                if let Some((files, focus)) = references {
                    let context = if mode == "memory" {
                        request
                            .extra
                            .turns
                            .iter()
                            .filter_map(|t| t["text"].as_str())
                            .collect::<Vec<_>>()
                            .join(" ")
                    } else {
                        live::meeting_speech(&request.snapshot).into_owned()
                    };
                    request.extra.requirements = tokio::task::spawn_blocking(move || {
                        documents::excerpts(&files, &focus, &context)
                    })
                    .await
                    .map_err(|e| e.to_string())?;
                }
                let mut reply = crate::assist(&b, id.clone(), &mut request, &tx).await;
                let mut switched = false;
                if reply.is_err()
                    && let Some((model, effort)) = fallback
                    && agent::use_question_fallback(&mut request, model, effort).await
                {
                    switched = true;
                    // Reuse the reservation so the answer still belongs to this question.
                    reply = if request.model.trim().is_empty() {
                        Err(t("Choose an account and a model for questions.").into())
                    } else {
                        crate::assist(&b, id.clone(), &mut request, &tx).await
                    };
                }
                let questions = (mode == "ask" && !after)
                    .then(|| store::folder(&b.root, &id).and_then(|dir| store::questions(&dir)));
                let elapsed = start.elapsed().as_millis() as u64;
                let first_ms = first_delta
                    .get()
                    .map_or(elapsed, |t| t.duration_since(start).as_millis() as u64);
                if reply.is_ok()
                    && !local_save
                    && let Ok(sample) = serde_json::from_value(
                        json!({"wait_ms":wait_ms,"first_ms":first_ms,"total_ms":elapsed}),
                    )
                {
                    let _ = crate::record_timing(
                        &b,
                        id,
                        if after { "followup" } else { mode }.into(),
                        request.model,
                        sample,
                    );
                }
                Ok((reply, questions, switched))
            },
            move |v, r, w, cx| {
                if !v.owns(&sent) {
                    return;
                }
                let current = sent.tag.snapshot_revision == v.session.revision;
                let reply = r.map_err(crate::notes::Failure::from).and_then(
                    |(reply, questions, switched)| {
                        if switched {
                            v.use_profile_questions(cx);
                            if reply.is_ok() {
                                v.message = t(
                                    "Codex thread unavailable. Using the profile’s question model.",
                                )
                                .into();
                            }
                        }
                        if current && let Some(questions) = questions {
                            match questions {
                                Ok(rows) => {
                                    if v.recording
                                        && v.prefs.use_qa
                                        && v.prefs.automatic
                                        && reply.is_ok()
                                        && let Some(draft) = &v.session.active_question
                                        && draft.request_id.is_some()
                                        && let Some(i) = rows.iter().position(|q| {
                                            q.request_id == draft.request_id && q.answer.is_some()
                                        })
                                    {
                                        v.session.qa_due = Some(i);
                                    }
                                    v.questions = rows;
                                    v.ui.answer_scroll.scroll_to_bottom();
                                }
                                Err(e) => {
                                    v.session.questions_error = Some(e.clone());
                                    v.message = e;
                                }
                            }
                        }
                        reply
                    },
                );
                if reply.is_err() && v.uses_plan() {
                    let profile = &v.prefs.account;
                    v.accounts["chatgpt"][profile] =
                        crate::chatgpt::status(&v.backend.root, profile);
                }
                v.complete(sent, reply, w, cx);
                if let Some(notice) = v
                    .session
                    .drafts
                    .listener
                    .as_ref()
                    .and_then(crate::quality::Listener::notice)
                {
                    v.message = notice;
                }
                if let Some(queued) = v.take_queued(mode) {
                    if v.busy.is_none() && !v.session.finishing {
                        match v.request_with(mode, queued.clone(), false, w, cx) {
                            Ok(()) => {
                                if mode == "memory" && !v.streams.contains_key(mode) {
                                    v.session.goal_requested = false;
                                }
                                return;
                            }
                            Err(e) => v.message = e,
                        }
                    }
                    if mode == "memory" {
                        v.session.goal_requested = false;
                    }
                    if let Some(q) = queued {
                        v.session.failed_questions.push(q);
                    }
                }
            },
        );
    }
    fn take_queued(&mut self, mode: &'static str) -> Option<Option<workspace::QuestionDraft>> {
        let queued = self.session.queued.remove(mode);
        if mode == "memory" {
            if queued.is_some()
                && self.session.drafts.listener.is_some()
                && !self.session.finishing
                && (self.session.hint_requested || self.session.refresh_board)
            {
                self.session.failed.retain(|name| *name != mode);
                self.session.retry_analysis_at = None;
                return queued;
            }
            if self.session.failed.contains(&mode) {
                // A terminal error ends the batch. A later refresh starts with fresh intent.
                self.session.hint_requested = false;
                self.session.voice_hint = None;
                self.session.priority.clear();
                self.session.refresh_board = false;
                self.session.goal_requested = false;
                return None;
            }
            if self.session.retry_analysis_at.is_some() {
                // The shared timer will consume the pending intent.
                return None;
            }
        }
        queued
    }

    fn owns(&self, sent: &Sent) -> bool {
        self.generation == sent.tag.meeting_generation
            && self.session.active.get(sent.mode) == Some(&sent.tag)
    }
    fn log_hint_save_failure(&mut self, mut run: hints::HintRun) {
        run.discard(&mut self.hints);
        run.timing.shown = 0;
        if run.preview.is_empty() {
            run.timing.first_visible_ms = None;
        }
        for d in &mut run.timing.decisions {
            if d.selected() {
                d.reason = "save_failed";
            }
            d.history = None;
        }
        self.log_hint(&run, "failed");
    }
    fn log_hint(&mut self, run: &hints::HintRun, outcome: &'static str) {
        if run.requested {
            self.session.hint_notice = match outcome {
                "silent" => Some(match run.timing.hint_skip {
                    Some("insufficient_context") => "Too little context for a hint.",
                    Some("already_showing") => "The relevant hint is already visible.",
                    _ => "No suggestion from the model this time.",
                }),
                "filtered" => Some("No new hint matched the conversation."),
                _ => None,
            };
        }
        if let Some(id) = &self.id {
            run.timing
                .record(&self.backend.root, id, run.requested, outcome);
        }
    }
    fn complete(
        &mut self,
        sent: Sent,
        r: std::result::Result<crate::AssistReply, crate::notes::Failure>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = sent.mode;

        if !self.owns(&sent) {
            return;
        }
        self.session.active.remove(mode);
        let Some(stream) = self.streams.remove(mode) else {
            return;
        };
        if mode == "ask" {
            self.session.document_revision += 1;
        }
        let start = stream.started;
        let kind = if r.is_ok() {
            "request_finished"
        } else {
            "request_failed"
        };
        self.log_fields(json!({"kind":kind,"mode":mode,"request_id":sent.tag.request_id,"revision":sent.tag.snapshot_revision,"duration_ms":start.elapsed().as_millis() as u64}));
        self.session
            .elapsed
            .insert(mode, start.elapsed().as_millis() as u64);
        let run = if mode == "memory" {
            self.session.hint_run.take().map(|mut run| {
                run.timing.complete();
                run
            })
        } else {
            None
        };
        let stale = sent.tag.snapshot_revision != self.session.revision
            || mode == "memory"
                && (sent.goal != self.get("goal", cx) || !sent.compatible(&self.turns));
        if stale {
            if mode == "memory" {
                self.session.socket.invalidate("stale");
                self.session.goal_requested = false;
                self.finish_recheck(&sent, true);
            }
            if let Some(mut run) = run {
                run.discard(&mut self.hints);
                if let Ok(reply) = &r
                    && let Some(body) = analysis_body(&reply.text)
                    && let Some(items) = body["hints"].as_array()
                {
                    run.skipped(items, "stale");
                }
                self.log_hint(&run, "stale");
            }
            if mode == "ask" {
                self.session.active_question = None;
            }
            return;
        }
        let reply = match r {
            Ok(reply) => reply,
            Err(error) => {
                if let Some(run) = &run {
                    run.discard(&mut self.hints);
                    self.log_hint(run, "failed");
                }
                if self.session.recheck_request == Some(sent.tag.request_id) && mode == "memory" {
                    let transient = matches!(error, crate::notes::Failure::Transient(_));
                    if !self.finish_recheck(&sent, transient) {
                        self.message = error.message();
                    }
                    return;
                }
                if mode == "memory"
                    && matches!(error, crate::notes::Failure::Transient(_))
                    && (self.retry_analysis("transient_error", &sent, run.as_ref(), cx)
                        || self.retry_last_clips())
                {
                    return;
                }
                self.message = error.message();
                self.session.failed.push(mode);
                if mode == "ask" {
                    if let Some(q) = self.session.active_question.take() {
                        self.session.failed_questions.push(q);
                    }
                    if !self.recording
                        && self.busy.is_none()
                        && !self.session.queued.contains_key("ask")
                    {
                        self.reload(w, cx);
                    }
                }
                return;
            }
        };
        self.session.failed.retain(|name| *name != mode);
        match mode {
            "ask" => {
                self.session.active_question = None;
                if !self.recording
                    && self.busy.is_none()
                    && !self.session.queued.contains_key("ask")
                {
                    self.reload(w, cx);
                }
            }
            "memory" => {
                let more = sent.more;
                let rechecking = self.session.recheck_request == Some(sent.tag.request_id);
                self.complete_memory(sent, reply.text, run, cx);
                if self.recording
                    && !rechecking
                    && !more
                    && !self.session.goal_requested
                    && !self.session.finishing
                    && !self.session.failed.contains(&mode)
                    && self.session.retry_analysis_at.is_none()
                    && let Err(error) = self.adopt_goal(w, cx)
                {
                    self.message = error;
                }
                if self.session.goal_requested && self.session.retry_analysis_at.is_none() {
                    if more && !self.session.failed.contains(&mode) && !self.session.finishing {
                        self.session.queued.insert(mode, None);
                    } else {
                        self.session.goal_requested = false;
                        if !self.session.failed.contains(&mode)
                            && !self.session.finishing
                            && !self.ui.goal
                            && self.get("goal", cx).trim().is_empty()
                        {
                            if let Some(value) = self.goal_suggestion().map(str::to_owned) {
                                // Show the proposal without moving focus out of the user's active editor.
                                self.set("goal_suggestion", value.clone(), w, cx);
                                self.ui.preview_goal = Some(value);
                            } else {
                                self.message = tr(
                                    "No clear goal yet. You can set it manually.",
                                    "Cel nie jest jeszcze jasny. Możesz go ustawić ręcznie.",
                                )
                                .into();
                            }
                        }
                    }
                }
                self.offer_corrections();
                if self.recording {
                    self.learn(w, cx);
                }
            }
            _ => {
                self.summary = reply.text;
                if mode == "final" {
                    if !self.session.finishing {
                        self.session.tab = Tab::Brief;
                    }
                    self.reload(w, cx);
                }
                if let Some(title) = reply.suggested_title {
                    self.session.suggested = title;
                }
            }
        }
    }
    // At Stop the timer drains retries before starting the final note. A
    // second transient batch failure isolates its members for one last try.
    fn finish_recheck(&mut self, sent: &Sent, retry: bool) -> bool {
        if self.session.recheck_request != Some(sent.tag.request_id) {
            return false;
        }
        self.session.recheck_request = None;
        self.session.socket.invalidate("recheck");
        if self
            .session
            .recheck
            .is_some_and(|id| sent.rows.get(sent.first).is_none_or(|r| r.turn_id != id))
        {
            return false;
        }
        if retry
            && self.session.finishing
            && !self.session.recheck_batch.is_empty()
            && !self.session.failed.contains(&"memory")
        {
            let ids = std::mem::take(&mut self.session.recheck_batch);
            self.session.recheck = None;
            if !self.session.recheck_retried {
                self.session.recheck_fallback.push_back(ids);
                return true;
            }
            if ids.len() > 1 {
                self.session
                    .recheck_fallback
                    .extend(ids.into_iter().map(|id| vec![id]));
                return true;
            }
        }
        if retry
            && self.busy.is_none()
            && !self.session.failed.contains(&"memory")
            && !self.session.recheck_retried
            && self.session.recheck.is_some()
            && !self.session.finishing
            && !self.session.stopping
        {
            self.session.recheck_retried = true;
            self.session.queued.insert("memory", None);
            return true;
        }
        self.session.recheck = None;
        self.session.recheck_batch.clear();
        self.session.recheck_retried = false;
        false
    }
    fn waiting_for_speech(&self) -> bool {
        let Some(after) = self
            .session
            .drafts
            .agent
            .as_ref()
            .and_then(|a| a.retry_after_turn)
        else {
            return false;
        };
        !self
            .turns
            .iter()
            .zip(self.lines.iter())
            .rev()
            .any(|(row, line)| {
                row.turn_id > after
                    && !row.hidden()
                    && !row.private_audio
                    && !live::muted_line(line)
            })
    }

    fn retry_analysis(
        &mut self,
        reason: &'static str,
        sent: &Sent,
        run: Option<&hints::HintRun>,
        cx: &App,
    ) -> bool {
        if reason == "transient_error" {
            self.session.socket.detach();
        } else {
            self.session.socket.invalidate(reason);
        }
        let previous_mode = reason == "transient_error"
            && self
                .session
                .drafts
                .agent
                .as_ref()
                .is_some_and(|agent| agent.previous_audio_request == Some(sent.tag.request_id));
        if !previous_mode {
            self.session.analysis_misses = self.session.analysis_misses.saturating_add(1);
        }
        self.session.retry_analysis_at = None;
        if !self.recording || self.session.finishing {
            return false;
        }
        let misses = self.session.analysis_misses;
        let recoverable = reason == "transient_error"
            && self.prefs.agent_audio == agent::AgentAudio::Single
            && self.agent().is_some();
        let speech = sent.first < sent.cursor.len()
            || self.agent().is_some_and(crate::quality::Agent::draining);
        let (delay, wait_for_speech) = match misses {
            // Restore the old request's intent below without spending a
            // retry or delaying the first update in the new mode.
            _ if previous_mode => (0, false),
            1 => (5, false),
            2 => (10, false),
            _ if !recoverable => return false,
            // End timer retries for a quiet note review without disabling
            // live updates when someone speaks again.
            _ if !speech => (0, true),
            3 => (30, false),
            4 => (60, false),
            _ => (120, true),
        };
        if let Some(agent) = &mut self.session.drafts.agent {
            // Count captions that arrived during the failed turn.
            agent.retry_after_turn = wait_for_speech.then(|| {
                sent.rows
                    .iter()
                    .map(|r| r.turn_id)
                    .max()
                    .unwrap_or_default()
            });
        }
        let now = self.ms();
        if let Some(run) = run {
            if run.requested && !run.voice_handled && !self.session.hint_requested {
                self.session.hint_requested = true;
                self.session.voice_hint.clone_from(&run.voice_request);
                self.session.priority.clone_from(&run.priority);
            }
            if run.explore && !run.qa_handled && self.session.qa_due.is_none() && self.prefs.use_qa
            {
                self.session.qa_due = run.qa.as_ref().map(|(i, _)| *i);
            }
            if self.session.hinted == self.transcript {
                self.session.urgent |= run.direct;
                if run.commentary {
                    self.session.commentary_sent = None;
                }
                self.session.hint_due = Some(now);
            }
        }
        let agent_batch = self
            .session
            .drafts
            .delta
            .as_ref()
            .filter(|_| self.agent().is_some());
        if !self.get("manual", cx).trim().is_empty()
            || agent_batch.is_some_and(|batch| !batch.defer_note)
        {
            self.session.note_due.get_or_insert(now);
        }
        self.session.refresh_board |= self.session.update_highlights && !self.prefs.auto_notes
            || agent_batch.is_some_and(|batch| batch.refreshing);
        self.schedule_missed_notes();
        self.session.retry_analysis_at = Some(Instant::now() + Duration::from_secs(delay));
        true
    }

    // One wake-up for the whole queue. New turns join the next board batch.
    // The model sees the merged drafts and decides what still needs asking.
    fn follow_up_ready(&self) -> bool {
        self.session.review_follow_ups
            && self.analysis_enabled()
            && self.prefs.automatic
            && self.prefs.listen
            && self.recording
            && !self.paused
            && !self.session.finishing
            && self.ms().saturating_sub(self.session.latest_change_ms) >= self.prefs.pace(900)
            && !self.hints.iter().any(|h| !h.hidden)
            && self.session.held_hints.is_empty()
            && self.has_meeting_speech()
            && opportunities::drafts(&self.topics)
                .take(12)
                .any(|(_, row)| opportunities::follow_up(row))
    }

    fn resolve_before_drafting(&self, topics: &mut store::MeetingTopics, addressed: &[Addressed]) {
        for answer in addressed {
            if answer.valid(&self.turns)
                && let Some(h) = self
                    .hints
                    .iter()
                    .find(|h| h.hint_id == answer.hint_id && h.text == answer.text && !h.pinned)
                && h.record.is_none_or(|i| {
                    opportunities::history(topics).get(i).is_some_and(|r| {
                        r["text"] == h.text
                            && matches!(
                                opportunities::stage(r),
                                Some(Stage::Live | Stage::Pending | Stage::Unaddressed)
                            )
                    })
                })
            {
                hints::remember_resolution(
                    topics,
                    h,
                    answer.turn_id,
                    &answer.quote,
                    answer.attempted,
                );
            }
        }
    }

    fn complete_memory(
        &mut self,
        sent: Sent,
        text: String,
        mut run: Option<hints::HintRun>,
        cx: &mut Context<Self>,
    ) {
        let mode = sent.mode;
        let mut topics = self.topics.clone();
        let BoardUpdate {
            audio_checks,
            delta_fields,
            addressed,
            corrections,
            hints,
            hint_skip,
        } = match merge_memory(
            &mut topics,
            &sent.snapshot,
            &sent.rows,
            &text,
            sent.first..sent.cursor.len(),
            MemoryContext {
                live: Some(self),
                active: &sent.active,
                before: &sent.before,
                notes: self
                    .session
                    .update_highlights
                    .then_some(self.get("manual", cx).as_str()),
            },
        ) {
            Ok(items) => items,
            Err(e) => {
                if let Some(run) = &run {
                    run.discard(&mut self.hints);
                    self.log_hint(run, "invalid");
                }
                if self.session.recheck_request == Some(sent.tag.request_id) {
                    if !self.finish_recheck(&sent, true) {
                        self.message = e;
                    }
                } else if !self.retry_analysis("invalid_reply", &sent, run.as_ref(), cx) {
                    self.session.failed.push(mode);
                    self.message = e;
                }
                return;
            }
        };
        self.session.analysis_misses = 0;
        self.session.retry_analysis_at = None;
        let rechecking = self.session.recheck_request == Some(sent.tag.request_id);
        if !rechecking {
            topics.memory["cursor"] = json!(&sent.cursor);
        } else {
            for key in ["focus", "role", "purpose"] {
                topics.memory[key] = self.topics.memory[key].clone();
            }
            topics.memory["phase"] = self.topics.memory["phase"].clone();
            topics.memory["suggested_goal"] = self.topics.memory["suggested_goal"].clone();
        }
        if self.transcript != sent.snapshot {
            conversation::reconcile_turns(&mut topics, &self.transcript, &self.turns);
        }
        let mut live = self.hints.clone();
        let mut held = None;
        let mut outcome = None;
        let reviewed = run.as_ref().is_some_and(|r| r.reviewing);
        if let Some(run) = run.take_if(|_| self.session.drafts.delta.is_some()) {
            // Tool calls already published accepted cards. A skipped turn,
            // rejected hint or changed final answer can leave previews behind.
            run.discard(&mut live);
            let result = run.published();
            outcome = Some((run, result));
        }
        if let Some(mut run) = run {
            run.timing.hint_skip = hint_skip;
            run.timing.proposed = hints.len();
            if self.session.finishing || !self.recording || self.session.stopping {
                run.discard(&mut live);
                run.skipped(&hints, "stopped");
                outcome = Some((run, "stopped"));
            } else if run.preview.is_empty() && self.hold_presentation() && !hints.is_empty() {
                run.timing.held = true;
                held = Some((hints, run));
            } else {
                for h in &mut live {
                    if !h.pinned
                        && addressed.iter().any(|a| {
                            a.hint_id == h.hint_id && a.text == h.text && a.valid(&self.turns)
                        })
                    {
                        h.hidden = true;
                    }
                }
                let result = run.publish_items(&hints, &mut topics, &mut live, self.ms());
                outcome = Some((run, result));
            }
        }
        let mut changed_drafts = Vec::new();
        let mut pending = false;
        for (i, row) in opportunities::drafts(&topics).take(12) {
            if opportunities::follow_up(row) {
                pending = true;
                if opportunities::history(&self.topics).get(i) != Some(row) {
                    changed_drafts.push(i);
                }
            }
        }
        let queued = pending
            && (!changed_drafts.is_empty() || self.session.review_follow_ups)
            && (!reviewed || sent.rows.len() < self.turns.len());
        let previous = std::mem::replace(&mut self.hints, live);
        if let Err(e) = self.commit_topics(topics, cx) {
            self.hints = previous;
            if let Some((run, _)) = outcome {
                self.log_hint_save_failure(run);
            } else if let Some((items, mut run)) = held {
                run.skipped(&items, "save_failed");
                self.log_hint(&run, "failed");
            }
            if rechecking {
                self.finish_recheck(&sent, false);
            } else {
                self.session.failed.push(mode);
            }
            self.message = e;
            return;
        }
        // Delta records processed turns on delivery. Targeted replays never
        // advance the live queue.
        if !rechecking && self.session.drafts.delta.is_none() {
            let ids = sent.rows.iter().take(sent.cursor.len()).map(|r| r.turn_id);
            let drafts = &mut self.session.drafts;
            drafts.covered.extend(ids.clone());
            if self.session.update_highlights {
                drafts.noted.extend(ids);
            }
            self.schedule_missed_notes();
        }
        if self.auto_audio_repair() && (self.recording || self.session.pending_repair) {
            crate::quality::merge_audio_checks(&mut self.session.audio_checks, audio_checks);
        }
        if reviewed || !changed_drafts.is_empty() || self.session.review_follow_ups != queued {
            self.meeting_event(
                json!({"kind":"follow_up_queue","request_id":sent.tag.request_id,
                "changed_history":changed_drafts,"reviewed":reviewed,"queued":queued}),
            );
        }
        self.session.review_follow_ups = queued;
        let changes = self
            .topics
            .topics
            .iter()
            .filter(|t| {
                let key = board::topic_key(t);
                sent.before
                    .iter()
                    .find(|old| board::topic_key(old) == key)
                    .is_none_or(|old| {
                        old.fields.get("evidence") != t.fields.get("evidence")
                            || old.fields.get("summary") != t.fields.get("summary")
                            || old.fields.get("timeline") != t.fields.get("timeline")
                            || old.title != t.title
                    })
            })
            .map(|t| {
                json!({"id":board::topic_key(t),"title":t.title,"status":t.status,
            "summary":t.fields.get("summary"),"evidence":t.fields.get("evidence")})
            })
            .collect::<Vec<_>>();
        if !changes.is_empty() || !addressed.is_empty() {
            let resolved=addressed.iter().filter(|a|a.valid(&self.turns)).map(|a|
                json!({"turn_id":a.turn_id,"quote":a.quote,"text":a.text,"attempted":a.attempted})).collect::<Vec<_>>();
            self.meeting_event(
                json!({"kind":"board_update","request_id":sent.tag.request_id,
                "topics":changes,"resolution_candidates":resolved}),
            );
        }
        self.session.held_hints.extend(held);
        if let Some((run, result)) = outcome {
            self.follow_up_refused_hints(&run);
            self.log_hint(&run, result);
        }
        self.log_fields(
            json!({"kind":"analysis_finished","mode":"memory","request_id":sent.tag.request_id,
            "delta_fields":delta_fields,"reply_bytes":text.len(),"addressed":addressed.len(),
            "phase":self.topics.memory["phase"],"topics":self.topics.topics.len()}),
        );
        let note_current = self.session.drafts.listener.is_some()
            && self.turns.starts_with(&sent.rows)
            && crate::notes::speech(&sent.snapshot, &sent.rows)
                == crate::notes::speech(
                    &self
                        .transcript
                        .lines()
                        .take(sent.rows.len())
                        .collect::<Vec<_>>()
                        .join("\n"),
                    &self.turns[..sent.rows.len()],
                );
        if let Err(e) = self.apply_corrections(corrections, cx) {
            self.message = e;
        }
        if rechecking {
            self.finish_recheck(&sent, false);
        } else if self.transcript != sent.snapshot {
            // A live correction can land while a request is still producing
            // the first citation of that turn.
            self.queue_live_repairs(&sent.rows, &self.turns.clone());
        }
        self.session.addressed.extend(addressed);
        self.retire_addressed();
        if rechecking {
            return;
        }
        if sent.more {
            self.finish_delta(&sent.snapshot, &sent.rows[..sent.cursor.len()]);
            return;
        }
        if self.topics.memory["phase"] == "return"
            && self.session.hinted != self.transcript
            && self.session.hint_due.is_none()
        {
            let now = self.ms();
            self.session.hint_due.get_or_insert(now);
        }
        self.finish_delta(&sent.snapshot, &sent.rows);
        if note_current
            && let Some(data) = analysis_body(&text)
            && let Some(note) = data["note"].as_str().filter(|s| !s.trim().is_empty())
        {
            let end = sent.rows.len();
            if end <= self.turns.len()
                && sent.rows.iter().zip(self.turns.iter()).all(|(a, b)| {
                    a.turn_id == b.turn_id
                        && a.manual_edit == b.manual_edit
                        && a.raw_text == b.raw_text
                })
            {
                let prefix = self
                    .transcript
                    .lines()
                    .take(end)
                    .collect::<Vec<_>>()
                    .join("\n");
                self.session.drafts.title = data["title"]
                    .as_str()
                    .and_then(|s| s.lines().next())
                    .map(String::from);
                self.session.drafts.updated_ms = Some(self.ms());
                self.session.drafts.ready = Some(crate::notes::Draft {
                    speech: crate::notes::speech(&prefix, &self.turns[..end]),
                    text: note.to_owned(),
                });
            }
        }
        self.last_analysis = if sent
            .rows
            .iter()
            .map(|r| r.turn_id)
            .eq(self.turns.iter().map(|r| r.turn_id))
        {
            self.transcript.clone()
        } else {
            sent.snapshot
        };
    }
}

#[cfg(test)]
#[path = "hint_replay.rs"]
mod hint_replay;

#[cfg(test)]
mod tests {
    use super::{TranscriptTurn, conversation, json, lifetime, merge_memory, store};

    #[gpui_kit::test]
    fn second_pass_stop_reloads_flac_and_rechecks_before_final(cx: &mut gpui_kit::TestAppContext) {
        use crate::{audio, cohere, live};
        use std::time::Duration;
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                let dir = v.backend.root.join(v.id.as_ref().unwrap());
                let file = "audio.wav";
                let mut wav = hound::WavWriter::create(dir.join(file), audio::SPEC).unwrap();
                for _ in 0..480000 {
                    wav.write_sample(0i16).unwrap();
                    wav.write_sample(250i16).unwrap();
                }
                wav.finalize().unwrap();
                let feed = live::Feed::default();
                {
                    let mut c = feed.lock().unwrap();
                    c.audio_file = file.into();
                    c.voices.separate = true;
                    c.voices.status = Some("ready");
                    c.voices.extend(20000, vec![(0, 20000, 1)]).unwrap();
                }
                let mut words = vec![];
                for (i, s) in ["One", "two.", "Three.", "Four."].into_iter().enumerate() {
                    let ms = i as u64 * 5000;
                    live::local_final(&feed, &dir, 1, ms..ms + 5000, s, true, vec![]);
                    words.push((if i == 1 { "too." } else { s }.to_owned(), ms, ms + 5000));
                }
                let settings =
                    serde_json::from_value(json!({"account":"personal","model":cohere::ID,
                "languages":["en"],"delay":"medium","keywords":[],"context":"","voices":true}))
                    .unwrap();
                v.prefs.analysis = true;
                v.prefs.automatic = true;
                v.prefs.final_notes = true;
                v.recording = true;
                v.begin_session();
                v.session.mode = Some(super::Mode::Device);
                {
                    let c = feed.lock().unwrap();
                    v.update_captions(c.transcript(), c.turns(), cx);
                }
                v.last_analysis = v.transcript.clone();
                v.meter["revision"] = json!(4);
                *v.backend.recording.lock().unwrap() = Some(crate::Session {
                    engine: Some(cohere::mock::ready(words)),
                    cohere_second_pass: true,
                    rolling: None,
                    audio_file: file.into(),
                    settings: tokio::sync::watch::channel(settings).0,
                    additions: tokio::sync::mpsc::unbounded_channel().0,
                    recorder: audio::Recorder::recorded(Duration::from_secs(20)),
                    meeting: store::read(&dir).unwrap(),
                    feed,
                    worker: f.rt.spawn(async {}),
                });
                v.click(super::A::Stop, w, cx);
            })
        });
        f.until(cx, |v| v.pending == 0);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                let dir = v.backend.root.join(v.id.as_ref().unwrap());
                assert!(dir.join("audio.flac").is_file() && !dir.join("audio.wav").exists());
                assert_eq!(v.turns[0].visible(), "One too.", "{}", v.message);
                assert_eq!(v.turns[0].raw_text, "One");
                assert!(v.turns[1].hidden());
                let mut guidance = json!({});
                super::corrected_guidance(&mut guidance, 0, &v.transcript, &v.turns, &[]);
                assert_eq!(guidance["corrected_text"], "One too.");
                assert_eq!(guidance["original_asr"], "One two.");
                assert_eq!(v.session.repair_rechecks, [v.turns[0].turn_id]);
                v.automate(Duration::ZERO, w, cx);
                assert_eq!(v.session.recheck, Some(v.turns[0].turn_id));
                assert!(v.streams.contains_key("memory") && !v.streams.contains_key("final"));
                let sent = super::Sent {
                    mode: "memory",
                    tag: v.session.active["memory"],
                    rows: v.turns.clone(),
                    snapshot: v.transcript.clone(),
                    goal: v.get("goal", cx),
                    before: vec![],
                    active: vec![],
                    first: 0,
                    cursor: super::batch(&v.transcript, &v.turns, &json!({})).2,
                    more: false,
                };
                v.complete(
                    sent,
                    Ok(crate::AssistReply {
                        text: json!({"phase":"discussion","changes":[]}).to_string(),
                        suggested_title: None,
                    }),
                    w,
                    cx,
                );
                v.automate(Duration::ZERO, w, cx);
                assert!(v.streams.contains_key("final") && !v.streams.contains_key("memory"));
            })
        });
    }

    #[test]
    fn repair_batch_skips_missing_and_protected_turns_and_bounds_context() {
        let mut rows = (1..=22)
            .map(|id| {
                let mut r = TranscriptTurn::new(id, "old");
                r.display_text = "new".into();
                r.correction = Some(store::Correction {
                    heard: "old".into(),
                    likely: "new".into(),
                    reason: "proofread".into(),
                    source: "proofread".into(),
                    confidence: 0.99,
                    vocabulary: false,
                });
                r
            })
            .collect::<Vec<_>>();
        let mut lines = vec!["[00:00] Ada · new".to_owned(); rows.len()];
        let mut queue = (0..=22).collect();
        rows[0].manual_edit = Some("confirmed".into());
        lines[1] = "[00:00] Ja (muted) · new".into();
        lines[19] = "x".repeat(16_001);
        assert_eq!(
            super::repair_batch(&mut queue, &rows, &lines),
            (3..=18).collect::<Vec<_>>()
        );
        assert_eq!(super::repair_batch(&mut queue, &rows, &lines), [19]);
        assert_eq!(super::repair_batch(&mut queue, &rows, &lines), [20]);
        assert_eq!(super::repair_batch(&mut queue, &rows, &lines), [21, 22]);
        assert!(queue.is_empty());
    }

    #[test]
    fn recheck_batch_ignores_model_edits_to_context() {
        let text = "[00:00] Ada · One\n[00:01] Ada · Two\n[00:02] Ada · Three";
        let rows = TranscriptTurn::legacy(text);
        let data = json!({"corrections":[{"turn_id":rows[1].turn_id,"heard":"Two","likely":"Too","confidence":1.0,"reason":"spelling"}],
            "changes":[{"title":"Unexpected","kind":"observation","turn_id":rows[1].turn_id,"quote":"Two","text":"Another fact."}]});
        let mut topics = store::MeetingTopics::default();
        let update = super::merge_targeted(
            &mut topics,
            text,
            &rows,
            &data.to_string(),
            0..3,
            super::MemoryContext {
                live: None,
                active: &[],
                before: &[],
                notes: Some(""),
            },
            &[rows[0].turn_id, rows[2].turn_id],
        )
        .unwrap();
        assert!(update.corrections.is_empty());
        assert!(topics.topics.is_empty());
    }

    #[gpui_kit::test]
    fn lag_only_shows_for_scheduled_live_analysis(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                crate::i18n::set_ui_language("en");
                v.captions(String::new(), cx);
                v.recording = true;
                v.begin_session();
                v.prefs.metrics = true;
                v.prefs.analysis = true;
                v.prefs.auto_notes = false;
                v.prefs.automatic = false;
                v.captions("[00:00] Ada · Hello".into(), cx);
                v.meter["ms"] = json!(312_000);
                cx.notify();
            });
            w.render_frame(cx);
            assert!(w.find_all("analysis-lag").is_empty());
            for (ms, expected) in [
                (14_999, "Topics: Caught up"),
                (15_000, "Topics: 15s · 1t"),
                (29_999, "Topics: 29s · 1t"),
            ] {
                entity.update(cx, |v, cx| {
                    v.prefs.auto_notes = true;
                    v.meter["ms"] = json!(ms);
                    cx.notify();
                });
                w.render_frame(cx);
                assert_eq!(w.find("analysis-lag").label(), Some(expected));
            }
        });
    }

    #[gpui_kit::test]
    fn topics_and_notes_report_the_updates_they_took_part_in(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, _, cx| {
            entity.update(cx, |v, cx| {
                crate::i18n::set_ui_language("en");
                v.captions(String::new(), cx);
                v.recording = true;
                v.begin_session();
                v.prefs.analysis = true;
                v.prefs.automatic = true;
                v.prefs.auto_notes = true;
                v.prefs.auto_repair = false;
                v.meter["ms"] = json!(60_000);
                let mut update = |v: &mut super::Desktop, text: &str, notes| {
                    v.captions(text.into(), cx);
                    let sent = super::Sent {
                        mode: "memory",
                        tag: Default::default(),
                        rows: v.turns.clone(),
                        snapshot: v.transcript.clone(),
                        goal: String::new(),
                        before: vec![],
                        active: vec![],
                        first: 0,
                        cursor: super::batch(&v.transcript, &v.turns, &json!({})).2,
                        more: false,
                    };
                    v.session.update_highlights = notes;
                    let data = json!({"phase":"listening","changes":[],"hints":[]});
                    v.complete_memory(sent, data.to_string(), None, cx);
                    v.lanes(cx).iter().map(|l| l.label()).collect::<Vec<_>>()
                };
                let one = "[00:05] Ada · First";
                let two = format!("{one}\n[00:25] Ada · Second");
                assert_eq!(
                    update(v, one, true),
                    ["Topics: Caught up", "Notes: Caught up"]
                );
                // This request left before live notes were switched on.
                assert_eq!(
                    update(v, &two, false),
                    ["Topics: Caught up", "Notes: 35s · 1t"]
                );
                assert_eq!(
                    update(v, &two, true),
                    ["Topics: Caught up", "Notes: Caught up"]
                );
            });
        });
    }

    #[gpui_kit::test]
    fn notes_enabled_during_a_request_catch_up_in_silence(cx: &mut gpui_kit::TestAppContext) {
        use crate::desktop::A;
        use std::time::Duration;
        let f = crate::desktop::tests::Fixture::new(cx, true);
        // The second round loses the first notes refresh on the way.
        for fail in [false, true] {
            f.run(cx, |entity, w, cx| {
                entity.update(cx, |v, cx| {
                    crate::i18n::set_ui_language("en");
                    v.captions(String::new(), cx);
                    v.recording = true;
                    v.begin_session();
                    v.streams.clear();
                    v.prefs.analysis = true;
                    v.prefs.automatic = true;
                    v.prefs.auto_notes = false;
                    v.prefs.auto_repair = false;
                    v.topics = Default::default();
                    v.last_analysis.clear();
                    v.meter = json!({"ms":60_000});
                    let text = (1..=6)
                        .map(|i| format!("[00:0{i}] Ada · Point {i}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    v.captions(text, cx);
                    let sent = |v: &super::Desktop| super::Sent {
                        mode: "memory",
                        tag: v.session.active["memory"],
                        rows: v.turns.clone(),
                        snapshot: v.transcript.clone(),
                        goal: String::new(),
                        before: vec![],
                        active: vec![],
                        first: 0,
                        cursor: super::batch(&v.transcript, &v.turns, &json!({})).2,
                        more: false,
                    };
                    let reply = || {
                        let text = json!({"phase":"listening","changes":[],"hints":[]}).to_string();
                        crate::AssistReply {
                            text,
                            suggested_title: None,
                        }
                    };
                    let notes = |v: &super::Desktop, cx: &gpui_kit::App| {
                        let lanes = v.lanes(cx);
                        lanes
                            .iter()
                            .find(|l| l.id == "notes-lag")
                            .map(|l| l.label())
                    };
                    v.meter["ms"] = json!(80_000);
                    v.automate(Duration::ZERO, w, cx);
                    assert!(v.streams.contains_key("memory"));
                    assert!(!v.session.update_highlights);
                    v.click(A::NoteTime("1".into()), w, cx);
                    let request = sent(v);
                    v.complete(request, Ok(reply()), w, cx);
                    assert_eq!(notes(v, cx).as_deref(), Some("Notes: 1m 19s · 6t"));
                    assert_eq!(v.missed_notes(), Some(0));

                    // Nobody speaks. The next tick asks for the missing notes.
                    v.meter["ms"] = json!(81_000);
                    v.automate(Duration::ZERO, w, cx);
                    assert!(v.streams.contains_key("memory"));
                    assert!(v.session.update_highlights);
                    if fail {
                        let request = sent(v);
                        let offline = crate::notes::Failure::Transient("offline".into());
                        v.complete(request, Err(offline), w, cx);
                        assert!(v.session.retry_analysis_at.is_some());
                        v.session.retry_analysis_at = Some(std::time::Instant::now());
                        v.automate(Duration::ZERO, w, cx);
                        assert!(v.streams.contains_key("memory"));
                        assert!(v.session.update_highlights);
                    }
                    let request = sent(v);
                    v.complete(request, Ok(reply()), w, cx);
                    assert_eq!(notes(v, cx).as_deref(), Some("Notes: Caught up"));
                    let requests = v.session.next_request;
                    for ms in [82_000, 90_000, 120_000] {
                        v.meter["ms"] = json!(ms);
                        v.automate(Duration::ZERO, w, cx);
                    }
                    assert!(v.streams.is_empty());
                    assert_eq!(v.session.next_request, requests);
                });
            });
        }
    }

    #[gpui_kit::test]
    fn recording_lag_excludes_muted_and_command_turns(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                crate::i18n::set_ui_language("en");
                v.captions(String::new(), cx);
                v.recording = true;
                v.begin_session();
                v.prefs.analysis = true;
                v.prefs.automatic = true;
                v.prefs.metrics = true;
                v.meter["ms"] = json!(80_000);
                v.captions(
                    "[00:00] Ja (muted) · Private\n[00:01] Ja → Minuta · Command".into(),
                    cx,
                );
                cx.notify();
            });
            w.render_frame(cx);
            assert_eq!(w.find("analysis-lag").label(), Some("Topics: Caught up"));
            for collapsed in [false, true] {
                entity.update(cx, |v, cx| {
                    let text = (5..13)
                        .map(|s| format!("[00:{s:02}] Ada · Turn {s}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    v.captions(text, cx);
                    v.ui.metrics_collapsed = collapsed;
                    cx.notify();
                });
                w.render_frame(cx);
                assert_eq!(w.find("analysis-lag").label(), Some("Topics: 1m 15s · 8t"));
                assert!(w.find_all("audio-lag").is_empty());
            }
        });
    }

    #[gpui_kit::test]
    fn astra_progress_during_silence(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        const BAR: &str = "astra-live-progress";
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            let first = "[08:59] Ada · Last sentence.";
            entity.update(cx, |v, cx| {
                crate::i18n::set_ui_language("en");
                v.recording = true;
                v.begin_session();
                v.prefs.analysis = true;
                v.prefs.metrics = true;
                v.ui.no_hints = true;
                v.ui.no_notes = true;
                v.captions(first.into(), cx);
                cx.notify();
            });
            w.render_frame(cx);
            assert!(w.find_all(BAR).is_empty());
            entity.update(cx, |v, cx| {
                v.session.drafts.listener = Some(Default::default());
                cx.notify();
            });
            w.render_frame(cx);
            assert_eq!(w.find(BAR).label(), Some("Astra Live · Update pending"));
            entity.update(cx, |v, cx| {
                let mut reply = crate::desktop::Reply::new(std::sync::mpsc::channel().1);
                reply.started -= std::time::Duration::from_secs(14);
                v.streams.insert("memory", reply);
                v.meter["ms"] = json!(557_400);
                cx.notify();
            });
            w.render_frame(cx);
            assert!(
                w.find(BAR)
                    .label()
                    .unwrap()
                    .starts_with("Astra Live · Updating note · ")
            );
            let both = format!("{first}\n[09:17] Ada · Another point.");
            let relabeled = both.replace("Ada", "Sam");
            for (captions, ms, state) in [
                (&both, 559_900, "Update pending"),
                (&both, 559_900, "Listening"),
                (&relabeled, 580_000, "Draft needs refresh"),
                (&relabeled, 590_000, "Listening"),
            ] {
                entity.update(cx, |v, cx| {
                    let sent = super::Sent {
                        mode: "memory",
                        tag: Default::default(),
                        rows: v.turns.clone(),
                        snapshot: v.transcript.clone(),
                        goal: String::new(),
                        before: vec![],
                        active: vec![],
                        first: 0,
                        cursor: super::batch(&v.transcript, &v.turns, &json!({})).2,
                        more: false,
                    };
                    let data = json!({"phase":"listening","changes":[],"hints":[],"note":"Done."});
                    v.captions(captions.clone(), cx);
                    v.streams.clear();
                    v.meter["ms"] = json!(ms);
                    v.complete_memory(sent, data.to_string(), None, cx);
                    cx.notify();
                });
                w.render_frame(cx);
                let at = if ms == 590_000 {
                    "00:09:50"
                } else {
                    "00:09:19"
                };
                assert_eq!(
                    w.find(BAR).label(),
                    Some(format!("Astra Live · {state} · Last update {at}").as_str())
                );
            }
            entity.update(cx, |v, cx| {
                v.captions(both, cx);
                cx.notify();
            });
            w.render_frame(cx);
            assert_eq!(
                w.find(BAR).label(),
                Some("Astra Live · Draft needs refresh · Last update 00:09:50")
            );
        });
    }

    #[gpui_kit::test]
    fn coaching_follows_role_changes_and_keeps_an_accepted_goal(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.captions(
                    "[00:01] Ja · What changed?\n[00:03] Ada · The queue grew.".into(),
                    cx,
                );
                let sent = |v: &super::Desktop| super::Sent {
                    mode: "memory",
                    tag: Default::default(),
                    rows: v.turns.clone(),
                    snapshot: v.transcript.clone(),
                    goal: v.topics.goal.clone(),
                    before: v.topics.topics.clone(),
                    active: vec![],
                    first: 0,
                    cursor: super::batch(&v.transcript, &v.turns, &json!({})).2,
                    more: false,
                };
                assert_eq!(v.coaching(&sent(v))["goal_source"], "unset");
                let update = |role: &str, purpose: &str| {
                    json!({
                        "phase":"discussion", "changes":[], "hints":[],
                        "role":role, "purpose":purpose, "suggested_goal":purpose
                    })
                    .to_string()
                };
                v.ui.notes.goal_open = true;
                v.complete_memory(sent(v), update("Listener", "Learn what changed"), None, cx);
                v.adopt_goal(w, cx).unwrap();
                assert_eq!(v.topics.goal, "Learn what changed");
                v.ui.notes.goal_open = false;
                assert_eq!(v.coaching(&sent(v))["purpose"], "Learn what changed");
                assert_eq!(v.coaching(&sent(v))["goal_source"], "automatic");
                for wording in ["Check what changed", "Understand what changed"] {
                    let paraphrase = json!({
                        "phase":"discussion", "changes":[], "hints":[],
                        "role":"Listener", "purpose":"Learn what changed", "suggested_goal":wording
                    });
                    v.complete_memory(sent(v), paraphrase.to_string(), None, cx);
                    assert!(v.goal_suggestion().is_none());
                }
                v.complete_memory(
                    sent(v),
                    update("Incident lead", "Coordinate recovery"),
                    None,
                    cx,
                );
                v.adopt_goal(w, cx).unwrap();
                assert_eq!(v.topics.goal, "Learn what changed");
                assert_eq!(v.coaching(&sent(v))["role"], "Incident lead");
                v.meter["ms"] = json!(v.ms() + 60_000);
                v.ui.notes.goal_open = true;
                v.adopt_goal(w, cx).unwrap();
                assert_eq!(v.topics.goal, "Learn what changed");
                v.ui.notes.goal_open = false;
                v.adopt_goal(w, cx).unwrap();
                let extra = v.extra(&sent(v), vec![], None, json!({"live_hints":false}));
                assert_eq!(extra.guidance["coaching"]["role"], "Incident lead");
                assert_eq!(extra.guidance["coaching"]["goal"], "Coordinate recovery");
                assert!(extra.guidance["coaching"]["recent_gaps"].is_null());
                v.click(super::A::UseGoal, w, cx);
                v.complete_memory(
                    sent(v),
                    update("Presenter", "Explain the results"),
                    None,
                    cx,
                );
                v.adopt_goal(w, cx).unwrap();
                assert_eq!(v.coaching(&sent(v))["goal_source"], "user");
                assert_eq!(v.coaching(&sent(v))["role"], "Presenter");
                assert_eq!(v.topics.goal, "Coordinate recovery");
                let saved = store::topics(&v.backend.root.join(v.id.as_ref().unwrap())).unwrap();
                assert_eq!(saved.goal, "Coordinate recovery");
                assert_eq!(saved.memory["role"], "Presenter");
            })
        });
    }

    #[gpui_kit::test]
    fn answered_detail_and_queued_follow_up_can_share_one_response(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, _, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.prefs.analysis = true;
                v.prefs.automatic = true;
                v.prefs.listen = true;
                v.captions("[00:01] Ja · What failed and why?\n[00:04] Ada · Timed out.".into(), cx);
                v.topics.topics = vec![serde_json::from_value(json!({
                    "id":"network","title":"Network","status":"open","questions":[{
                        "intent":"failure","text":"What failed and why?","state":"open",
                        "sources":[{"turn_id":1,"index":0,"speaker":"Ja","quote":"What failed and why?"}]
                    }]
                })).unwrap()];
                let mut old = super::hint_from(&json!({
                    "topic":"network","kind":"clarify","intent":"failure","text":"What failed?"
                })).unwrap();
                super::hints::remember(&mut v.topics, &mut old, 2000);
                let sent = super::Sent {
                    mode: "memory", tag: Default::default(), rows: v.turns.clone(),
                    snapshot: v.transcript.clone(), goal: String::new(),
                    before: v.topics.topics.clone(),
                    active: vec![(old.hint_id,old.text.clone(),old.intent.clone())],
                    first: 1, cursor: super::batch(&v.transcript,&v.turns,&json!({})).2, more:false,
                };
                v.hints.push(old);
                let response = json!({
                    "phase":"discussion","hints":[],"hint_skip":"mid_answer",
                    "addressed":[{"index":0,"intent":"failure","turn_id":2,"quote":"Timed out.",
                        "reason":"The symptom is known.","resolution":"answered"}],
                    "changes":[{"id":"network","intent":"failure","turn_id":2,"quote":"Timed out.",
                        "state":"partial","known":"Timeout","gaps":["Cause"],
                        "opportunity":{"intent":"failure","kind":"clarify","text":"Why did it time out?"}}]
                });
                v.complete_memory(sent,response.to_string(),Some(Default::default()),cx);
                let history=super::opportunities::history(&v.topics);
                assert_eq!(history[0]["state"],"addressed");
                assert_eq!(history[1]["state"],"pending");
                assert_eq!(history[1]["text"],"Why did it time out?");
                let ready_at = v.session.latest_change_ms + v.prefs.pace(900);
                v.meter = json!({"ms":ready_at - 1,"preview":""});
                assert!(!v.follow_up_ready());
                v.meter["ms"] = json!(ready_at);
                assert!(v.follow_up_ready());
            })
        });
    }

    #[gpui_kit::test]
    fn coaching_rechecks_recent_partial_answers_as_the_speaker_pauses(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, _, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.prefs.listen = true;
                v.prefs.automatic = true;
                v.prefs.analysis = true;
                let send = |v: &mut super::Desktop| {
                    let (_, first, cursor, more) = super::batch(&v.transcript, &v.turns, &v.topics.memory);
                    super::Sent {
                        mode: "memory", tag: Default::default(), rows: v.turns.clone(),
                        snapshot: v.transcript.clone(), goal: String::new(),
                        before: v.topics.topics.clone(), active: v.include_waiting(), first, cursor, more,
                    }
                };
                v.captions("[00:01] Ja · Who owns this and when?\n[00:05] Ada · I do.".into(), cx);
                let first = send(v);
                v.meter = json!({"preview":"Ada · I can ship"});
                v.session.hint_run = Some(Default::default());
                assert_eq!(v.coaching(&first)["remote_caption"], true);
                let partial = |turn, quote: &str, text: &str| json!({
                    "phase":"discussion", "hints":[], "hint_skip":"mid_answer",
                    "changes":[{"title":"Rollout","kind":"question","question_text":"Who and when?",
                        "question_turn_ids":[1],"intent":"rollout","state":"partial","known":"Ada owns it.",
                        "gaps":["Date"], "turn_id":turn,"quote":quote,
                        "opportunity":{"intent":"ship-date","kind":"clarify","text":text}}]
                }).to_string();

                // The next turn arrived while the first analysis was still in flight.
                v.captions(format!("{}\n[00:07] Ada · I can ship next week.",v.transcript),cx);
                let run = v.session.hint_run.take();
                v.complete_memory(first, partial(2,"I do.","What is the ship date?"),run,cx);
                assert!(v.session.review_follow_ups);
                assert!(!v.follow_up_ready());
                let second = send(v);
                assert_eq!(second.active[0].1, "What is the ship date?");
                assert_eq!(second.first, 2);
                // A board-only refresh can refine the queued question.
                v.complete_memory(second,partial(3,"next week","Which day next week?"),None,cx);
                assert_eq!(super::opportunities::history(&v.topics).len(),1);
                v.meter = json!({"ms":12000,"preview":"","interrupted":true});
                assert!(v.follow_up_ready());
                v.meter["interrupted"] = json!(false);
                assert!(v.follow_up_ready());
                let guidance = v.guidance(String::new(),false,cx).unwrap();
                assert_eq!(guidance["review_follow_ups"],true);
                assert_eq!(guidance["opportunities"][0]["question_intent"],"rollout");
                let pause = send(v);
                assert_eq!(pause.active[0].1,"Which day next week?");
                assert_eq!(v.coaching(&pause)["recent_gaps"][0]["gaps"],json!(["Date"]));
                assert_eq!(v.coaching(&pause)["remote_caption"],false);
                let run = v.session.hint_run.take();
                v.complete_memory(pause, json!({"phase":"discussion","changes":[],"hints":[],
                    "hint_skip":"quiet"}).to_string(),run,cx);
                assert!(!v.follow_up_ready());
                assert!(v.hints.iter().all(|h|h.hidden));
                assert_eq!(super::opportunities::pending(&v.topics).count(),1);

                let next=send(v);
                v.complete_memory(next,json!({"phase":"discussion","changes":[],
                    "hints":[{"topic":"item-1","intent":"ship-date","kind":"clarify","text":"Which day can you ship?"}]
                }).to_string(),Some(Default::default()),cx);
                assert_eq!(v.hints.len(),1);
                assert!(!v.hints[0].hidden);
                assert_eq!(v.hints[0].text,"Which day can you ship?");
                let history=super::opportunities::history(&v.topics);
                assert_eq!(history.len(),1);
                assert_eq!(history[0]["at"],12000);
                assert!(history[0]["previous"].is_null());
                assert_eq!(history[0]["source"]["turn_id"],3);
                v.topics.memory["history"][0]["state"]=json!("unaddressed");
                v.hints[0].hidden=true;
                let revision=send(v);
                v.complete_memory(revision,json!({"phase":"discussion","changes":[],
                    "hints":[{"topic":"item-1","intent":"ship-date","kind":"revisit","text":"Can we confirm the day before we finish?"}]
                }).to_string(),Some(Default::default()),cx);
                assert_eq!(v.topics.memory["history"][1]["question_intent"],"rollout");
                v.topics.memory["history"][1]["state"]=json!("unaddressed");
                assert_eq!(super::opportunities::pending(&v.topics).count(),1);
                v.topics.topics[0].questions[0].state=store::AnswerState::Answered;
                assert_eq!(super::opportunities::pending(&v.topics).count(),0);
            })
        });
    }

    #[tokio::test]
    #[ignore = "Streams a synthetic meeting and questions using a personal Claude or Gemini profile"]
    async fn provider_stream_replay() {
        use crate::notes::{Account, Extra, GeminiCache, ask};
        use std::{sync::Mutex, time::Instant};
        let model = std::env::var("MINUTA_STREAM_MODEL").unwrap();
        assert!(matches!(
            crate::notes::provider(&model),
            "claude" | "gemini"
        ));
        let scratch = tempfile::tempdir().unwrap();
        let account = Account {
            root: scratch.path(),
            profile: "personal",
        };
        let cache = GeminiCache::default();
        let mut state = store::MeetingTopics::default();
        let mut text = String::new();
        let mut cached = 0;
        let mut hints = 0;
        let mut streamed = false;
        let lines = [
            "[00:02] Ada · The release is on Friday. Can you propose a rollback threshold?",
            "[00:19] Ja · I will roll back at 12 percent errors.",
            "[00:30] Ada · The deployment window starts at 14:30. Can you tell me who will monitor it?",
        ];
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                text.push('\n');
            }
            text.push_str(line);
            let rows = TranscriptTurn::legacy(&text);
            let extra = Extra {
                first_new: i,
                topics: state.topics.clone(),
                turns: super::turns(&text, &rows, 0),
                gemini_cache: Some(cache.clone()),
                hint_preferences: Some(super::prompt("hint_prompt").into()),
                guidance: json!({"live_hints":true,"direct":i!=1,"current":[]}),
                ..Default::default()
            };
            let deltas = Mutex::new(Vec::new());
            let start = Instant::now();
            let reply = ask(
                &account,
                &model,
                "memory",
                super::prompt("summary_prompt"),
                "",
                &text,
                "",
                &extra,
                |s| deltas.lock().unwrap().push((start.elapsed(), s.to_owned())),
            )
            .await
            .unwrap();
            let parts = deltas.into_inner().unwrap();
            streamed |= parts.len() > 1;
            let raw = reply.text.unwrap();
            let charge = reply.charge;
            println!(
                "{model} board {i}: chunks={} first={:?} total={:?} input={} cached={} output={}",
                parts.len(),
                parts[0].0,
                start.elapsed(),
                charge.input,
                charge.cached,
                charge.output
            );
            assert_eq!(
                parts.into_iter().map(|(_, s)| s).collect::<String>().trim(),
                raw
            );
            assert!(charge.output > 0 && charge.input > 0 && charge.cached <= charge.input);
            cached += charge.cached;
            let update = merge_memory(
                &mut state,
                &text,
                &rows,
                &raw,
                i..i + 1,
                super::MemoryContext {
                    live: None,
                    active: &[],
                    before: &extra.topics,
                    notes: Some(""),
                },
            )
            .unwrap();
            hints += update.hints.len();
            if i == 0 && model.starts_with("gemini-") {
                assert!(!state.topics.is_empty(), "First topic was rejected: {raw}");
            }
        }
        println!(
            "{model} topics={} hints={} cached={cached}",
            state.topics.len(),
            hints
        );
        // Exercise reuse as the live transcript grows past the question window.
        let history = (0..800)
            .map(|id| {
                format!(
                    "[{:02}:{:02}] Ada · Build {id} completed its routine compatibility checks.\n",
                    id / 60,
                    id % 60
                )
            })
            .collect::<String>();
        let mut transcript = format!("{history}{text}");
        let mut question_hits = 0;
        let mut question_extra = Extra::default();
        for (question, fact) in [
            ("What is the rollback threshold?", "12"),
            (
                "When does the deployment window start? Use 24-hour time.",
                "14:30",
            ),
        ] {
            let chunks = Mutex::new(Vec::new());
            let window = crate::notes::question_window(&model, transcript.len());
            let start = transcript.ceil_char_boundary(transcript.len().saturating_sub(window));
            let reply = ask(
                &account,
                &model,
                "ask",
                "",
                "",
                &transcript[start..],
                question,
                &question_extra,
                |s| chunks.lock().unwrap().push(s.to_owned()),
            )
            .await
            .unwrap();
            let answer = reply.text.unwrap();
            let chunks = chunks.into_inner().unwrap();
            println!(
                "{model} ask chunks={} input={} cached={} output={}",
                chunks.len(),
                reply.charge.input,
                reply.charge.cached,
                reply.charge.output
            );
            assert_eq!(chunks.concat().trim(), answer);
            assert!(answer.contains(fact), "{answer}");
            question_hits += reply.charge.cached;
            question_extra
                .thread
                .push(json!({"question":question,"answer":answer}));
            transcript.push_str("\n[00:36] Ja · I will monitor the deployment.");
        }
        assert!(streamed && !state.topics.is_empty() && hints > 0);
        if model.starts_with("claude-") {
            assert!(cached > 0 && question_hits > 0);
        }
    }

    async fn replay_monologue(
        dir: &std::path::Path,
        count: usize,
        boundaries: &[usize],
    ) -> (
        store::MeetingTopics,
        Vec<TranscriptTurn>,
        crate::quality::AudioChecks,
    ) {
        replay_live(dir, dir.parent().unwrap(), count, boundaries, |_, _| {}).await
    }

    async fn replay_live(
        dir: &std::path::Path,
        root: &std::path::Path,
        count: usize,
        boundaries: &[usize],
        mut verify: impl FnMut(&crate::quality::AudioChecks, &[TranscriptTurn]),
    ) -> (
        store::MeetingTopics,
        Vec<TranscriptTurn>,
        crate::quality::AudioChecks,
    ) {
        use crate::notes::{Account, Extra, ask};
        let text = std::fs::read_to_string(dir.join("transcript.txt")).unwrap();
        let mut rows = store::load_turns(dir, &text).unwrap();
        assert_eq!(rows.len(), count);
        for row in &mut rows {
            row.correction = None;
            row.memory_edits.clear();
            row.display_text = row.raw_text.clone();
        }
        let account = Account {
            root,
            profile: "personal",
        };
        std::fs::create_dir_all("_scratch").unwrap();
        let scratch = tempfile::tempdir_in("_scratch").unwrap();
        let session = crate::notes::Session::default();
        let mut state = store::MeetingTopics::default();
        let mut start = 0;
        let mut checks = crate::quality::AudioChecks::new();
        for end in boundaries.iter().copied().chain([rows.len()]) {
            let turns = super::turns(&text, &rows[..end], 0);
            let extra = Extra {
                first_new: start,
                topics: state.topics.clone(),
                turns: turns.clone(),
                live: Some((session.clone(), scratch.path().into(), turns)),
                hint_preferences: Some(super::prompt("hint_prompt").into()),
                guidance: json!({"live_hints":true,"current":[]}),
                ..Default::default()
            };
            let reply = ask(
                &account,
                "gpt-6.1-terra",
                "memory",
                super::prompt("summary_prompt"),
                "",
                "",
                "",
                &extra,
                |_| {},
            )
            .await
            .unwrap();
            let raw = reply.text.unwrap();
            let update = merge_memory(
                &mut state,
                &text,
                &rows,
                &raw,
                start..end,
                super::MemoryContext {
                    live: None,
                    active: &[],
                    before: &extra.topics,
                    notes: Some(""),
                },
            )
            .unwrap();
            println!(
                "through {end}, plan={}, corrections={}, audio checks={:?}",
                reply.plan,
                update.corrections.len(),
                update.audio_checks.keys()
            );
            crate::quality::merge_audio_checks(&mut checks, update.audio_checks);
            for row in update.corrections {
                let i = rows.iter().position(|r| r.turn_id == row.turn_id).unwrap();
                println!("{}: {} => {}", row.turn_id, row.raw_text, row.visible());
                rows[i] = row;
            }
            verify(&checks, &rows[..end]);
            start = end;
        }
        (state, rows, checks)
    }

    async fn replay_repairs(
        dir: &std::path::Path,
        rows: &[TranscriptTurn],
        checks: &crate::quality::AudioChecks,
    ) -> (String, Vec<TranscriptTurn>) {
        let text = std::fs::read_to_string(dir.join("transcript.txt")).unwrap();
        let meeting = store::read(dir).unwrap();
        let mut archive =
            crate::quality::Archive::load(dir, &text, meeting.duration, &meeting.language).unwrap();
        archive.correct_words(rows);
        let settings = serde_json::from_value(json!({
            "model":"gpt-live-transcribe","account":"personal","languages":["pl","en"],
            "context":"","keywords":[],"delay":"low"
        }))
        .unwrap();
        let mut billed = 0;
        archive
            .repair(
                dir,
                settings,
                Some(checks),
                None,
                |_, _| {},
                |ms| {
                    billed += ms;
                    Ok(())
                },
            )
            .await
            .unwrap();
        println!("audio_ms {billed}");
        archive.replay_document()
    }

    #[tokio::test]
    #[ignore = "Checks actual disputed clips with paid transcription, starting from the archived text edits"]
    async fn ceremonies_clips() {
        let dir = std::path::PathBuf::from(std::env::var_os("MINUTA_CEREMONIES_DIR").unwrap());
        let text = std::fs::read_to_string(dir.join("transcript.txt")).unwrap();
        let rows = store::load_turns(&dir, &text).unwrap();
        let mut checks = crate::quality::AudioChecks::new();
        crate::quality::check_shortened_references(&mut checks, &rows);
        assert!(checks.contains_key(&6) && checks.contains_key(&40));
        let (_, _, fixed) = recheck_repairs(&dir, store::topics(&dir).unwrap(), rows, checks).await;
        for id in [6, 40, 59, 60] {
            println!("turn {id}: {}", fixed[id - 1].visible());
        }
        let name = fixed[5].visible().to_lowercase();
        assert!(
            name.split(|c: char| !c.is_alphabetic())
                .any(|name| name == "asterius")
        );
        assert!(!name.contains("mean one"));
        assert!(
            fixed[39]
                .visible()
                .to_lowercase()
                .contains("numerous riots")
        );
        assert!(!fixed[58].visible().ends_with(" who"));
        assert!(!fixed[59].visible().ends_with('?'));
    }

    async fn repaired_monologue(
        dir: &std::path::Path,
        count: usize,
        boundaries: &[usize],
    ) -> (store::MeetingTopics, String, Vec<TranscriptTurn>) {
        let (board, prior, checks) = replay_monologue(dir, count, boundaries).await;
        recheck_repairs(dir, board, prior, checks).await
    }

    async fn recheck_repairs(
        dir: &std::path::Path,
        board: store::MeetingTopics,
        prior: Vec<TranscriptTurn>,
        checks: crate::quality::AudioChecks,
    ) -> (store::MeetingTopics, String, Vec<TranscriptTurn>) {
        let (text, rows) = replay_repairs(dir, &prior, &checks).await;
        replay_batches(dir.parent().unwrap(), board, &prior, text, rows).await
    }

    async fn replay_batches(
        root: &std::path::Path,
        mut board: store::MeetingTopics,
        prior: &[TranscriptTurn],
        mut text: String,
        mut rows: Vec<TranscriptTurn>,
    ) -> (store::MeetingTopics, String, Vec<TranscriptTurn>) {
        let account = crate::notes::Account {
            root,
            profile: "personal",
        };
        let mut queue = rows
            .iter()
            .filter(|r| {
                prior
                    .iter()
                    .any(|old| r.turn_id == old.turn_id && r.visible() != old.visible())
                    && r.automatically_repaired()
            })
            .map(|r| r.turn_id)
            .collect::<std::collections::VecDeque<_>>();
        let lines = text.lines().map(str::to_owned).collect::<Vec<_>>();
        while !queue.is_empty() {
            let ids = super::repair_batch(&mut queue, &rows, &lines);
            if ids.is_empty() {
                break;
            }
            let i = rows.iter().position(|r| r.turn_id == ids[0]).unwrap();
            let end = rows
                .iter()
                .position(|r| r.turn_id == *ids.last().unwrap())
                .unwrap()
                + 1;
            let mut guidance = json!({"hint_mode":"off","live_hints":false});
            super::repair_guidance(&mut guidance, &ids, i, &text, &rows, &board.topics);
            let extra = crate::notes::Extra {
                first_new: i,
                topics: board.topics.clone(),
                guidance,
                turns: super::turns(&text, &rows[..end], i.saturating_sub(12)),
                ..Default::default()
            };
            let raw = crate::notes::ask(
                &account,
                "gpt-6.1-terra",
                "memory",
                super::prompt("summary_prompt"),
                "",
                "",
                "",
                &extra,
                |_| {},
            )
            .await
            .unwrap()
            .text
            .unwrap();
            println!("batch {ids:?} {raw}");
            let update = super::merge_targeted(
                &mut board,
                &text,
                &rows,
                &raw,
                i..end,
                super::MemoryContext {
                    live: None,
                    active: &[],
                    before: &extra.topics,
                    notes: Some(""),
                },
                &ids,
            )
            .unwrap();
            for change in update.corrections {
                if let Some(index) = rows.iter().position(|r| r.turn_id == change.turn_id) {
                    let mut lines = text.lines().map(str::to_owned).collect::<Vec<_>>();
                    let (prefix, _) = lines[index].split_once(" · ").unwrap();
                    lines[index] = format!("{prefix} · {}", change.visible());
                    text = lines.join("\n");
                    rows[index] = change;
                }
            }
        }
        (board, text, rows)
    }

    #[tokio::test]
    #[ignore = "Replays a Polish review with personal OpenAI analysis, paid clip checks and final notes"]
    async fn polish_live_review() {
        use crate::quality::{Archive, Background, ProofUsage};
        use std::{
            path::PathBuf,
            sync::{
                Arc,
                atomic::{AtomicU64, Ordering},
            },
            time::Instant,
        };
        let dir = PathBuf::from(std::env::var_os("MINUTA_REVIEW_DIR").unwrap());
        let root = PathBuf::from(std::env::var_os("MINUTA_PROFILE_ROOT").unwrap());
        let boundaries = std::fs::read_to_string(dir.join("app.log"))
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .map(|v| v["event"].clone())
            .filter(|v| v["kind"] == "analysis_started")
            .filter_map(|v| v["turns"].as_u64().map(|n| n as usize))
            .take_while(|n| *n < 88)
            .collect::<Vec<_>>();
        assert_eq!(boundaries.len(), 61);
        let mut archive = Archive::replay_before_repairs(&dir);
        let settings:crate::live::Settings=serde_json::from_value(json!({"model":"gpt-live-transcribe","account":"personal","languages":["pl","en"],"context":"","keywords":[],"delay":"low"})).unwrap();
        let mut background = Background::default();
        let sent = Arc::new(AtomicU64::default());
        let (board, prior, mut checks) =
            replay_live(&dir, &root, 88, &boundaries, |checks, rows| {
                if rows.len() == 88 {
                    return;
                }
                let now = rows.last().unwrap().span.unwrap().end;
                let lines = rows
                    .iter()
                    .map(|r| format!("[00:00] Speaker 1 (?) · {}", r.visible()))
                    .collect::<Vec<_>>();
                while let Some(row) = background.candidate(checks, rows, &lines, now, 0) {
                    let billed = sent.clone();
                    background.start(
                        &tokio::runtime::Handle::current(),
                        row,
                        dir.join("audio.flac"),
                        0,
                        settings.clone(),
                        move |ms| {
                            billed.fetch_add(ms, Ordering::Relaxed);
                            Ok(())
                        },
                    );
                }
            })
            .await;
        archive.correct_words(&prior);
        let before = archive.clone();
        let start = Instant::now();
        background.finish(&mut checks).await.unwrap();
        let mut billed = sent.load(Ordering::Relaxed);
        println!("background_ms {billed}");
        archive
            .repair(
                &dir,
                settings.clone(),
                Some(&checks),
                None,
                |_, _| {},
                |ms| {
                    billed += ms;
                    Ok(())
                },
            )
            .await
            .unwrap();
        archive
            .proofread(
                (&before, &checks),
                &dir,
                &root,
                &settings,
                "gpt-6.1-terra",
                |u| {
                    if let ProofUsage::Audio(ms) = u {
                        billed += ms
                    }
                    Ok(())
                },
            )
            .await
            .unwrap();
        let (text, rows) = archive.replay_document();
        println!(
            "repair_elapsed {:?} total_audio_ms {billed}",
            start.elapsed()
        );
        let (board, text, rows) = replay_batches(&root, board, &prior, text, rows).await;
        println!("full before note {:?}", start.elapsed());
        for id in [2, 7, 14, 29, 38, 50, 51, 53, 57] {
            println!("{} {}", id, rows[id - 1].visible());
        }
        let extra = crate::notes::Extra {
            topics: board.topics.clone(),
            ..Default::default()
        };
        let note = crate::notes::ask(
            &crate::notes::Account {
                root: &root,
                profile: "personal",
            },
            "gpt-6.3-astra",
            "final",
            super::prompt("final_prompt"),
            "",
            &text,
            "",
            &extra,
            |_| {},
        )
        .await
        .unwrap()
        .text
        .unwrap();
        println!(
            "full elapsed {:?} final bytes {}",
            start.elapsed(),
            note.len()
        );
        let line = |i: usize| rows[i - 1].visible().to_lowercase();
        assert!(line(2).contains("bardzo luksusowy"));
        assert!(line(14).contains("1911") && line(14).contains("na każdym modelu"));
        assert!(line(29).contains("została") && line(29).contains("brytyjskie przedsiębiorstwo"));
        assert!(!line(38).ends_with('?'));
        assert!(
            line(50).trim_end_matches(['.', ',']).ends_with("jest") && line(51).contains("wielka")
        );
        assert!(line(57).contains("cullinan") && line(57).contains("na zwykłym"));
        assert!(line(53).contains("621"));
        assert!(note.contains("Cullinan") && note.contains("621"));
        for t in board.topics {
            for h in t.related.iter().filter(|h| h.turn_id == 2) {
                println!("first fact {:?} {} [{}]", h.kind, h.text, h.quote);
                assert_eq!(h.kind, store::Kind::Observation);
                assert!(!h.quote.trim().is_empty() && line(2).contains(&h.quote.to_lowercase()));
                assert!(!h.text.trim().is_empty());
            }
        }
    }

    #[tokio::test]
    #[ignore = "Replays the December 28 talk with personal OpenAI analysis and paid clip repair"]
    async fn ceremonies_replay() {
        let dir = std::path::PathBuf::from(std::env::var_os("MINUTA_CEREMONIES_DIR").unwrap());
        // Match the live request boundaries of the saved session, including
        // the final turn that arrived during Stop.
        let boundaries = std::fs::read_to_string(dir.join("app.log"))
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|v| v["event"]["kind"] == "analysis_started")
            .filter_map(|v| v["event"]["turns"].as_u64().map(|n| n as usize))
            .filter(|n| *n > 0 && *n < 62)
            .collect::<std::collections::BTreeSet<_>>();
        assert!(!boundaries.is_empty());
        let (board, text, rows) =
            repaired_monologue(&dir, 62, &boundaries.into_iter().collect::<Vec<_>>()).await;
        let line = |id: usize| rows[id - 1].visible().to_lowercase();
        for id in [6, 12, 18, 40, 59, 60] {
            println!("turn {id}: {}", line(id));
        }
        for topic in &board.topics {
            println!("topic {} {:?}", topic.title, topic.fields.get("summary"));
        }
        assert!(
            line(6)
                .split(|c: char| !c.is_alphabetic())
                .any(|name| name == "asterius")
        );
        assert!(line(6).contains("amasea") || line(6).contains("amaseia"));
        assert!(line(12).contains("they were"));
        assert!(line(40).contains("numerous riots"));
        assert_eq!(
            format!("{} {}", line(59), line(60))
                .split_whitespace()
                .filter(|w| *w == "who")
                .count(),
            1
        );
        assert!(!line(60).ends_with('?'));
        assert!(!board.topics.is_empty());
        for topic in &board.topics {
            assert!(!topic.title.to_lowercase().contains("tinsel"));
            assert!(
                !topic
                    .related
                    .iter()
                    .any(|h| h.text.to_lowercase().contains("nika"))
            );
            assert!(
                !topic
                    .fields
                    .get("summary")
                    .is_some_and(|s| s.to_string().to_lowercase().contains("nika"))
            );
        }
        let extra = crate::notes::Extra {
            topics: board.topics,
            ..Default::default()
        };
        let account = crate::notes::Account {
            root: dir.parent().unwrap(),
            profile: "personal",
        };
        let note = crate::notes::ask(
            &account,
            "gpt-6.3-astra",
            "final",
            super::prompt("final_prompt"),
            "",
            &text,
            "",
            &extra,
            |_| {},
        )
        .await
        .unwrap()
        .text
        .unwrap();
        assert!(!note.to_lowercase().contains("nika"));
        let report = crate::costs::Report::load(&dir).unwrap();
        let old = std::fs::read_to_string(dir.join("Minuta.md")).unwrap();
        let markdown = report.update_markdown(&old, &report).unwrap();
        assert!(markdown.contains("API equivalent — "));
        assert!(markdown.contains("API charges — "));
        println!(
            "{}",
            markdown
                .split("## TL;DR")
                .next()
                .unwrap()
                .lines()
                .take(12)
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    #[tokio::test]
    #[ignore = "Replays the December 28 battery test with personal OpenAI analysis and paid clip repair"]
    async fn battery_replay() {
        let dir = std::path::PathBuf::from(std::env::var_os("MINUTA_BATTERY_DIR").unwrap());
        let (board, text, rows) = repaired_monologue(
            &dir,
            146,
            &[
                12, 24, 29, 32, 35, 47, 59, 65, 77, 82, 90, 99, 106, 115, 124, 134, 139,
            ],
        )
        .await;
        let account = crate::notes::Account {
            root: dir.parent().unwrap(),
            profile: "personal",
        };
        let line = |id: u64| {
            rows.iter()
                .find(|r| r.turn_id == id)
                .unwrap()
                .visible()
                .to_lowercase()
        };
        // A later correction can replace an earlier card. Its original
        // evidence stays in the timeline under the same topic.
        let ids = board
            .topics
            .iter()
            .filter_map(|t| t.fields.get("timeline")?.as_array())
            .flatten()
            .filter_map(|s| s["turn_id"].as_u64())
            .collect::<Vec<_>>();
        for topic in &board.topics {
            println!(
                "{} {:?} {:?}",
                topic.title,
                topic.fields.get("summary"),
                topic.related.iter().map(|h| h.turn_id).collect::<Vec<_>>()
            );
        }
        assert!(ids.iter().any(|id| (100..=112).contains(id)));
        assert!(ids.iter().any(|id| (119..=126).contains(id)));
        assert!(ids.iter().any(|id| (136..=139).contains(id)));
        let board_text = board
            .topics
            .iter()
            .flat_map(|t| {
                t.fields
                    .get("summary")
                    .and_then(|v| v.as_str())
                    .into_iter()
                    .chain(t.fields.get("known").and_then(|v| v.as_str()))
                    .chain(t.questions.iter().map(|q| q.known.as_str()))
                    .chain(t.related.iter().map(|h| h.text.as_str()))
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert!(board_text.contains("9215") && board_text.contains("9205"));
        assert!(board_text.to_lowercase().contains("standby"));
        assert!(
            !board_text.contains("1.15") && !board_text.contains("AAA"),
            "{board_text}"
        );
        // Exercise the archived overlap even if this replay proposes a different span.
        let original = store::load_turns(
            &dir,
            &std::fs::read_to_string(dir.join("transcript.txt")).unwrap(),
        )
        .unwrap();
        let r = original.iter().find(|r| r.turn_id == 115).unwrap();
        let mut raw = r.clone();
        let mut proposal = json!(raw.correction.take().unwrap());
        raw.display_text = raw.raw_text.clone();
        proposal["turn_id"] = json!(raw.turn_id);
        let fixed = conversation::corrections(&json!({"corrections":[proposal]}), &[raw]);
        assert!(fixed[0].visible().starts_with("you need those"));
        assert!(!line(115).contains("need need"));
        assert!(
            line(29).contains("double a") || (line(29).contains("aa") && !line(29).contains("aaa"))
        );
        assert!(line(32).contains("three") || line(32).contains('3'));
        assert!(
            line(35).contains("1.1") && !line(35).contains("1.15")
                || line(35).contains("one point one")
        );
        let extra = crate::notes::Extra {
            topics: board.topics,
            ..Default::default()
        };
        let note = crate::notes::ask(
            &account,
            "gpt-6.3-astra",
            "final",
            super::prompt("final_prompt"),
            "",
            &text,
            "",
            &extra,
            |_| {},
        )
        .await
        .unwrap()
        .text
        .unwrap();
        assert!(!note.contains("1.15") && !note.contains("AAA"));
        assert!(note.contains("9215") && note.contains("9205"));
    }

    #[tokio::test]
    #[ignore = "Checks clear quantity and size statements with personal OpenAI analysis"]
    async fn clear_measurements_replay() {
        let dir = std::path::PathBuf::from(std::env::var_os("MINUTA_BATTERY_DIR").unwrap());
        let text = "[00:01] Ada · I checked the labels against our inventory. We have two AA batteries and four AAA batteries.\n[00:05] Ben · Confirmed. The two double A cells and four triple A cells are all 1.5 volts.";
        let rows = TranscriptTurn::legacy(text);
        let extra = crate::notes::Extra {
            turns: super::turns(text, &rows, 0),
            guidance: json!({"live_hints":false,"hint_mode":"off"}),
            ..Default::default()
        };
        let account = crate::notes::Account {
            root: dir.parent().unwrap(),
            profile: "personal",
        };
        let raw = crate::notes::ask(
            &account,
            "gpt-6.1-terra",
            "memory",
            super::prompt("summary_prompt"),
            "",
            text,
            "",
            &extra,
            |_| {},
        )
        .await
        .unwrap()
        .text
        .unwrap();
        let update = merge_memory(
            &mut store::MeetingTopics::default(),
            text,
            &rows,
            &raw,
            0..2,
            super::MemoryContext {
                live: None,
                active: &[],
                before: &[],
                notes: Some(""),
            },
        )
        .unwrap();
        assert!(update.audio_checks.is_empty(), "{raw}");
    }

    #[tokio::test]
    #[ignore = "Replays the December 27 monologue with the personal OpenAI profile"]
    async fn monologue_replay() {
        let dir = std::path::PathBuf::from(std::env::var_os("MINUTA_MONOLOGUE_DIR").unwrap());
        // Separate the question and answer. Batch the rest for a shorter replay.
        let (state, rows, _) = replay_monologue(
            &dir,
            125,
            &[
                5, 6, 7, 17, 26, 34, 43, 48, 57, 65, 75, 85, 95, 105, 115, 121,
            ],
        )
        .await;
        let question = state
            .topics
            .iter()
            .flat_map(|t| &t.questions)
            .find(|q| q.sources.iter().any(|s| s["turn_id"] == 6))
            .unwrap();
        assert!(!question.pending());
        assert_eq!(question.answer.as_ref().unwrap()["turn_id"], 7);
        for (id, expected) in [
            (5, "jeden do jednego"),
            (31, "pikantny"),
            (45, "zapach"),
            (120, "masę"),
        ] {
            let row = rows.iter().find(|r| r.turn_id == id).unwrap();
            assert!(
                row.visible().to_lowercase().contains(expected)
                    && row.correction.as_ref().is_some_and(|c| !c.vocabulary),
                "turn {id}"
            );
        }
        assert!(
            rows.iter()
                .find(|r| r.turn_id == 59)
                .unwrap()
                .visible()
                .contains("flavor enhancer")
        );
    }

    #[tokio::test]
    #[ignore = "Runs a synthetic three-step energy discussion with the personal OpenAI profile"]
    async fn spoken_question_replay() {
        use crate::notes::{Account, Extra, ask};
        let scratch = tempfile::tempdir().unwrap();
        let account = Account {
            root: scratch.path(),
            profile: "personal",
        };
        let session = crate::notes::Session::default();
        let text = "[03:15] Ada · Dłuższy pociąg generuje większy opór.\n[03:21] Ja · Ile więcej energii zużywa pociąg\n[03:26] Ja · przyspieszając ze 160 do 220 kilometrów na godzinę?\n[03:43] Ada · Składy mają zwykle około 200 metrów długości.\n[04:10] Ada · Wracając do pytania o energię, przyspieszenie ze 160 do 220 km/h wymagało w naszym pomiarze dodatkowych 51 kWh.";
        let mut state = store::MeetingTopics::default();
        for range in [0..3, 3..4, 4..5] {
            let part = text.lines().take(range.end).collect::<Vec<_>>().join("\n");
            let rows = TranscriptTurn::legacy(&part);
            let turns = super::turns(&part, &rows, 0);
            let extra = Extra {
                first_new: range.start,
                topics: state.topics.clone(),
                turns: turns.clone(),
                live: Some((session.clone(), scratch.path().into(), turns)),
                hint_preferences: Some(super::prompt("hint_prompt").into()),
                guidance: json!({"live_hints":true,"current":[]}),
                ..Default::default()
            };
            let reply = ask(
                &account,
                "gpt-6.1-terra",
                "memory",
                super::prompt("summary_prompt"),
                "",
                &part,
                "",
                &extra,
                |_| {},
            )
            .await
            .unwrap();
            let raw = reply.text.unwrap();
            println!("energy update {} {raw}", range.end);
            merge_memory(
                &mut state,
                &part,
                &rows,
                &raw,
                range.clone(),
                super::MemoryContext {
                    live: None,
                    active: &[],
                    before: &extra.topics,
                    notes: Some(""),
                },
            )
            .unwrap();
            let questions = state
                .topics
                .iter()
                .flat_map(|t| t.questions.iter())
                .collect::<Vec<_>>();
            assert_eq!(questions.len(), 1);
            let q = questions[0];
            assert_eq!(
                q.sources
                    .iter()
                    .map(|s| s["turn_id"].as_u64().unwrap())
                    .collect::<Vec<_>>(),
                [2, 3]
            );
            assert_eq!(q.pending(), range.end < 5);
            if range.end == 5 {
                assert_eq!(q.answer.as_ref().unwrap()["turn_id"], 5);
            }
        }
    }

    #[tokio::test]
    #[ignore = "Runs two synthetic live updates with the personal OpenAI profile"]
    async fn shared_analysis_language_switch() {
        use crate::notes::{Account, Extra, ask};
        let scratch = tempfile::tempdir().unwrap();
        let account = Account {
            root: scratch.path(),
            profile: "personal",
        };
        let mut state = store::MeetingTopics::default();
        let session = crate::notes::Session::default();
        let mut text = String::new();
        let mut live = vec![];
        for (i,line) in ["[00:02] Ada · The API release is on Friday. We still need a rollback threshold. Can you propose one?",
            "[00:20] Adam · Przejdźmy do osobnego tematu. Koszt biura wzrósł o 40 procent. Czy możesz poprosić o rozbicie faktury?"].iter().enumerate(){
            if i>0{text.push('\n');}
            text.push_str(line);
            let rows=TranscriptTurn::legacy(&text);
            let turns=super::turns(&text,&rows,0);
            let extra=Extra{
                first_new:i,topics:state.topics.clone(),turns:turns.clone(),
                live:Some((session.clone(),scratch.path().into(),turns)),
                hint_preferences:Some(super::prompt("hint_prompt").into()),
                guidance:json!({"live_hints":true,"direct":true,"current":[]}),
                ..Default::default()
            };
            let reply=ask(&account,"gpt-6.1-terra","memory",super::prompt("summary_prompt"),"",&text,"",&extra,|_|{}).await.unwrap();
            let raw=reply.text.unwrap();
            println!("batch {i}: {raw}");
            let update=merge_memory(&mut state,&text,&rows,&raw,i..i+1,super::MemoryContext{live:None,active:&[],before:&extra.topics,notes:Some("")}).unwrap();
            assert!(update.corrections.is_empty());
            let mut run=super::hints::HintRun{invited:true,..Default::default()};
            run.publish_items(&update.hints,&mut state,&mut live,i as u64*18000);
        }
        assert!(state.topics.len() >= 2);
        assert!(
            state
                .topics
                .iter()
                .any(|t| t.fields["evidence"]["turn_id"] == 2)
        );
        assert!(!live.is_empty());
    }

    #[tokio::test]
    #[ignore = "Sends selected read-only excerpts and multilingual examples to configured personal models"]
    async fn multilingual_model_replay() {
        use crate::notes::{Account, Extra, ask};
        let root = std::path::PathBuf::from(std::env::var_os("MINUTA_FIXTURES").unwrap());
        let scratch = tempfile::tempdir().unwrap();
        let account = Account {
            root: scratch.path(),
            profile: "personal",
        };
        let mut errors = vec![];
        for (case, folder, ids) in [
            ("M1", "20261220151129415", &[58, 59, 60, 61, 65][..]),
            ("M3", "20261220164434187", &[7, 8, 9][..]),
            ("M4", "20261220175201149", &[16, 18, 19][..]),
            ("M4-note", "20261220175201149", &[97, 107][..]),
            (
                "M5-bars",
                "20261220223419863",
                &[5, 6, 7, 8, 9, 10, 11, 12, 13][..],
            ),
            ("M5-labels", "20261220223419863", &[129, 130, 133][..]),
            ("M5-cost", "20261220223419863", &[210, 211, 213][..]),
            ("de", "", &[][..]),
            ("cs", "", &[][..]),
        ] {
            let mut active = vec![];
            let mut intents = Vec::new();
            let (text, mut rows) = if folder.is_empty() {
                let (words, hints) = if case == "de" {
                    (
                        [
                            "Okay, gut.",
                            "Starte einen Countdown.",
                            "Notiere bitte, dass der Test 30 Sekunden dauerte.",
                            "Ich habe die Rechnung an Anna geschickt.",
                        ],
                        ["Schicke die Rechnung an Anna.", "Prüfe den Lautsprecher."],
                    )
                } else {
                    (
                        [
                            "Dobře, tak jo.",
                            "Spusť odpočet.",
                            "Zapiš prosím, že test trval 30 sekund.",
                            "Fakturu jsem poslal Anně.",
                        ],
                        ["Pošli fakturu Anně.", "Otestuj reproduktor."],
                    )
                };
                active.extend(hints.map(str::to_owned));
                let text = words
                    .iter()
                    .enumerate()
                    .map(|(i, w)| format!("[00:0{i}] Ja · {w}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let rows = TranscriptTurn::legacy(&text);
                (text, rows)
            } else {
                let dir = root.join(folder);
                let text = std::fs::read_to_string(dir.join("transcript.txt")).unwrap();
                let rows = store::load_turns(&dir, &text).unwrap();
                let (lines, rows): (Vec<_>, Vec<_>) = text
                    .lines()
                    .zip(rows)
                    .filter(|(_, r)| ids.contains(&r.turn_id))
                    .unzip();
                assert_eq!(rows.len(), ids.len());
                if matches!(case, "M3" | "M4" | "M5-labels" | "M5-cost") {
                    let board = store::topics(&dir).unwrap();
                    for item in board.memory["resolved_hints"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|v| v["turn_id"] == *ids.last().unwrap())
                    {
                        active.push(item["text"].as_str().unwrap().to_owned());
                        intents.push(item["intent"].as_str().unwrap_or_default().to_owned());
                    }
                    assert_eq!(active.len(), if case == "M3" { 2 } else { 1 });
                }
                (lines.join("\n"), rows)
            };
            let first = if matches!(case, "M3" | "M4" | "M5-labels" | "M5-cost") {
                rows.len() - 1
            } else {
                0
            };
            let mut context = serde_json::Value::Null;
            if case == "M1" {
                let row = rows.iter_mut().find(|r| r.turn_id == 60).unwrap();
                let c = row.correction.take().unwrap();
                context = json!({"verified_spelling":{"heard":c.heard,"likely":c.likely}});
                row.display_text = row.raw_text.clone();
            }
            let turns = super::turns(&text, &rows, 0);
            let current = active
                .iter()
                .enumerate()
                .map(|(i, h)| json!({"index":i,"text":h,"intent":intents.get(i).cloned().unwrap_or_default()}))
                .collect::<Vec<_>>();
            let extra = Extra {
                first_new: first,
                context,
                active_hints: current.clone(),
                guidance: json!({"minuta":{"microphone_active":true,"local_turn_count":turns.iter().filter(|t|t["speaker"]=="Ja").count()},"current":current,"recent_evidence":turns.iter().rev().take(3).collect::<Vec<_>>()}),
                turns,
                ..Default::default()
            };
            let hints = active
                .iter()
                .enumerate()
                .map(|(i, s)| (i, s.clone(), intents.get(i).cloned().unwrap_or_default()))
                .collect::<Vec<_>>();
            let mut state = store::MeetingTopics::default();
            let raw = ask(
                &account,
                "gpt-6.1-terra",
                "memory",
                if case=="M1"{"Return the verified spelling repair from context for turn_id 60 in corrections. Include the vocabulary boolean."}else{""},
                "",
                &text,
                "",
                &extra,
                |_| {},
            )
            .await
            .unwrap()
            .text
            .unwrap();
            let super::BoardUpdate {
                addressed: answers,
                corrections: updates,
                ..
            } = merge_memory(
                &mut state,
                &text,
                &rows,
                &raw,
                first..rows.len(),
                super::MemoryContext {
                    live: None,
                    active: &hints,
                    before: &[],
                    notes: Some(""),
                },
            )
            .unwrap();
            let notes = &state.memory["spoken_notes"];
            let noted = notes.as_array().is_some_and(|items| items.len() == 1)
                && notes[0]["text"].as_str().is_some_and(|t| t.contains("30"))
                && notes[0]["turn_id"] == if case == "M4-note" { 107 } else { 3 };
            let action = state
                .topics
                .iter()
                .any(|t| t.fields.get("kind").is_some_and(|k| k == "action"));
            println!(
                "{case} notes={notes}, actions={action}, resolved={:?}, vocabulary={:?}",
                answers.iter().map(|a| a.hint_id).collect::<Vec<_>>(),
                updates
                    .iter()
                    .filter_map(|r| r.correction.as_ref().map(|c| (&c.likely, c.vocabulary)))
                    .collect::<Vec<_>>()
            );
            let ok = match case {
                "M1" => {
                    updates.iter().any(|r| {
                        r.turn_id == 60
                            && r.correction
                                .as_ref()
                                .is_some_and(|c| c.likely == "prompt od hintów" && !c.vocabulary)
                    }) && raw.contains("\"vocabulary\"")
                        && !state.memory["discoveries"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|d| d["value"] == "prompt od hintów")
                }
                "M3" | "M4" | "M5-labels" | "M5-cost" => answers.is_empty(),
                "M5-bars" => state.topics.iter().any(|t| {
                    t.fields["evidence"]["turn_id"] == 8 || t.related.iter().any(|h| h.turn_id == 8)
                }),
                "M4-note" => noted && !action,
                _ => {
                    noted
                        && !action
                        && answers.len() == 1
                        && answers[0].hint_id == 0
                        && answers[0].turn_id == 4
                }
            };
            if !ok {
                errors.push(case);
            }
            if !hints.is_empty() {
                let raw = ask(
                    &account,
                    "gemini-4-helium",
                    "hint",
                    "",
                    "",
                    &text,
                    "",
                    &extra,
                    |_| {},
                )
                .await
                .unwrap()
                .text
                .unwrap();
                println!("{case} hint={raw}");
                let entries = super::hints::records(&raw);
                if entries.is_empty() {
                    errors.push(case);
                }
                if folder.is_empty()
                    && !entries.iter().any(|e| {
                        e["dismiss"] == 0
                            && e["turn_id"] == 4
                            && e["quote"].as_str().is_some_and(|q| {
                                !q.trim().is_empty() && rows[3].visible().contains(q)
                            })
                    })
                {
                    errors.push(case);
                }
                for entry in entries {
                    if let Some(i) = entry["dismiss"].as_u64()
                        && (!folder.is_empty() || i != 0 || entry["turn_id"] != 4)
                    {
                        errors.push(case);
                    }
                }
            }
        }
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[gpui_kit::test]
    fn dismiss_streamed_request_before_retry(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, _, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                let items = [json!({"kind":"suggest","text":"Ready, to ship!","requested":true,"request_turn_id":3})];
                let mut run = super::hints::HintRun { local_turns: vec![3], ..Default::default() };
                run.preview_items(&items, &v.topics, &mut v.hints, 100);
                v.session.hint_run = Some(run);
                v.change_hint(0, false, cx).unwrap();
                let mut run = v.session.hint_run.take().unwrap();
                assert!(run.dismissed_during.contains("ready to ship"));
                assert_eq!(v.topics.memory["handled_requests"]["3"],true);
                assert_eq!(run.publish_items(&items,&mut v.topics,&mut v.hints,200),"filtered");
                assert!(v.hints.iter().all(|h|h.hidden));
            })
        })
    }

    #[gpui_kit::test]
    fn answered_hint_can_retire_independently_of_its_topic(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.set("hint_model", "gemini-4-helium", w, cx);
                v.set("memory_model", "gpt-6.1-terra", w, cx);
                v.recording = true;
                v.begin_session();
                v.captions("[00:05] Ja · Ada signs off.".into(),cx);
                v.topics = serde_json::from_value(json!({"topics":[{"title":"Release","id":"ship","status":"open"}]})).unwrap();
                let h = super::hint_from(&json!({"kind":"ask","text":"Who signs off?","topic":"ship","intent":"approver"})).unwrap();
                v.session.addressed = super::addressed_hints(
                    &json!({"addressed":[{"resolution":"answered","reason":"Direct answer","intent":"approver","index":0,"turn_id":1,"quote":"Ada signs off"}]}),
                    &[(h.hint_id,h.text.clone(),h.intent.clone())],&v.turns,0..1);
                v.hints.push(h);
                v.retire_addressed();
                assert!(v.hints[0].hidden);
                assert!(conversation::open(&v.topics.topics[0]));
                let g = v.guidance(String::new(), true, cx).unwrap();
                assert_eq!(g["minuta"]["microphone_active"],true);
                assert_eq!(g["minuta"]["local_turn_count"],1);
                assert_eq!(g["minuta"]["models"].as_array().unwrap().len(),1);
                assert_eq!(g["minuta"]["models"][0]["effort"], "none");
            })
        });
    }

    #[gpui_kit::test]
    fn listening_batches_only_passive_updates_until_the_deadline(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, _, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.session.mode = Some(crate::desktop::Mode::Device);
                v.topics.memory = json!({"phase":"listening"});
                v.session.listening_due = 8000;
                v.captions("[00:00] Ada · First point".into(), cx);
                assert!(v.batch_listening(2000, false));
                v.topics.memory["phase"] = json!("discussion");
                v.session.remote_batch = true;
                assert!(v.batch_listening(2000, false));
                assert!(!v.batch_listening(8000, false));
                v.topics.memory["phase"] = json!("listening");
                v.captions("[00:00] Ada · Please share your estimate".into(), cx);
                v.meter["remote_speech_end"] = json!(2200);
                v.meter["remote_processed"] = json!(2200);
                assert!(v.batch_listening(6000, false)); // decoder behind
                v.meter["remote_processed"] = json!(4200);
                assert!(!v.batch_listening(6000, false)); // actual silence
                v.meter["remote_processed"] = json!(null);
                assert!(v.batch_listening(4100, false));
                assert!(!v.batch_listening(4200, false));
                v.meter["remote_speech_end"] = json!(null);
                assert!(!v.batch_listening(8000, false));
                assert!(!v.batch_listening(2000, true));
                v.session.hint_requested = true;
                assert!(!v.batch_listening(2000, false));
                v.session.hint_requested = false;
                v.captions(
                    "[00:00] Ada · First point\n[00:02] Ada · Any questions?".into(),
                    cx,
                );
                assert!(!v.batch_listening(2100, false));
                v.session.listening_due = 10000;
                v.captions(
                    "[00:00] Ada · First point\n[00:02] Ada · Any questions?\n[00:04] Ja · Yes"
                        .into(),
                    cx,
                );
                assert_eq!(v.session.listening_due, 0);
                v.session.listening_due = 15000;
                v.session.mode = Some(crate::desktop::Mode::Custom);
                assert!(!v.batch_listening(6000, false));
            })
        });
    }

    #[gpui_kit::test]
    fn delayed_question_still_requests_a_direct_answer(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, _, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.prefs.listen = false;
                v.topics.memory = json!({"phase":"listening"});
                v.meter = json!({"ms":3600,"defer_turn":17});
                v.update_captions(
                    "[00:01] Ada · How soon?".into(),
                    vec![TranscriptTurn::new(17, "How soon?")],
                    cx,
                );
                assert!(!v.session.urgent);
                v.meter["ms"] = json!(v.session.hint_due.unwrap());
                let g = v.guidance(String::new(), false, cx).unwrap();
                assert_eq!(g["hint_mode"], "direct");
                assert!(!v.session.deferred_question);
            })
        });
    }

    #[gpui_kit::test]
    fn selected_topic_is_manual_after_a_microphone_turn(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        let (text, rows) = super::board::tests::sample();
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.prefs.listen = true;
                v.update_captions(
                    text.lines().nth(1).unwrap().into(),
                    vec![rows[1].clone()],
                    cx,
                );
                v.topics = serde_json::from_value(
                    json!({"topics":[{"id":"search","title":"Search","status":"open"}]}),
                )
                .unwrap();
                let auto = v.guidance(String::new(), false, cx).unwrap();
                assert_eq!(auto["hint_mode"], "auto");
                v.session.hint_run = None;
                let mut dialogue = rows[..2].to_vec();
                dialogue[0].span.as_mut().unwrap().end = 3000;
                v.update_captions(
                    text.lines().take(2).collect::<Vec<_>>().join("\n"),
                    dialogue,
                    cx,
                );
                v.session.urgent = false;
                let local = v.guidance(String::new(), false, cx).unwrap();
                assert_eq!(local["local_turn"], true);
                assert_eq!(local["local_speaking"], false);
                v.session.hint_run = None;
                v.click(super::A::Bring(0), w, cx);
                let run = v.session.hint_run.as_ref().unwrap();
                assert!(run.requested && run.invited);
                assert_eq!(run.priority, "search");
                let selected = v.guidance("search".into(), true, cx).unwrap();
                assert_eq!(selected["hint_mode"], "manual");
                assert_eq!(selected["requested"], true);
                assert_eq!(selected["priority"], "search");
            })
        })
    }

    #[gpui_kit::test]
    fn requested_mic_hint_prefers_live_caption(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        let (text, rows) = super::board::tests::sample();
        f.run(cx, |entity, _, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.update_captions(
                    text.lines().nth(1).unwrap().into(),
                    vec![rows[1].clone()],
                    cx,
                );
                let draft = "Ja · The next issue is pricing";
                v.meter = json!({"preview":draft});
                v.session.hint_requested = true;
                v.session.voice_hint = Some("Pricing".into());
                let live = v.guidance(String::new(), true, cx).unwrap();
                assert_eq!(live["voice_request"], "Pricing");
                assert!(v.session.voice_hint.is_none());
                assert_eq!(live["hint_mode"], "manual");
                assert_eq!(live["interim"], draft);
                assert!(live["commentary"].is_null());
                assert_eq!(v.session.commentary_sent, None);

                v.meter["preview"] = json!("");
                v.session.hint_requested = true;
                let completed = v.guidance(String::new(), true, cx).unwrap();
                assert!(completed["voice_request"].is_null());
                assert_eq!(completed["interim"], "");
                assert_eq!(completed["commentary"]["turn_id"], rows[1].turn_id);
            });
        });
    }

    #[gpui_kit::test]
    fn mic_only_hints_refresh_after_each_pause(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        let (text, rows) = super::board::tests::sample();
        let lines = text.lines().collect::<Vec<_>>();
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.prefs.automatic = true;
                v.prefs.listen = true;
                v.begin_session();
                for i in 1..=2 {
                    v.meter = json!({"ms":rows[i].span.unwrap().end + 1000});
                    v.update_captions(lines[1..=i].join("\n"), rows[1..=i].to_vec(), cx);
                    if i == 2 {
                        // The board already processed the speech while hints were settling.
                        v.topics.memory["cursor"] =
                            json!(super::batch(&v.transcript, &v.turns, &json!({})).2);
                        v.last_analysis = v.transcript.clone();
                    }
                    v.meter["ms"] = json!(v.ms() + v.prefs.pace(900));
                    v.automate(std::time::Duration::ZERO, w, cx);
                    assert_eq!(v.session.commentary_sent, Some(rows[i].turn_id));
                    let run = v.session.hint_run.take().unwrap();
                    assert!(run.commentary);
                    assert!(run.local_turns.contains(&rows[i].turn_id));
                    v.streams.remove("memory");
                }
            });
        });
    }

    #[gpui_kit::test]
    fn previews_ride_the_next_commit_without_scheduling_calls(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.prefs.listen = true;
                v.prefs.cadence = "fast".into();
                let preview = "Ada · Which build should we ship?";
                for (ms, text) in [(400, "Ada · Which build"), (1000, preview), (5000, preview)] {
                    v.meter = json!({"ms":ms,"preview":text});
                    v.automate(std::time::Duration::ZERO, w, cx);
                    assert!(v.streams.is_empty());
                }
                v.captions("[00:05] Ada · The release is ready.".into(), cx);
                assert_eq!(v.session.hint_due, Some(v.ms()));
                v.automate(std::time::Duration::ZERO, w, cx);
                assert!(v.streams.contains_key("memory"));
                assert!(
                    v.session
                        .hint_run
                        .as_ref()
                        .unwrap()
                        .echoes
                        .contains(&super::hint_key("Which build should we ship?"))
                );
                v.captions(format!("{}\n[00:06] Ja · Let's check.", v.transcript), cx);
                v.automate(std::time::Duration::ZERO, w, cx);
                assert_eq!(v.session.next_request, 1);
                assert!(v.session.hint_due.is_some());
            })
        });
    }

    #[gpui_kit::test]
    fn overlap_keeps_remote_questions_and_stops_stale_replies(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        let (_, mut rows) = super::board::tests::sample();
        rows[0].raw_text = "Can we ship Friday?".into();
        rows[0].display_text = rows[0].raw_text.clone();
        let text = "[00:00] Ada · Can we ship Friday?";
        f.run(cx, |entity, _, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.update_captions(text.into(), rows[..1].to_vec(), cx);
                v.session.hint_run = Some(super::hints::HintRun::default());
                v.update_captions(
                    format!("{text}\n[00:04] Ja · We need better search filters."),
                    rows[..2].to_vec(),
                    cx,
                );
                assert!(v.session.hint_run.take().unwrap().skip_reply);
                assert!(v.session.hint_due.is_some());
                v.meter["interrupted"] = json!(true);
                assert!(v.guidance(String::new(), false, cx).is_some());
                let run = v.session.hint_run.take().unwrap();
                assert!(!run.commentary);
            })
        })
    }

    #[test]
    fn overlapping_participants_drive_topics_and_hints() {
        let (text, rows) = super::board::tests::sample();
        assert!(super::hint_focus(&rows, "", false).is_none());
        assert!(super::board::overlap(&rows[..3]));
        assert!(super::remote_preview("Ja · check\nAda · This is important"));
        assert!(
            super::turns(&text, &rows, 0)
                .iter()
                .all(|v| v.get("background").is_none())
        );
        let mut state = store::MeetingTopics::default();
        let data = json!({"phase":"discussion","changes":[
          {"kind":"observation","turn_id":4,"text":"Lunch","quote":"lunch"},
          {"kind":"observation","turn_id":3,"text":"Remember filters","quote":"last query"}]});
        merge_memory(
            &mut state,
            &text,
            &rows,
            &data.to_string(),
            0..4,
            super::MemoryContext {
                live: None,
                active: &[],
                before: &[],
                notes: Some(""),
            },
        )
        .unwrap();
        assert_eq!(state.topics.len(), 2);
        let mut live = vec![];
        super::hints::HintRun::default().publish(
            r#"{"kind":"reply","text":"Which menu was approved?"}"#,
            &mut state,
            &mut live,
            26000,
        );
        assert_eq!(live.len(), 1);
    }

    #[gpui_kit::test]
    fn countdown_expires_into_activity_and_recovers(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.prefs.automatic = false;
                v.prefs.auto_notes = true;
                assert_eq!(v.hint_status(cx), super::tr("Manual", "Ręcznie"));
                v.prefs.automatic = true;
                v.prefs.metrics = true;
                v.session.hint_due = Some(15000);
                v.meter = json!({"ms":14999});
                assert_eq!(v.hint_status(cx), "1 s");
                v.meter = json!({"ms":15000});
                assert_eq!(v.hint_status(cx), super::tr("Listening", "Słucham"));
                v.meter["preview"] = json!("Ja · Testing");
                assert_eq!(v.hint_status(cx), super::tr("Speaking", "Mówisz"));
                v.session.failed.push("memory");
                assert_eq!(v.hint_status(cx), super::tr("Failed", "Błąd"));
                v.session.failed.clear();
                v.meter = json!({"ms":16000});
                v.session.hint_due = Some(19999);
                cx.notify();
            });
            w.render_frame(cx);
            use gpui_kit::test::TestWindowExt;
            assert_eq!(w.find("hints-timer").label(), Some("4 s"));
        });
    }

    #[test]
    fn only_a_complete_top_level_hint_list_streams() {
        let prefix = r#"{"phase":"discussion","hints":[{"kind":"reply","text":"Try ] here"}"#;
        assert!(crate::notes::streamed_hints(prefix, 0).is_none());
        assert!(crate::notes::streamed_hints(r#"{"changes":[{"hints":[]"#, 0).is_none());
        let next = format!("{prefix}],\"changes\":[");
        let items = crate::notes::streamed_hints(&next, prefix.len()).unwrap();
        assert_eq!(items[0]["text"], "Try ] here");
        assert!(crate::notes::streamed_hints(&next, next.len()).is_none());
    }

    #[test]
    fn question_history_preserves_more_than_twelve_unprocessed_turns() {
        let text = (0..35)
            .map(|i| format!("[00:{i:02}] Ja · Łódź {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let rows = TranscriptTurn::legacy(&text);
        let turns = super::turns(&text, &rows, super::history_start(&text, 48000));
        assert_eq!(turns.len(), 35);
        assert_eq!(turns[0]["text"], "Łódź 0");
        assert_eq!(super::history_start(&text, 12), 34);
    }
    #[gpui_kit::test]
    fn archived_reviews_do_not_trigger_hints(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, _, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.prefs.listen = true;
                v.captions(
                    "[00:02] Rozmówcy · The library opens on Tuesday.\n[00:04] Ja · Sounds good."
                        .into(),
                    cx,
                );
                v.topics.memory = json!({"phase":"listening","reviews":[{"id":"a"}]});
                assert!(!v.follow_up_ready());
            })
        });
    }

    #[tokio::test]
    #[ignore = "uses the personal OpenAI profile for a synthetic Polish presentation"]
    async fn polish_listening_topics() {
        let text = "[00:01] Rozmówcy · Dziś opowiem o rozbudowie biblioteki miejskiej.\n[00:05] Rozmówcy · Nowa czytelnia pomieści sto osób. Termin otwarcia zależy od odbioru budynku.\n[00:11] Rozmówcy · Drugim punktem prezentacji jest transport książek. Rozważamy dwa warianty dostaw do szkół.";
        let rows = TranscriptTurn::legacy(text);
        let extra = crate::notes::Extra {
            turns: super::turns(text, &rows, 0),
            context: json!({"phase":"listening"}),
            ..Default::default()
        };
        let temp = tempfile::tempdir().unwrap();
        let key = crate::notes::Account {
            root: &temp.path().join("Spotkania"),
            profile: "personal",
        };
        let reply = crate::notes::ask(
            &key,
            "gpt-6.1-terra",
            "memory",
            "",
            "",
            text,
            "",
            &extra,
            |_| {},
        )
        .await
        .map_err(|e| e.message())
        .unwrap();
        let mut topics = store::MeetingTopics::default();
        merge_memory(
            &mut topics,
            text,
            &rows,
            &reply.text.unwrap(),
            0..rows.len(),
            super::MemoryContext {
                live: None,
                active: &[],
                before: &[],
                notes: Some(""),
            },
        )
        .unwrap();
        println!(
            "phase={} topics={}",
            topics.memory["phase"],
            topics.topics.len()
        );
        assert_eq!(topics.memory["phase"], "listening");
        assert!(!topics.topics.is_empty());
        assert!(
            topics
                .topics
                .iter()
                .all(|t| t.fields["evidence"]["turn_id"].is_number())
        );
    }
    #[test]
    fn accepted_wording_stays_marked_even_when_it_matches_evidence() {
        let text = "[00:01] Ja · Same\n[00:02] Ada · Corrected";
        let mut rows = TranscriptTurn::legacy(text);
        rows[0].manual_edit = Some("Same".into());
        rows[1].raw_text = "Original".into();
        rows[1].correction = Some(store::Correction {
            vocabulary: false,
            heard: "Original".into(),
            likely: "Corrected".into(),
            reason: "repair".into(),
            confidence: 1.,
            source: "reinterpret".into(),
        });
        for turn in super::turns(text, &rows, 0) {
            assert_eq!(turn["display_text"], turn["text"]);
        }
    }

    #[test]
    fn muted_rows_keep_ids_but_cannot_supply_analysis_evidence() {
        let text =
            "[00:01] Ja · Test\n[00:02] Ja (muted) · Aside\n[00:03] Ja → Minuta · Add a topic";
        let rows = TranscriptTurn::legacy(text);
        let (batch, _, cursor, _) = super::batch(text, &rows, &json!({}));
        assert_eq!(batch[0]["text"], "Test");
        assert_eq!(batch[1]["text"], "");
        assert_eq!(batch[2]["text"], "");
        assert_eq!(crate::live::meeting_speech(text), "[00:01] Ja · Test\n");
        assert_eq!(
            super::batch(
                &text.replace("Ja (muted)", "Ja"),
                &rows,
                &json!({"cursor":cursor})
            )
            .1,
            1
        );
    }
    #[test]
    fn cursor_reincludes_growing_speech_but_skips_relabels() {
        let old = "[00:01] Ja · Hi\n[00:02] Rozmówcy · Hello.";
        let memory = json!({"cursor":super::batch(old,&TranscriptTurn::legacy(old),&json!({})).2});
        let relabeled = old.replace("Rozmówcy", "Ada");
        assert_eq!(
            super::batch(&relabeled, &TranscriptTurn::legacy(&relabeled), &memory).1,
            2
        );
        for words in [
            "Hello. Actually cancel the launch.",
            "HELLO, actually cancel the launch？",
        ] {
            let current = format!("{}\n[00:04] Ja · Okay", relabeled.replace("Hello.", words));
            let (batch, first, cursor, _) =
                super::batch(&current, &TranscriptTurn::legacy(&current), &memory);
            assert_eq!(first, 1);
            assert_eq!(batch[first]["text"], words);
            assert_eq!(cursor.len(), 3);
        }
    }
    #[gpui_kit::test]
    fn manual_edits_debounce_and_remain_user_owned(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.meter["ms"] = json!(0);
                v.begin_session();
                v.prefs.automatic = false;
                v.prefs.auto_notes = true;
                v.automate(std::time::Duration::ZERO, w, cx);
                for (ms, note) in [
                    (100, "- Ship"),
                    (560, "- Ship Friday"),
                    (1200, "- Ship Friday"),
                ] {
                    v.meter["ms"] = json!(ms);
                    v.set("manual", note, w, cx);
                    v.automate(std::time::Duration::ZERO, w, cx);
                    assert!(v.streams.is_empty());
                }
                v.meter["ms"] = json!(1350);
                v.automate(std::time::Duration::ZERO, w, cx);
                let sent = super::Sent {
                    mode: "memory",
                    tag: v.session.active["memory"],
                    rows: v.turns.clone(),
                    snapshot: v.transcript.clone(),
                    goal: String::new(),
                    before: vec![],
                    active: vec![],
                    first: 0,
                    cursor: super::batch(&v.transcript, &v.turns, &json!({})).2,
                    more: false,
                };
                let id = v.turns[0].turn_id;
                v.set("manual", "- Ship Friday\n- My draft", w, cx);
                let answer = json!({"phase":"discussion","changes":[
                    {"kind":"observation","turn_id":id,"quote":"Test","text":"Ship Friday."},
                    {"kind":"question","turn_id":id,"quote":"Test","text":"What test?"}
                ]});
                v.complete(
                    sent,
                    Ok(crate::AssistReply {
                        text: answer.to_string(),
                        suggested_title: None,
                    }),
                    w,
                    cx,
                );
                assert_eq!(v.get("manual", cx), "- Ship Friday\n- My draft");
                assert!(v.topics.highlights.is_empty());
                assert_eq!(v.topics.topics.len(), 1);
                assert_eq!(v.topics.topics[0].related[0].text, "What test?");
                v.click(super::A::Later(0), w, cx);
                assert!(matches!(
                    v.topics.topics[0].status,
                    store::TopicStatus::Deferred
                ));
            });
        });
    }

    #[gpui_kit::test]
    fn one_turn_one_analysis_coalesces_both_outputs_and_rejects_stale_replies(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx,|entity,w,cx|entity.update(cx,|v,cx|{
            v.recording=true;
            v.prefs.automatic=true;
            v.prefs.auto_notes=true;
            v.begin_session();
            v.captions("[00:02] Ja · Test\n[00:04] Ada · Please confirm the date".into(),cx);
            v.meter["ms"]=json!(10000);
            v.automate(std::time::Duration::ZERO,w,cx);
            assert_eq!(v.streams.len(),1);
            assert_eq!(v.session.active.len(),1);
            assert!(v.session.hint_run.is_some());
            let sent=|v:&super::Desktop|super::Sent{
                mode:"memory",tag:v.session.active["memory"],rows:v.turns.clone(),
                snapshot:v.transcript.clone(),goal:String::new(),before:v.topics.topics.clone(),active:vec![],
                first:0,cursor:super::batch(&v.transcript,&v.turns,&json!({})).2,more:false
            };
            let mut foreign=sent(v);
            let original=sent(v);
            let stale=sent(v);
            let turn=v.turns.last().unwrap().turn_id;
            let response=||Ok(crate::AssistReply{
                text:json!({"phase":"discussion","changes":[{"title":"Release","kind":"question","text":"Date","turn_id":turn,"quote":"confirm the date"}],
                "hints":[{"subject":"Release","kind":"reply","text":"Friday","intent":"date"}]}).to_string(),
                suggested_title:None
            });
            foreign.tag.meeting_generation+=1;
            v.complete(foreign,response(),w,cx);
            assert!(v.streams.contains_key("memory"));
            v.complete(original,response(),w,cx);
            assert!(v.streams.is_empty());
            assert_eq!(v.topics.topics.len(),1);
            assert_eq!(v.hints.len(),1);
            assert_eq!(v.hint_topic(0),Some(0));
            assert_eq!(v.topics.memory["history"][0]["text"],"Friday");
            v.automate(std::time::Duration::ZERO,w,cx);
            assert!(v.streams.is_empty());
            v.click(super::A::Hint,w,cx);
            assert_eq!(v.streams.len(),1);
            v.complete(stale,response(),w,cx);
            assert!(v.streams.contains_key("memory"));
            let replaced=sent(v);
            v.session.revision+=1;
            v.complete(replaced,response(),w,cx);
            assert_eq!(v.hints.len(),1);
            assert!(v.session.hint_run.is_none());
        }));
    }

    #[gpui_kit::test]
    fn combined_repairs_suggest_only_the_individual_term(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx,|entity,_,cx|{
            entity.update(cx,|v,cx|{
                let dir=v.backend.root.join(v.id.as_ref().unwrap());
                let original="[00:02] Ja · Meat at Balmatros Towers";
                store::replace(&store::transcript_path(&dir).unwrap(),original).unwrap();
                v.captions(original.into(),cx);
                let data=json!({"corrections":[
                    {"turn_id":1,"heard":"Balmatros Towers","likely":"Albatross Towers","reason":"Name","confidence":0.99,"vocabulary":true},
                    {"turn_id":1,"heard":"Meat","likely":"Meet","reason":"Verb","confidence":0.99,"vocabulary":false}
                ]});
                v.apply_corrections(conversation::corrections(&data,&v.turns),cx).unwrap();
                assert!(v.transcript.ends_with("Meet at Albatross Towers"));
                assert_eq!(v.session.corrected_terms,["Albatross Towers"]);
                assert_eq!(v.suggestions[0]["value"],"Albatross Towers");
                assert!(v.turns[0].correction_terms.is_empty());
            });
        });
    }

    #[gpui_kit::test]
    fn corrected_turn_and_manual_override_keep_raw_evidence(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx,|entity,_,cx|{
            entity.update(cx,|v,cx|{
                let dir=v.backend.root.join(v.id.as_ref().unwrap());
                let original="[00:02] Ja · Balmatros Towers";
                store::replace(&store::transcript_path(&dir).unwrap(),original).unwrap();
                v.captions(original.into(),cx);
                let cursor=super::batch(original,&v.turns,&json!({})).2;
                let data=json!({"phase":"discussion","changes":[{"title":"Site","intent":"Which site","turn":0,"quote":"Balmatros Towers","state":"open","gaps":["When?"]}],
                "corrections":[{"turn_id":1,"heard":"Balmatros Towers","likely":"Albatross Towers","reason":"Project name","confidence":0.99,"vocabulary":true}]});
                let super::BoardUpdate{corrections:updates,..}=merge_memory(&mut v.topics,original,&v.turns,&data.to_string(),0..1,super::MemoryContext{live:None,active:&[],before:&[],notes:Some("")}).unwrap();
                v.topics.memory["cursor"]=json!(cursor);
                v.apply_corrections(updates.clone(),cx).unwrap();
                assert!(v.transcript.ends_with("Albatross Towers"));
                assert_eq!(v.suggestions[0]["value"],"Albatross Towers");
                assert_eq!(v.topics.topics[0].fields["evidence"]["turn_id"],1);
                assert_eq!(v.topics.topics[0].quote,"Balmatros Towers");
                store::export(&dir).unwrap();
                let doc=store::document(&dir).unwrap();
                assert_eq!(doc.turns[0].raw_text,"Balmatros Towers");
                assert_eq!(doc.turns[0].visible(),"Albatross Towers");
                let mut archive=crate::quality::Archive::load(&dir,&doc.transcript,8200,"pl").unwrap();
                let before=archive.clone();
                archive.edit(crate::quality::Action::Edit{id:0,text:"Other site".into()}).unwrap();
                archive.commit(&dir,&before,&doc.transcript).unwrap();
                let doc=store::document(&dir).unwrap();
                assert_eq!(doc.turns[0].visible(),"Other site");
                assert_eq!(doc.turns[0].raw_text,"Balmatros Towers");
                assert!(std::fs::read_to_string(dir.join("Minuta.md")).unwrap().contains("Other site"));
                v.update_captions(doc.transcript,doc.turns,cx);
                v.apply_corrections(updates,cx).unwrap();
                assert!(v.transcript.ends_with("Other site"));
                assert_eq!(super::batch(&v.transcript,&v.turns,&v.topics.memory).1,1);
                assert_eq!(v.topics.topics[0].quote,"Balmatros Towers");
            });
        });
    }

    #[gpui_kit::test]
    fn superseded_fact_without_a_new_summary_drops_the_old_one(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, _, cx| {
            entity.update(cx, |v, cx| {
                let text = "[00:02] Ada · No date given\n[00:09] Ada · It opened in 1921";
                v.captions(text.into(), cx);
                v.session.update_highlights = true;
                let board = json!({"topics":[{"id":"a","title":"Opening","status":"open",
                    "summary":"The date will follow.","related":[{"kind":"observation","entry_id":"e1",
                    "text":"Date unknown","turn_id":1,"quote":"No date"}]}]});
                for (summary, expected) in [
                    (None, None),
                    (Some("Opened in 1921."), Some("Opened in 1921.")),
                    (Some("The date will follow."), Some("The date will follow.")),
                ] {
                    v.topics = serde_json::from_value(board.clone()).unwrap();
                    let mut change = json!({"id":"a","kind":"observation","replaces_id":"e1",
                        "text":"Opened in 1921","turn_id":2,"quote":"1921"});
                    if let Some(summary) = summary {
                        change["summary"] = json!(summary);
                    }
                    let sent = super::Sent {
                        mode: "memory",
                        tag: super::RequestTag {
                            meeting_generation: v.generation,
                            request_id: 7,
                            snapshot_revision: v.session.revision,
                        },
                        snapshot: v.transcript.clone(),
                        rows: v.turns.clone(),
                        before: v.topics.topics.clone(),
                        goal: String::new(),
                        active: vec![],
                        first: 1,
                        cursor: vec![1, 2],
                        more: false,
                    };
                    let reply = json!({"phase":"discussion","changes":[change]});
                    v.complete_memory(sent, reply.to_string(), None, cx);
                    let item = &v.topics.topics[0];
                    assert_eq!(item.related.len(), 1);
                    assert_eq!(item.related[0].text, "Opened in 1921");
                    assert_eq!(item.related[0].superseded[0].text, "Date unknown");
                    assert_eq!(item.related[0].superseded[0].quote, "No date");
                    let shown = item.fields.get("summary").and_then(|s| s.as_str());
                    assert_eq!(shown, expected);
                }
                // A refused change does not refresh the summary.
                let sent: store::MeetingTopics = serde_json::from_value(board.clone()).unwrap();
                for (quote, expected) in [("1922", None), ("It opened", Some("Opened in 1921."))] {
                    let mut now = sent.clone();
                    let changes = json!([
                        {"id":"a","kind":"observation","replaces_id":"e1",
                            "text":"Opened in 1921","turn_id":2,"quote":"1921"},
                        {"id":"a","kind":"observation","text":"A late opening","turn_id":2,
                            "quote":quote,"summary":"Opened in 1921."}
                    ]);
                    super::merge_memory(
                        &mut now,
                        &v.transcript,
                        &v.turns,
                        &json!({"phase":"discussion","changes":changes}).to_string(),
                        1..2,
                        super::MemoryContext {
                            live: None,
                            active: &[],
                            before: &sent.topics,
                            notes: Some(""),
                        },
                    )
                    .unwrap_or_else(|e| panic!("{e}"));
                    assert_eq!(now.topics[0].related[0].text, "Opened in 1921");
                    let shown = now.topics[0].fields.get("summary").and_then(|s| s.as_str());
                    assert_eq!(shown, expected);
                }
                // A summary written while the request was running stays.
                let sent: store::MeetingTopics = serde_json::from_value(board).unwrap();
                for late in [None, Some("Opened in 1921."), Some("")] {
                let mut now = sent.clone();
                now.topics[0].fields["summary"] = json!("Newer account.");
                let mut change = json!({"id":"a","kind":"observation","replaces_id":"e1",
                    "text":"Opened in 1921","turn_id":2,"quote":"1921"});
                if let Some(summary) = late {
                    change["summary"] = json!(summary);
                }
                // A second entry for the topic is no newer than the first.
                let mut second = json!({"id":"a","kind":"observation","text":"It opened",
                    "turn_id":2,"quote":"opened"});
                second["summary"] = change["summary"].clone();
                let changes = json!([change, second]);
                super::merge_memory(
                    &mut now,
                    &v.transcript,
                    &v.turns,
                    &json!({"phase":"discussion","changes":changes}).to_string(),
                    1..2,
                    super::MemoryContext {
                        live: None,
                        active: &[],
                        before: &sent.topics,
                        notes: Some(""),
                    },
                )
                .unwrap_or_else(|e| panic!("{e}"));
                assert_eq!(now.topics[0].related[0].text, "Opened in 1921");
                assert_eq!(now.topics[0].related.len(), 2);
                assert_eq!(now.topics[0].fields["summary"], "Newer account.");
                }
            })
        });
    }

    #[gpui_kit::test]
    fn targeted_recheck_keeps_earlier_proof_and_new_merge_without_moving_cursor(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx,|entity,w,cx|entity.update(cx,|v,cx|{
            let mut row=crate::store::TranscriptTurn::new(1,"Unclear");
            row.display_text="Clarified".into();
            row.correction=Some(crate::store::Correction{heard:"Unclear".into(),likely:"Clarified".into(),reason:"repair".into(),confidence:1.,vocabulary:false,source:"reinterpret".into()});
            let mut edited = row.clone();
            edited.manual_edit = Some(edited.display_text.clone());
            let evidence = super::turns("[00:02] Ja · Clarified", &[edited], 0);
            assert_eq!(evidence[0]["user_verified"], true);
            assert!(evidence[0]["audio_verified"].is_null());
            v.topics=serde_json::from_value(json!({"topics":[
                {"id":"a","title":"Old","status":"open","related":[{"kind":"action","text":"Check","turn_id":1,"quote":"Unclear"}]},
                {"id":"b","title":"New","status":"open"}],"memory":{"phase":"waiting","cursor":[44,55],"spoken_notes":[{"turn_id":1,"quote":"Unclear","text":"Check"}]}})).unwrap();
            v.update_captions("[00:02] Ja · Clarified".into(), vec![row],cx);
            assert_eq!(v.topics.topics[0].related.len(),1);
            assert_eq!(v.topics.memory["spoken_notes"].as_array().unwrap().len(),1);
            v.session.recheck=Some(1);
            let make_sent=|v:&super::Desktop,id|super::Sent{mode:"memory",tag:super::RequestTag{meeting_generation:v.generation,request_id:id,snapshot_revision:v.session.revision},
                snapshot:v.transcript.clone(),rows:v.turns.clone(),before:v.topics.topics.clone(),goal:String::new(),active:vec![],first:0,cursor:vec![12],more:false};
            v.session.recheck_request=Some(6);
            v.complete_memory(make_sent(v,6),"broken".into(),None,cx);
            assert!(v.take_queued("memory").is_some());
            assert_eq!(v.session.recheck,Some(1));
            v.session.recheck_request=Some(7);
            v.complete_memory(make_sent(v,7),json!({"phase":"discussion","changes":[],"merge_topics":[{"from":"a","to":"b"}]}).to_string(),None,cx);
            assert_eq!(v.session.recheck,None);
            v.session.recheck=Some(1);
            v.session.recheck_request=Some(8);
            assert!(v.finish_recheck(&make_sent(v,8),true));
            v.session.recheck_request=Some(9);
            assert!(!v.finish_recheck(&make_sent(v,9),true));
            assert_eq!(v.session.recheck,None);
            assert_eq!(v.topics.memory["merge_offer"],json!(["a","b"]));
            assert_eq!(v.topics.memory["phase"],"waiting");
            assert_eq!(v.topics.memory["cursor"],json!([44,55]));
            v.session.queued.clear();
            v.session.failed.push("memory");
            v.session.recheck=Some(1);
            v.session.recheck_request=Some(10);
            let request=make_sent(v,10);
            v.session.active.insert("memory",request.tag);
            v.streams.insert("memory",super::Reply::new(std::sync::mpsc::channel().1));
            v.complete(request,Err(crate::notes::Failure::Transient("offline".into())),w,cx);
            assert!(v.message.contains("offline"));
            assert!(v.session.recheck.is_none() && !v.session.recheck_retried);
            assert!(!v.session.queued.contains_key("memory"));
            v.session.failed.clear();
            v.session.finishing=true;
            for retried in [false,true] {
                v.session.recheck=Some(1);
                v.session.recheck_batch=vec![1,2];
                v.session.recheck_request=Some(11);
                v.session.recheck_retried=retried;
                assert!(v.finish_recheck(&make_sent(v,11),true));
                let expected=if retried {vec![vec![1],vec![2]]} else {vec![vec![1,2]]};
                assert_eq!(v.session.recheck_fallback.drain(..).collect::<Vec<_>>(),expected);
            }
        }));
    }
    #[test]
    fn sparse_board_replies_preserve_omitted_fields_and_reject_invalid_shapes() {
        let mut topics = store::MeetingTopics::default();
        let mut apply = |raw: &str| {
            merge_memory(
                &mut topics,
                "",
                &[],
                raw,
                0..0,
                super::MemoryContext {
                    live: None,
                    active: &[],
                    before: &[],
                    notes: None,
                },
            )
        };
        apply(r#"{"phase":"waiting","role":"reviewer","purpose":"decide","focus":"cost"}"#)
            .unwrap();
        let silent = apply("{}").unwrap();
        assert!(silent.hints.is_empty() && silent.hint_skip.is_none());
        let cue = apply(
            r#"{"hint_skip":null,"hints":[{"kind":"ask","text":"What changed?","intent":"diff"}]}"#,
        )
        .unwrap();
        assert_eq!(cue.hints.len(), 1);
        apply(r#"Here is the update: {"focus":"latency"} Done."#).unwrap();
        apply(r#"{"focus":null,"phase":null,"role":null,"purpose":null,"suggested_goal":null}"#)
            .unwrap();
        for bad in [
            "[{}]",
            "null",
            r#"{"phase":"bad"}"#,
            r#"{"hints":null}"#,
            r#"{"changes":false}"#,
            r#"{"error":"retry"}"#,
        ] {
            assert!(apply(bad).is_err(), "{bad}");
        }
        assert_eq!(topics.memory["role"], "reviewer");
        assert_eq!(topics.memory["purpose"], "decide");
        assert_eq!(topics.memory["phase"], "waiting");
        assert_eq!(topics.memory["focus"], "latency");
    }

    #[test]
    fn fenced_analysis_retains_hint_candidates() {
        let reply = "```json\n{\"hints\":[{\"text\":\"Ask when\"}]}\n```";
        assert_eq!(
            super::analysis_body(reply).unwrap()["hints"][0]["text"],
            "Ask when"
        );
    }

    #[gpui_kit::test]
    fn failed_held_hint_save_rolls_back_the_card_and_history_link(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.paused = true;
                v.topic_error = Some("Save failed".into());
                v.session.held_hints.push((
                    vec![json!({"kind":"ask","text":"Which team?"})],
                    super::hints::HintRun {
                        invited: true,
                        goal: v.get("goal", cx),
                        ..Default::default()
                    },
                ));
                v.automate(std::time::Duration::ZERO, w, cx);
                assert!(v.hints.is_empty());
                crate::diagnostics::flush();
                let dir = v.backend.root.join(v.id.as_ref().unwrap());
                for file in ["app.log", "meeting-events.jsonl"] {
                    let event = std::fs::read_to_string(dir.join(file))
                        .unwrap()
                        .lines()
                        .map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap())
                        .find(|row| row["event"]["kind"] == "hint_lifecycle")
                        .unwrap()["event"]
                        .clone();
                    assert_eq!(event["outcome"], "failed");
                    assert_eq!(event["shown"], 0);
                    assert_eq!(event["candidates"][0]["reason"], "save_failed");
                    assert!(event["candidates"][0]["history"].is_null());
                }
            })
        });
    }

    #[gpui_kit::test]
    fn hover_holds_hints_while_one_board_request_coalesces_refreshes(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                use std::time::Duration;
                v.recording = true;
                v.begin_session();
                v.hover = true;
                v.prefs.cadence = "balanced".into();
                v.hints
                    .push(super::hint_from(&json!({"kind":"ask","text":"Earlier topic"})).unwrap());
                v.meter["ms"] = json!(10000);
                v.captions(
                    "[00:02] Ja · Test\n[00:09] Ada · The report needs review.".into(),
                    cx,
                );
                v.automate(Duration::from_secs(1), w, cx);
                assert!(v.streams.is_empty());
                v.meter["ms"] = json!(10900);
                v.automate(Duration::ZERO, w, cx);
                assert!(v.streams.contains_key("memory"));
                assert_eq!(v.hints[0].remaining, v.hints[0].lifetime);
                let before = v.ui.hint_scroll.offset();
                for _ in 0..3 {
                    v.click(super::A::Hint,w,cx);
                }
                assert_eq!(v.session.queued.len(), 1);
                let sent = super::Sent {
                    mode: "memory",
                    tag: v.session.active["memory"],
                    rows: v.turns.clone(),
                    snapshot: v.transcript.clone(),
                    goal: String::new(),
                    before: vec![],
                    active: vec![],
                    first: 0,
                    cursor:super::batch(&v.transcript,&v.turns,&json!({})).2,
                    more: false,
                };
                v.complete(
                    sent,
                    Ok(crate::AssistReply {
                        text:json!({"phase":"discussion","changes":[],"hints":[{"kind":"suggest","text":"Schedule a review"}]}).to_string(),
                        suggested_title: None,
                    }),
                    w,
                    cx,
                );
                assert_eq!(v.hints.len(), 1);
                assert_eq!(v.session.held_hints.len(), 1);
                v.click(super::A::Hide(0), w, cx);
                v.automate(Duration::ZERO, w, cx);
                assert_eq!(v.hints.len(), 1);
                v.hover = false;
                v.automate(Duration::ZERO, w, cx);
                assert_eq!(v.ui.hint_scroll.offset(), before);
                assert!(v.hints[0].hidden);
                assert_eq!(v.hints[1].text, "Schedule a review");
            })
        });
    }

    #[gpui_kit::test]
    fn goal_request_uses_final_batch_and_preserves_focus(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::Focusable;
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.prefs.analysis = true;
                v.captions(
                    format!(
                        "[00:02] Ada · {}\n[00:10] Ada · Who signs off?",
                        "Budget ".repeat(1200)
                    ),
                    cx,
                );
                v.busy = Some("Busy");
                v.click(super::A::SuggestGoal, w, cx);
                assert!(!v.session.goal_requested);
                v.busy = None;
                v.click(super::A::SuggestGoal, w, cx);
                assert!(v.session.goal_requested);
                v.areas["manual"].update(cx, |a, cx| a.focus(w, cx));
                for expected_more in [true, false] {
                    let (_, first, cursor, more) =
                        super::batch(&v.transcript, &v.turns, &v.topics.memory);
                    assert_eq!(more, expected_more);
                    let sent = super::Sent {
                        mode: "memory",
                        tag: v.session.active["memory"],
                        rows: v.turns.clone(),
                        snapshot: v.transcript.clone(),
                        goal: String::new(),
                        before: vec![],
                        active: vec![],
                        first,
                        cursor,
                        more,
                    };
                    let goal = if more { "Early" } else { "Final" };
                    v.complete(
                        sent,
                        Ok(crate::AssistReply {
                            text: json!({"phase":"discussion","changes":[],"suggested_goal":goal})
                                .to_string(),
                            suggested_title: None,
                        }),
                        w,
                        cx,
                    );
                    assert!(v.areas["manual"].read(cx).focus_handle(cx).is_focused(w));
                    if more {
                        assert!(v.ui.preview_goal.is_none());
                        assert!(v.take_queued("memory").is_some());
                        v.request("memory", w, cx).unwrap();
                    }
                }
                assert_eq!(v.ui.preview_goal.as_deref(), Some("Final"));
                assert!(!v.session.goal_requested);
            })
        });
    }

    #[gpui_kit::test]
    fn manual_hint_waits_for_latest_batch_and_runs_once(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.prefs.automatic = false;
                v.prefs.auto_notes = false;
                v.meter["ms"] = json!(15000);
                v.captions(
                    format!(
                        "[00:02] Ada · {}\n[00:10] Ada · Who signs off?",
                        "Budget ".repeat(1200)
                    ),
                    cx,
                );
                v.click(super::A::Hint, w, cx);
                assert!(v.session.hint_requested);
                assert!(v.session.hint_run.is_none());
                assert_eq!(v.streams.len(), 1);
                let (_, first, cursor, more) =
                    super::batch(&v.transcript, &v.turns, &v.topics.memory);
                assert!(more);
                let sent = super::Sent {
                    mode: "memory",
                    tag: v.session.active["memory"],
                    rows: v.turns.clone(),
                    snapshot: v.transcript.clone(),
                    goal: String::new(),
                    before: vec![],
                    active: vec![],
                    first,
                    cursor,
                    more,
                };
                v.complete(
                    sent,
                    Ok(crate::AssistReply {
                        text: json!({"phase":"discussion","changes":[],"hints":[]}).to_string(),
                        suggested_title: None,
                    }),
                    w,
                    cx,
                );
                for _ in 0..3 {
                    v.automate(std::time::Duration::ZERO, w, cx);
                }
                assert_eq!(v.streams.len(), 1);
                assert!(v.session.hint_run.as_ref().unwrap().requested);
                assert!(!v.session.hint_requested);
                assert!(!v.session.queued.contains_key("memory"));
            });
        });
    }

    #[gpui_kit::test]
    fn shared_analysis_retries_transient_failures_on_its_single_clock(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::notes::Failure;
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.prefs.automatic = false;
                v.prefs.auto_notes = false;
                v.meter["ms"] = json!(15000);
                v.captions("[00:02] Ada · We need a decision.".into(), cx);
                v.click(super::A::Hint, w, cx);
                let sent = |v: &super::Desktop| super::Sent {
                    mode: "memory",
                    tag: v.session.active["memory"],
                    rows: v.turns.clone(),
                    snapshot: v.transcript.clone(),
                    goal: String::new(),
                    before: vec![],
                    active: vec![],
                    first: 0,
                    cursor: super::batch(&v.transcript, &v.turns, &json!({})).2,
                    more: false,
                };
                let dir=tempfile::tempdir().unwrap();
                let board=|first|json!({"model":"gpt-6.1-terra","instructions":"board",
                    "input":json!({"first_new":first,"transcript":[{"turn_id":first,"index":first,"text":"evidence"}]}).to_string()});
                let mut seed=board(0);
                v.session.socket.plan_request("memory","token",dir.path(),&mut seed);
                for delay in [5, 10] {
                    let before = std::time::Instant::now();
                    v.complete(sent(v), Err(Failure::Transient("offline".into())), w, cx);
                    let mut next=board(delay/5);
                    assert!(v.session.socket.plan_request("memory","token",dir.path(),&mut next));
                    assert!(next["input"].as_array().unwrap().starts_with(seed["input"].as_array().unwrap()));
                    assert!(v.session.failed.is_empty());
                    assert!(
                        v.session.retry_analysis_at.unwrap()
                            >= before + std::time::Duration::from_secs(delay)
                    );
                    v.automate(std::time::Duration::ZERO, w, cx);
                    assert!(v.streams.is_empty());
                    v.session.retry_analysis_at = Some(before);
                    v.automate(std::time::Duration::ZERO, w, cx);
                    assert_eq!(v.streams.len(), 1);
                    assert!(v.session.hint_run.as_ref().unwrap().requested);
                }
                v.complete(sent(v), Err(Failure::Transient("offline".into())), w, cx);
                assert!(v.session.retry_analysis_at.is_none());
                assert!(v.session.failed.contains(&"memory"));
                v.click(super::A::Hint, w, cx);
                v.click(super::A::Hint, w, cx);
                assert!(v.session.queued.contains_key("memory"));
                assert!(v.session.hint_requested);
                v.complete(sent(v), Err(Failure::Other("account".into())), w, cx);
                assert!(v.take_queued("memory").is_none());
                assert!(!v.session.hint_requested);
                assert!(!v.session.queued.contains_key("memory"));
                assert!(v.session.retry_analysis_at.is_none());
                assert!(v.session.failed.contains(&"memory"));
            });
        });
    }

    #[gpui_kit::test]
    fn hint_continuity_across_remote_and_mic_commits(cx: &mut gpui_kit::TestAppContext) {
        let f = crate::desktop::tests::Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.recording = true;
                v.begin_session();
                v.prefs.listen = true;
                v.prefs.auto_notes = false;
                v.meter["ms"] = json!(290143);
                v.captions(
                    "[00:02] Ja · Test\n[04:46] Ada · We need a decision.".into(),
                    cx,
                );
                v.meter["ms"] = json!(291107);
                v.meter["interrupted"] = json!(true);
                for _ in 0..3 {
                    v.automate(std::time::Duration::ZERO, w, cx);
                }
                assert!(v.session.hint_run.is_some());
                assert_eq!(v.streams.len(), 1);
                v.automate(std::time::Duration::ZERO, w, cx);
                let sent = |v: &super::Desktop| super::Sent {
                    mode: "memory",
                    tag: v.session.active["memory"],
                    rows: v.turns.clone(),
                    snapshot: v.transcript.clone(),
                    goal: String::new(),
                    before: v.topics.topics.clone(),
                    active: vec![],
                    first: 0,
                    cursor:super::batch(&v.transcript,&v.turns,&json!({})).2,
                    more: false,
                };
                let reply = |body: &str| {
                    Ok(crate::AssistReply {
                        text:json!({"phase":"discussion","changes":[],"hints":super::hints::records(body)}).to_string(),
                        suggested_title: None,
                    })
                };
                let automatic = sent(v);
                let prefix = r#"{"phase":"discussion","hints":[{"kind":"suggest","text":"Set a deadline for the decision."}],"changes":["#;
                v.streams.get_mut("memory").unwrap().output = prefix.into();
                v.paused = true;
                v.preview_hints(cx);
                assert!(v.hints.is_empty());
                v.paused = false;
                v.preview_hints(cx);
                v.preview_hints(cx);
                assert_eq!(v.hints.len(),1);
                assert!(v.hints[0].record.is_none());
                let card = v.hints[0].hint_id;
                v.meter["interrupted"] = json!(false);
                v.meter["ms"] = json!(294825);
                v.captions(
                    format!(
                        "{}\n[04:49] Ada · The review starts tomorrow.",
                        v.transcript
                    ),
                    cx,
                );
                v.complete(
                    automatic,
                    reply(r#"{"kind":"suggest","text":"Set a deadline for the decision."}"#),
                    w,
                    cx,
                );
                assert!(
                    v.hints
                        .iter()
                        .any(|h| !h.hidden && h.text.contains("deadline"))
                );
                assert_eq!(v.hints.len(),1);
                assert_eq!(v.hints[0].hint_id,card);
                assert!(v.hints[0].record.is_some());
                v.meter["ms"] = json!(303388);
                v.click(super::A::Hint, w, cx);
                let manual = sent(v);
                v.meter["ms"] = json!(305053);
                v.captions(
                    format!("{}\n[05:01] Ja · What about testing?", v.transcript),
                    cx,
                );
                let suggestions = [
                    json!({"kind":"ask","text":"Who owns the review?"}),
                    json!({"kind":"reply","text":"Testing is done."}),
                    json!({"kind":"ask","text":"What about testing?"}),
                ]
                .map(|v| v.to_string())
                .join("\n");
                v.complete(manual, reply(&suggestions), w, cx);
                assert_eq!(v.hints.iter().filter(|h| !h.hidden).count(), 2);
                assert_eq!(v.hints[1].text, "Who owns the review?");
                assert_eq!(v.topics.memory["history"].as_array().unwrap().len(), 2);
                for hint in &mut v.hints {
                    hint.hidden = true;
                }
                v.click(super::A::Hint, w, cx);
                let silent = sent(v);
                v.complete(silent, reply("NOOP"), w, cx);
                assert_eq!(
                    v.session.hint_notice,
                    Some("No suggestion from the model this time.")
                );
                v.click(super::A::Hint, w, cx);
                let filtered = sent(v);
                v.complete(
                    filtered,
                    reply(r#"{"kind":"reply","text":"What about testing?"}"#),
                    w,
                    cx,
                );
                assert_eq!(
                    v.session.hint_notice,
                    Some("No new hint matched the conversation.")
                );
                assert_eq!(v.session.analysis_misses,0);
                crate::diagnostics::flush();
                let log = std::fs::read_to_string(
                    v.backend.root.join(v.id.as_ref().unwrap()).join("app.log"),
                )
                .unwrap();
                let outcomes = log
                    .lines()
                    .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
                    .filter(|row| row["event"]["kind"] == "hint_lifecycle")
                    .map(|row| {
                        let event = &row["event"];
                        (
                            event["manual"].as_bool().unwrap(),
                            event["outcome"].as_str().unwrap().to_owned(),
                        )
                    })
                    .collect::<Vec<_>>();
                assert_eq!(
                    outcomes,
                    vec![
                        (false, "shown".into()),
                        (true, "shown".into()),
                        (true, "silent".into()),
                        (true, "filtered".into())
                    ]
                );
                assert_eq!(log.matches("hint_deferred").count(), 0);
                let events: Vec<_> = log
                    .lines()
                    .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["event"].clone())
                    .collect();
                assert!(!log.contains("hint_started"));
                for start in events.iter().filter(|e| e["kind"] == "analysis_started") {
                    assert_eq!(start["mode"], "memory");
                    assert!(events.iter().any(|e| e["kind"] == "request_finished"
                        && e["mode"] == "memory"
                        && e["request_id"] == start["request_id"]));
                }
                assert!(events.iter().any(|e| e["trigger"] == "manual"));
                assert!(
                    events
                        .iter()
                        .any(|e| e["outcome"] == "shown" && e["proposed"] == 3 && e["shown"] == 1)
                );
                assert!(!log.contains("review starts") && !log.contains("testing?"));
                let mixed=events.iter().find(|e|e["proposed"]==3).unwrap();
                assert_eq!(mixed["candidates"][0]["reason"],"new");
                assert_eq!(mixed["candidates"][1]["reason"],"reply_suppressed");
                assert_eq!(mixed["candidates"][2]["reason"],"echo");
                let timeline=std::fs::read_to_string(v.backend.root.join(v.id.as_ref().unwrap()).join("meeting-events.jsonl")).unwrap();
                let rows: Vec<_>=timeline.lines().map(|l|serde_json::from_str::<serde_json::Value>(l).unwrap()["event"].clone()).filter(|e|e["kind"]=="hint_lifecycle").collect();
                assert_eq!(rows.len(),4);
                assert_eq!(rows[1]["request_id"],mixed["request_id"]);
                assert_eq!(rows[1]["request_start_ms"],mixed["request_start_ms"]);
                assert_eq!(rows[1]["candidates"][1]["proposal"]["text"],"Testing is done.");
                assert_eq!(rows[3]["outcome"],"filtered");
                assert_eq!(rows[3]["candidates"][0]["proposal"]["text"],"What about testing?");
                assert_eq!(rows[3]["candidates"][0]["reason"],"echo");
            });
        });
    }

    #[test]
    fn rewritten_answers_must_still_contain_the_quoted_words() {
        let old = "[00:02] Ada · Launch approved.";
        let answers = super::addressed_hints(
            &json!({"addressed":[{"resolution":"answered","reason":"Direct answer","intent":"approver","index":0,"turn_id":1,"quote":"Launch approved."}]}),
            &[(0, "Should we launch?".into(), String::new())],
            &TranscriptTurn::legacy(old),
            0..1,
        );
        for (words, valid) in [
            ("LAUNCH APPROVED, on Friday.", false),
            ("Launch approved. On Friday.", true),
            ("Yesterday we had doubts.", false),
            ("No, cancel it.", false),
        ] {
            assert_eq!(answers[0].valid(&[TranscriptTurn::new(1, words)]), valid);
            assert!(!answers[0].valid(&[TranscriptTurn::new(2, words)]));
        }
    }

    #[test]
    fn same_reply_citations_use_only_the_named_captions_complete_edit() {
        let text = "[00:01] Ada · Order 15 trays and 20 cups.\n[00:02] Ben · Other order.";
        let rows = TranscriptTurn::legacy(text);
        let active = [(5, "How many?".into(), "count".into())];
        for (replacement, id, quote, expected) in [
            ("150", 1, "150 trays", Some("15 trays")),
            ("150", 1, "Zamów 150 trays", Some("Order 15 trays")),
            ("150", 1, "20 cups", Some("20 cups")),
            ("150", 1, "15", Some("15")),
            ("150", 1, "50 trays", None),
            ("20", 1, "20", None),
            ("20", 1, "20 trays", Some("15 trays")),
            ("150", 1, "150 cups", None),
            ("150", 2, "150 trays", None),
        ] {
            let reply = json!({"phase":"discussion","changes":[],
                "corrections":[
                    {"turn_id":1,"heard":"15","likely":replacement,"confidence":0.99,"reason":"Quantity"},
                    {"turn_id":1,"heard":"Order","likely":"Zamów","confidence":0.99,"reason":"Wording"}
                ],
                "addressed":[{"index":0,"intent":"count","turn_id":id,"quote":quote,
                    "reason":"Confirmed","resolution":"answered"}]
            });
            let update = merge_memory(
                &mut store::MeetingTopics::default(),
                text,
                &rows,
                &reply.to_string(),
                0..2,
                super::MemoryContext {
                    live: None,
                    active: &active,
                    before: &[],
                    notes: Some(""),
                },
            )
            .unwrap();
            assert_eq!(
                update.addressed.first().map(|a| a.quote.as_str()),
                expected,
                "{reply}"
            );
        }
    }

    #[test]
    fn only_a_new_quoted_turn_retires_the_submitted_suggestion() {
        let text = "[00:01] Ja · Kiedy?\n[00:02] Ada · W piątek.\n[00:03] Ada · Później.";
        let active = [(5, "Kiedy?".into(), String::new())];
        let raw = json!({"phase":"discussion","changes":[],"addressed":[
          {"resolution":"answered","reason":"Direct answer","intent":"approver","index":0,"turn_id":1,"quote":"Kiedy?"},
          {"resolution":"answered","reason":"Direct answer","intent":"approver","index":0,"turn_id":2,"quote":"Ada"},
          {"resolution":"answered","reason":"Direct answer","intent":"approver","index":0,"turn_id":3,"quote":"Później"},
          {"resolution":"answered","reason":"Direct answer","intent":"approver","index":0,"turn_id":2,"quote":" "},
          {"resolution":"answered","reason":"Direct answer","intent":"approver","index":3,"turn_id":2,"quote":"W piątek"},
          {"resolution":"answered","reason":"Direct answer","intent":"approver","index":0,"turn_id":2,"quote":"W piątek"}
        ]});
        let super::BoardUpdate {
            addressed: answers, ..
        } = merge_memory(
            &mut store::MeetingTopics::default(),
            text,
            &TranscriptTurn::legacy(text),
            &raw.to_string(),
            1..2,
            super::MemoryContext {
                live: None,
                active: &active,
                before: &[],
                notes: Some(""),
            },
        )
        .unwrap();
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].hint_id, 5);
        assert_eq!(answers[0].text, "Kiedy?");
    }
    #[test]
    fn memory_closes_from_matched_transcript_evidence() {
        let mut topics = store::MeetingTopics::default();
        let text = "[00:01] Ja · Kiedy?\n[00:02] Ada · W piątek.";
        assert!(
            merge_memory(
                &mut topics,
                text,
                &TranscriptTurn::legacy(text),
                "} bad {",
                0..2,
                super::MemoryContext {
                    live: None,
                    active: &[],
                    before: &[],
                    notes: Some("")
                }
            )
            .is_err()
        );
        let raw=json!({"changes":[{"title":"Ignored","turn":1,"quote":"Never said"},
            {"title":"Date","intent":"Agree on date","turn":1,"asked":0,"quote":"W piątek","known":"W piątek","state":"answered","gaps":[]}]}).to_string();
        merge_memory(
            &mut topics,
            text,
            &TranscriptTurn::legacy(text),
            &raw,
            0..2,
            super::MemoryContext {
                live: None,
                active: &[],
                before: &[],
                notes: Some(""),
            },
        )
        .unwrap();
        assert_eq!(topics.topics.len(), 1);
        assert!(matches!(
            topics.topics[0].status,
            store::TopicStatus::Covered
        ));
        assert_eq!(
            lifetime(&json!({"importance":"high","ttl_s":830})).as_secs(),
            120
        );
    }
}
