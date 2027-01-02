//! Private evidence from an opt-in real-time Agent replay. A transport
//! acknowledgment, a completed turn and an applied update are distinct.
use super::{Lane, Source};
use crate::{
    desktop::Desktop,
    live,
    quality::{self, Agent, AgentAudio},
    store,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};

#[derive(Default)]
struct Queue {
    pending: BTreeMap<u64, u64>,
    retired: BTreeMap<u64, u64>,
    samples: Vec<(u64, u64, u64)>,
}

fn stats(mut values: Vec<u64>) -> Value {
    if values.is_empty() {
        return Value::Null;
    }
    values.sort_unstable();
    let percentile = |p: usize| values[(values.len() * p).div_ceil(100) - 1];
    json!({"p50":percentile(50),"p95":percentile(95),"max":values.last()})
}

impl Queue {
    fn visibility(&mut self, id: u64, hidden: bool) {
        let (from, to) = if hidden {
            (&mut self.pending, &mut self.retired)
        } else {
            (&mut self.retired, &mut self.pending)
        };
        if let Some(at) = from.remove(&id) {
            to.insert(id, at);
        }
    }

    fn accepted(&mut self, id: u64) {
        self.pending.remove(&id);
        self.retired.remove(&id);
    }

    fn sample(&mut self, now: u64, live: bool) -> Value {
        let age = self
            .pending
            .values()
            .min()
            .map_or(0, |t| now.saturating_sub(*t));
        let count = self.pending.len() as u64;
        if live {
            self.samples.push((now, count, age))
        }
        json!({"count":count,"oldest_ms":age})
    }

    fn summary(&self, end: u64) -> Value {
        let section = |start: u64, until: u64| {
            let samples = self
                .samples
                .iter()
                .filter(|(ms, _, _)| (start..until).contains(ms));
            json!({"count":stats(samples.clone().map(|x|x.1).collect()),"oldest_ms":stats(samples.map(|x|x.2).collect())})
        };
        json!({"live":section(0,end),"quarters":(0..4).map(|i|section(i*end/4,(i+1)*end/4)).collect::<Vec<_>>(),
            "remaining":self.pending.keys().collect::<Vec<_>>(),"retired":self.retired.keys().collect::<Vec<_>>()})
    }
}

/// A failed turn can consume quota without creating a ledger row. Correlate
/// by actual turn, even when the last usage arrives during the next request.
#[derive(Default)]
struct Billing {
    started: BTreeMap<(String, String), String>,
    finished: BTreeSet<(String, String)>,
    // Both thread/compacted and contextCompaction may describe one operation.
    compactions: BTreeMap<(String, String), (String, BTreeSet<String>)>,
    metered: BTreeSet<(String, String)>,
    unpriced: BTreeSet<(String, String)>,
    failed_starts: usize,
    failed_ends: usize,
}

impl Billing {
    fn record(&mut self, e: &Value) {
        let event = e["event"].as_str();
        if event == Some("start") && e["ack"] == false {
            self.failed_starts += 1;
        }
        if event == Some("end") && e["ok"] == false {
            self.failed_ends += 1;
        }
        if event == Some("compaction") {
            let key = (e["thread"].to_string(), e["turn"].to_string());
            let (_, items) = self
                .compactions
                .entry(key)
                .or_insert_with(|| (e["task"].as_str().unwrap().into(), BTreeSet::new()));
            if let Some(item) = e["item"].as_str() {
                items.insert(item.to_owned());
            }
        }
        let (Some(thread), Some(turn)) = (e["thread"].as_str(), e["turn"].as_str()) else {
            return;
        };
        let key = (thread.to_owned(), turn.to_owned());
        match event {
            Some("start" | "started") => {
                self.started
                    .entry(key)
                    .or_insert_with(|| e["task"].as_str().unwrap().to_owned());
            }
            Some("usage") => {
                if e["charge"]["usd"].is_null() {
                    self.unpriced.insert(key.clone());
                }
                self.metered.insert(key);
            }
            Some("end") if e["interrupted"] == false && e["ok"] == true => {
                self.finished.insert(key);
            }
            _ => {}
        }
    }

    fn report(self, result: &mut Value) {
        let mut unknown = BTreeMap::<String, u64>::new();
        for task in result["tasks"].as_array().into_iter().flatten() {
            let missing = task["plan_equivalent"]["missing"]
                .as_u64()
                .unwrap_or_else(|| task["calls"].as_u64().unwrap_or(0));
            *unknown
                .entry(task["mode"].as_str().unwrap().into())
                .or_default() += missing;
        }
        let mut unmetered = BTreeMap::<String, u64>::new();
        let mut interrupted = BTreeMap::<String, u64>::new();
        let mut compactions = BTreeMap::<String, usize>::new();
        for (task, items) in self.compactions.into_values() {
            *compactions.entry(task).or_default() += items.len().max(1);
        }
        let mut absent = BTreeMap::<String, u64>::new();
        for (key, mode) in self.started {
            // A cancelled editor future can end without an end event. Usage
            // from an earlier response cannot settle the rest of that turn.
            if !self.finished.contains(&key) {
                *interrupted.entry(mode.clone()).or_default() += 1;
            }
            let missing = !self.metered.contains(&key);
            if missing {
                *unmetered.entry(mode.clone()).or_default() += 1;
            }
            if missing || self.unpriced.contains(&key) {
                *absent.entry(mode).or_default() += 1;
            }
        }
        // The ledger may already count a placeholder for this turn.
        for (mode, n) in absent {
            let count = unknown.entry(mode).or_default();
            *count = (*count).max(n);
        }
        let missing = unknown.values().sum::<u64>();
        result["missing_costs"] = json!(missing);
        // Token totals have no separately identifiable compaction charge.
        // Keep uncertainty distinct from demonstrably missing usage.
        result["cost_partial"] =
            json!(missing > 0 || !interrupted.is_empty() || !compactions.is_empty());
        result["interrupted_by_task"] = json!(interrupted);
        result["compactions_by_task"] = json!(compactions);
        result["missing_costs_by_task"] = json!(unknown);
        result["unmetered_by_task"] = json!(unmetered);
        result["failed_starts"] = json!(self.failed_starts);
        result["failed_ends"] = json!(self.failed_ends);
    }
}

/// Precompute packet decisions once before the wall clock starts. The
/// scheduler sees only packets whose final sample has already arrived.
#[derive(Default)]
pub(super) struct Activity {
    cloud: bool,
    adaptive: bool,
    packets: Vec<(u64, Option<u64>)>,
}

impl Activity {
    fn load(dir: &Path, talk: &Source, mode: &str, adaptive: bool) -> Self {
        let cloud = match mode {
            "absent" => return Self::default(),
            "cloud" if !adaptive => return Self::default(),
            "cloud" => true,
            "local" => false,
            _ => panic!("MINUTA_REPLAY_ACTIVITY must be cloud, local or absent"),
        };
        let mut activity = Self {
            cloud,
            adaptive,
            ..Self::default()
        };
        for (&offset, file) in &talk.recordings {
            assert_eq!(Path::new(file).file_name(), Some(file.as_ref()));
            let samples = crate::recording::replay(&dir.join(file)).skip(1).step_by(2);
            activity.scan(samples, offset, talk.duration);
        }
        assert!(
            !activity.packets.is_empty(),
            "No recorded packets for measured activity"
        );
        activity
    }

    fn scan(&mut self, mut samples: impl Iterator<Item = i16>, offset: u64, limit: u64) {
        let mut remote = live::RemoteActivity::default();
        let mut local = crate::cohere::ReplayActivity::default();
        let mut last = None;
        let mut packet = crate::audio::Packet {
            source: 1,
            ms: offset,
            pcm: vec![0; 1200],
        };
        while packet.ms + 50 <= limit {
            let mut count = 0;
            for (out, sample) in packet.pcm.iter_mut().zip(&mut samples) {
                *out = sample;
                count += 1;
            }
            if count == 0 {
                break;
            }
            packet.pcm[count..].fill(0);
            let end = packet.ms + 50;
            let speech = if self.cloud {
                remote.observe(&packet, true)
            } else {
                local.observe(&packet)
            };
            if speech {
                last = Some(end);
            }
            self.packets.push((end, last));
            packet.ms = end;
        }
    }

    pub(super) fn apply(&self, now: u64, meter: &mut Value) {
        let n = self.packets.partition_point(|(end, _)| *end <= now);
        let current = self.packets[..n].last().filter(|(end, _)| now - end < 750);
        meter["agent_speaking"] = json!(
            self.adaptive
                && live::continuing_speech(now, current.map(|p| p.0), current.and_then(|p| p.1))
        );
        let local = current.filter(|_| !self.cloud);
        meter["remote_processed"] = json!(local.map(|p| p.0));
        meter["remote_speech_end"] = json!(local.and_then(|p| p.1));
    }
}

#[derive(Default)]
struct NoteReviews {
    receipts: BTreeMap<String, usize>,
    early: usize,
}

impl NoteReviews {
    fn complete(&mut self, event: &Value) -> bool {
        let due = event["note_due"] == true;
        if let Some(status) = event["note_status"].as_str() {
            *self.receipts.entry(status.to_owned()).or_default() += 1;
            self.early += usize::from(!due);
            return due && status == "ok";
        }
        due && event["recovery_note_pending"] != true
    }
}

/// A temporary single session can have successive threads. A replacement
/// after a fault has no successful release/start pair and stays visible.
#[derive(Default)]
struct Threads {
    current: Option<String>,
    rotated: usize,
    unexpected: usize,
}

impl Threads {
    fn observe(&mut self, e: &Value) {
        let Some(thread) = e["thread"].as_str() else {
            return;
        };
        match e["event"].as_str() {
            Some("rotated")
                if self.current.as_deref() == e["previous_thread"].as_str()
                    && e["previous_thread"] != thread
                    && matches!(
                        e["reason"].as_str(),
                        Some(
                            "audio_budget"
                                | "audio_hard_limit"
                                | "context_budget"
                                | "context_hard_limit"
                        )
                    ) =>
            {
                self.rotated += 1;
            }
            Some("rotated") => self.unexpected += 1,
            Some("start" | "started" | "inject") => {
                if self.current.as_deref().is_some_and(|id| id != thread) {
                    self.unexpected += 1;
                }
            }
            _ => return,
        }
        self.current = Some(thread.to_owned());
    }
}

#[test]
fn audio_budget_distinguishes_planned_and_unexpected_threads() {
    let mut threads = Threads::default();
    threads.observe(&json!({"event":"start","thread":"a"}));
    threads.observe(
        &json!({"event":"rotated","previous_thread":"a","thread":"b","reason":"audio_budget"}),
    );
    threads.observe(&json!({"event":"start","thread":"b"}));
    assert_eq!((threads.rotated, threads.unexpected), (1, 0));
    threads.observe(&json!({"event":"start","thread":"c"}));
    threads.observe(
        &json!({"event":"rotated","previous_thread":"b","thread":"d","reason":"audio_budget"}),
    );
    assert_eq!((threads.rotated, threads.unexpected), (1, 2));
}

pub(super) struct Trace {
    threads: Threads,
    pub(super) activity: Activity,
    injections: usize,
    refused: usize,
    billing: Billing,
    output: PathBuf,
    file: File,
    config: Value,
    next: u64,
    eligible: BTreeSet<u64>,
    sent: BTreeMap<u64, usize>,
    recovered: BTreeSet<u64>,
    reviews: NoteReviews,
    board: Queue,
    audio: Queue,
    note: Queue,
    seen: BTreeMap<u64, (String, bool)>,
    hints: BTreeSet<usize>,
    first_hint: Option<u64>,
    max_delay: u64,
    skipped: BTreeSet<u64>,
}

fn ids(value: &Value) -> impl Iterator<Item = u64> + '_ {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
}

impl Trace {
    pub(super) fn new(
        output: &Path,
        dir: &Path,
        talk: &Source,
        lane: &Lane,
        agent: &Agent,
    ) -> Self {
        let Lane::Agent {
            audio,
            persist,
            search,
            ..
        } = lane
        else {
            unreachable!()
        };
        let eligible = if *audio == AgentAudio::Off {
            BTreeSet::new()
        } else {
            quality::replay_clip_ids(dir).into_iter().collect()
        };
        let meeting = dir.strip_prefix(output).unwrap();
        let adaptive = *audio == AgentAudio::Single
            && std::env::var("MINUTA_AGENT_ADAPTIVE").as_deref() == Ok("1");
        let mode = std::env::var("MINUTA_REPLAY_ACTIVITY").unwrap_or_else(|_| "absent".into());
        let activity = Activity::load(dir, talk, &mode, adaptive);
        let (budget, hard, overridden) = agent.replay_budget();
        let config = json!({"event":"config","meeting":meeting,"duration_ms":talk.duration,
            "audio_budget_bytes":budget,"audio_hard_limit_bytes":hard,"audio_budget_overridden":overridden,
            "audio":audio,"web_search":search,"persist":persist,"model":"gpt-6.3-astra","eligible":eligible.len(),
            "adaptive":adaptive,"activity":mode,"activity_packets":activity.packets.len(),
            "speech_packets":activity.packets.iter().filter(|(end,last)|Some(*end)==*last).count()});
        let mut trace = Self {
            threads: Default::default(),
            activity,
            injections: 0,
            refused: 0,
            billing: Default::default(),
            file: File::create_new(output.join("events.jsonl")).unwrap(),
            output: output.to_owned(),
            config,
            next: 0,
            eligible,
            sent: Default::default(),
            recovered: Default::default(),
            reviews: Default::default(),
            board: Default::default(),
            audio: Default::default(),
            note: Default::default(),
            seen: Default::default(),
            hints: Default::default(),
            first_hint: None,
            max_delay: 0,
            skipped: Default::default(),
        };
        trace.write(0, trace.config.clone());
        trace
    }

    fn write(&mut self, at: u64, mut event: Value) {
        event["at_ms"] = json!(at);
        writeln!(self.file, "{event}").unwrap();
    }

    pub(super) fn arrive(&mut self, talk: &Source, range: std::ops::Range<usize>, now: u64) {
        for i in range {
            let row = &talk.rows[i];
            let id = row.turn_id;
            let end = talk.ends[i];
            let eligible = self.eligible.contains(&id);
            let visible = !row.hidden() && !row.private_audio && !live::muted_line(&talk.text[i]);
            assert!(
                self.seen
                    .insert(id, (row.visible().to_owned(), row.hidden()))
                    .is_none(),
                "duplicate turn id {id}"
            );
            if visible {
                self.board.pending.insert(id, now);
                self.note.pending.insert(id, now);
            }
            if eligible {
                self.audio.pending.insert(id, now);
            }
            let scheduled = (end + 1000).min(talk.duration);
            self.max_delay = self.max_delay.max(now.saturating_sub(scheduled));
            self.write(now,json!({"event":"caption","id":id,"end_ms":end,"scheduled_ms":scheduled,"eligible":eligible,"visible":visible}));
        }
    }

    fn event(&mut self, at: u64, event: Value) {
        if self.config["audio"] == "single" {
            self.threads.observe(&event);
        }
        self.billing.record(&event);
        match event["event"].as_str() {
            Some("start") if event["ack"] == true => {
                for id in ids(&event["batch"]["audio"]) {
                    *self.sent.entry(id).or_default() += 1;
                }
            }
            Some("inject") if event["ack"] == true => {
                self.injections += 1;
                for id in ids(&event["audio"]) {
                    *self.sent.entry(id).or_default() += 1;
                }
            }
            Some("inject") => self.refused += 1,
            Some("accepted") => {
                self.recovered.extend(ids(&event["recovered"]));
                for id in ids(&event["audio"]) {
                    self.audio.accepted(id);
                }
                for id in ids(&event["ids"]) {
                    self.board.accepted(id);
                }
                // A note review concerns all previously answered speech, even
                // when the model chooses to leave the existing sections alone.
                if self.reviews.complete(&event) {
                    self.note
                        .pending
                        .retain(|id, _| self.board.pending.contains_key(id));
                }
            }
            _ => {}
        }
        self.write(at, event);
    }

    pub(super) fn observe(&mut self, v: &Desktop, agent: &Agent, wall: Instant, draining: bool) {
        for (time, event) in agent.replay_events() {
            self.event(
                time.saturating_duration_since(wall).as_millis() as u64,
                event,
            );
        }
        let now = wall.elapsed().as_millis() as u64;
        for h in &v.hints {
            if !h.hidden && self.hints.insert(h.hint_id) {
                self.first_hint.get_or_insert(now);
                self.write(now,json!({"event":"hint","hint_id":h.hint_id,"text":h.text,"why":h.why,"subject":h.subject,"kind":h.kind}));
            }
        }
        if let Some(delta) = &v.session.drafts.delta {
            for id in &delta.skipped {
                if self.skipped.insert(*id) {
                    self.write(now, json!({"event":"skip","id":id}));
                }
            }
        }
        for r in v.turns.iter() {
            if let Some((text, hidden)) = self.seen.get_mut(&r.turn_id)
                && (r.visible() != text || r.hidden() != *hidden)
            {
                *text = r.visible().to_owned();
                let changed = *hidden != r.hidden();
                *hidden = r.hidden();
                if changed {
                    for queue in [&mut self.board, &mut self.audio, &mut self.note] {
                        queue.visibility(r.turn_id, r.hidden());
                    }
                    self.write(
                        now,
                        json!({"event":if r.hidden(){"retired"}else{"restored"},"id":r.turn_id}),
                    );
                }
                self.write(
                    now,
                    json!({"event":"edit","id":r.turn_id,"text":r.visible(),"hidden":r.hidden()}),
                );
            }
        }
        if now >= self.next {
            let sample = json!({"event":"sample","draining":draining,"fast_mode":agent.fast_mode(),"cadence":v.prefs.cadence,
                "audio":self.audio.sample(now,!draining),"board":self.board.sample(now,!draining),"note":self.note.sample(now,!draining)});
            self.write(now, sample);
            self.next = now / 1000 * 1000 + 1000;
        }
    }

    pub(super) fn stop(&mut self, at: u64) {
        let event = json!({"event":"stop","audio":self.audio.sample(at,false),"board":self.board.sample(at,false),"note":self.note.sample(at,false)});
        self.write(at, event);
    }

    pub(super) fn finish(self, doc: &store::Document, mut result: Value) {
        let duration = self.config["duration_ms"].as_u64().unwrap();
        let live = result["live_ms"].as_u64().unwrap();
        let (overview, details) = store::note_parts(&doc.summary);
        let (intro, body) = store::note_layers(overview);
        self.billing.report(&mut result);
        result["meeting"] = self.config["meeting"].clone();
        result["config"] = self.config;
        result["max_arrival_delay_ms"] = json!(self.max_delay);
        result["board"] = self.board.summary(duration);
        result["audio"] = self.audio.summary(duration);
        result["note"] = self.note.summary(duration);
        result["recovered_clips"] = json!(self.recovered);
        result["recovered_count"] = json!(self.recovered.len());
        result["note_receipts"] = json!(self.reviews.receipts);
        result["early_note_patches"] = json!(self.reviews.early);
        result["injections_accepted"] = json!(self.injections);
        result["injections_refused"] = json!(self.refused);
        if result["config"]["audio"] == "single" {
            result["audio_rotations"] = json!(self.threads.rotated);
            result["unexpected_thread_changes"] = json!(self.threads.unexpected);
        }
        result["missing_clips"] = json!(
            self.eligible
                .iter()
                .filter(|id| !self.sent.contains_key(id))
                .collect::<Vec<_>>()
        );
        result["duplicate_clips"] = json!(
            self.sent
                .iter()
                .filter(|(_, count)| **count > 1)
                .collect::<BTreeMap<_, _>>()
        );
        result["unexpected_clips"] = json!(
            self.sent
                .keys()
                .filter(|id| !self.eligible.contains(id))
                .collect::<Vec<_>>()
        );
        result["first_hint_ms"] = json!(self.first_hint);
        result["visible_hints"] = json!(self.hints.len());
        result["layer_chars"] = json!(
            [intro.trim_start_matches("## TL;DR").trim(), body, details].map(|s| s.chars().count())
        );
        serde_json::to_writer_pretty(
            File::create_new(self.output.join("summary.json")).unwrap(),
            &result,
        )
        .unwrap();
        assert!(
            live.abs_diff(duration) <= 1000,
            "recording clock was off by over a second"
        );
    }
}

#[test]
fn adaptive_activity_replays_remote_packets_only_at_their_arrival() {
    let dir = tempfile::tempdir().unwrap();
    let mut wav =
        hound::WavWriter::create(dir.path().join("audio.wav"), crate::audio::SPEC).unwrap();
    for level in [0i16, 500, 0, 500].into_iter().chain([0; 15]) {
        for _ in 0..1200 {
            wav.write_sample(600i16).unwrap();
            wav.write_sample(level).unwrap();
        }
    }
    wav.finalize().unwrap();
    let talk = Source {
        recordings: BTreeMap::from([(0, "audio.wav".into())]),
        duration: 950,
        text: vec![],
        rows: vec![],
        ends: vec![],
    };
    for (mode, adaptive) in [
        ("local", true),
        ("local", false),
        ("cloud", false),
        ("cloud", true),
        ("absent", true),
    ] {
        let activity = Activity::load(dir.path(), &talk, mode, adaptive);
        let mut meter = json!({});
        for now in [49, 50, 99, 100, 149, 150, 200, 900, 949, 950, 1700] {
            activity.apply(now, &mut meter);
            assert_eq!(
                meter["agent_speaking"],
                mode != "absent" && adaptive && (100..950).contains(&now)
            );
            assert_eq!(
                meter["remote_processed"].is_number(),
                mode == "local" && (50..1700).contains(&now)
            );
            assert_eq!(
                meter["remote_speech_end"] == 100,
                mode == "local" && (100..200).contains(&now)
            );
            assert_eq!(
                meter["remote_speech_end"] == 200,
                mode == "local" && (200..1700).contains(&now)
            );
        }
    }
}

#[test]
fn early_note_patch_does_not_finish_a_review() {
    let mut reviews = NoteReviews::default();
    assert!(!reviews.complete(&json!({"note_due":true,"recovery_note_pending":true})));
    for due in [false, true] {
        for status in [None, Some("ok"), Some("partial"), Some("rejected")] {
            let complete = reviews.complete(&json!({"note_due":due,"note_status":status}));
            assert_eq!(complete, due && matches!(status, None | Some("ok")));
        }
    }
    assert_eq!(reviews.early, 3);
    assert_eq!(reviews.receipts["ok"], 2);
}

#[test]
fn partial_cost_risks_do_not_invent_missing_charges() {
    for case in ["clean", "interrupted", "cancelled", "compact"] {
        let mut billing = Billing::default();
        let mut event =
            json!({"event":"start","task":"corrections","thread":"editor","turn":"1","ack":true});
        billing.record(&event);
        event["event"] = json!("usage");
        event["charge"] = json!({"usd":0.1});
        billing.record(&event);
        if case == "compact" {
            event["event"] = json!("compaction");
            billing.record(&event);
            event["item"] = json!("c1");
            billing.record(&event);
        }
        if case != "cancelled" {
            event["event"] = json!("end");
            event["ok"] = json!(true);
            event["interrupted"] = json!(case == "interrupted");
            billing.record(&event);
        }
        let mut report = json!({});
        billing.report(&mut report);
        assert_eq!(report["missing_costs"], 0);
        assert_eq!(report["cost_partial"], case != "clean");
        if case == "compact" {
            assert_eq!(report["compactions_by_task"]["corrections"], 1);
        }
        if matches!(case, "cancelled" | "interrupted") {
            assert_eq!(report["interrupted_by_task"]["corrections"], 1);
        }
    }
}

#[test]
fn failed_turns_without_usage_make_costs_partial_even_when_the_ledger_is_silent() {
    let mut billing = Billing::default();
    for (task, thread, id) in [
        ("memory", "main", "1"),
        ("corrections", "editor", "1"),
        ("final", "main", "2"),
    ] {
        billing.record(&json!({"event":"start","ack":true,"task":task,"thread":thread,"turn":id}));
        billing.record(&json!({"event":"started","task":task,"thread":thread,"turn":id}));
    }
    billing.record(&json!({"event":"end","ok":false}));
    billing.record(&json!({"event":"start","ack":false}));
    billing.record(
        &json!({"event":"usage","task":"final","thread":"main","turn":"1","charge":{"usd":0.2}}),
    );
    let mut report = json!({"tasks":[{"mode":"final","calls":1,"plan_equivalent":{"missing":1}}]});
    billing.report(&mut report);
    assert_eq!(
        report["unmetered_by_task"],
        json!({"corrections":1,"final":1})
    );
    assert_eq!(report["missing_costs"], 2);
    assert_eq!(report["cost_partial"], true);
    assert_eq!(report["failed_starts"], 1);
    assert_eq!(report["failed_ends"], 1);
}

#[test]
fn editor_resegment_retires_unanswered_work_and_restores_its_original_age() {
    let [mut board, mut audio, mut note] = [(); 3].map(|_| Queue::default());
    for q in [&mut board, &mut audio, &mut note] {
        q.pending.insert(2, 450);
    }
    // The editor emptied the second row before the board received it.
    for q in [&mut board, &mut audio, &mut note] {
        q.visibility(2, true);
        assert_eq!(q.sample(2000, true)["count"], 0);
        assert_eq!(q.summary(2000)["retired"], json!([2]));
    }
    audio.accepted(2);
    for q in [&mut board, &mut audio, &mut note] {
        q.visibility(2, false);
    }
    assert_eq!(audio.sample(3000, true)["count"], 0);
    for q in [&mut board, &mut note] {
        assert_eq!(q.sample(3000, true)["oldest_ms"], 2550);
    }
}

#[test]
fn oldest_outstanding_includes_skipped_work_and_empty_intervals() {
    let mut q = Queue::default();
    q.pending.insert(42, 500);
    q.pending.insert(7, 1500);
    assert_eq!(q.sample(2000, true), json!({"count":2,"oldest_ms":1500}));
    q.pending.remove(&7);
    q.sample(3000, true);
    q.pending.clear();
    q.sample(3500, true);
    q.sample(7000, false);
    let s = q.summary(4000);
    assert_eq!(s["quarters"][3]["oldest_ms"]["p95"], 2500);
    assert_eq!(s["quarters"][3]["oldest_ms"]["p50"], 0);
    assert_eq!(s["remaining"], json!([]));
}
