//! Delayed wording corrections. Live recognition and speaker tracking keep
//! publishing while one Codex worker reads settled audio from this segment.
use super::*;
use astra_codex::Fault;
use std::path::PathBuf;
use tokio::{sync::watch, task::JoinHandle};

const PERIOD: u64 = 20_000;
// Allow WAV checkpoints, mute observations and provisional labels to settle.
const SETTLE: u64 = 6_000;

#[derive(Default)]
struct Recovery {
    retry_at: u64,
    failures: u32,
}

impl Recovery {
    fn record(
        &mut self,
        now: u64,
        c: &mut Captions,
        result: std::result::Result<bool, Fault>,
    ) -> Result<()> {
        match result {
            Ok(false) => {} // No request completed.
            Ok(true) => {
                *self = Self::default();
                c.astra_warning = None;
            }
            Err(Fault::Transient(message)) => {
                c.astra_warning = Some(message);
                self.retry_at = now.saturating_add(PERIOD << self.failures.min(3));
                self.failures += 1;
            }
            Err(Fault::Permanent(message)) => {
                c.astra_warning = Some(message.clone());
                return Err(message);
            }
        }
        Ok(())
    }
}

pub struct Rolling {
    clock: watch::Sender<u64>,
    worker: JoinHandle<Result<()>>,
}

impl Rolling {
    pub fn start(
        feed: live::Feed,
        dir: PathBuf,
        file: String,
        settings: watch::Receiver<live::Settings>,
        mut bill: impl FnMut(crate::pricing::Charge) -> Result<()> + Send + 'static,
    ) -> Self {
        let (clock, mut rx) = watch::channel(0u64);
        let worker = tokio::spawn(async move {
            let mut server = None;
            let mut recovery = Recovery::default();
            while rx.changed().await.is_ok() {
                let now = *rx.borrow_and_update();
                if now < recovery.retry_at {
                    continue;
                }
                let through = now.saturating_sub(SETTLE);
                let mut pass = Pass {
                    feed: &feed,
                    dir: &dir,
                    file: &file,
                    settings: &settings,
                    server: &mut server,
                };
                let result = pass.run(through, &rx, &mut bill).await;
                if result.is_err() {
                    server = None;
                }
                let elapsed = *rx.borrow();
                recovery.record(elapsed, &mut feed.lock().unwrap(), result)?;
            }
            Ok(())
        });
        Self { clock, worker }
    }

    pub fn tick(&self, elapsed: u64) {
        // A watch channel keeps only the newest boundary during a slow call.
        self.clock.send_if_modified(|last| {
            if elapsed.saturating_sub(*last) < PERIOD {
                return false;
            }
            *last = elapsed;
            true
        });
    }

    /// Meeting time of the oldest speech without a pass. None once the worker
    /// has stopped, for example when the quota ran out.
    pub fn lane(&self, c: &Captions, file: &str, elapsed: u64) -> Option<Option<u64>> {
        if self.worker.is_finished() {
            return None;
        }
        let waiting = collect(c, file, elapsed, 1).unwrap_or_default();
        Some(waiting.first().map(|t| t.start))
    }

    pub async fn finish(self) -> Result<()> {
        self.drain(std::time::Duration::from_secs(15)).await
    }

    async fn drain(mut self, limit: std::time::Duration) -> Result<()> {
        drop(self.clock);
        if let Ok(result) = tokio::time::timeout(limit, &mut self.worker).await {
            return result.map_err(|_| invalid())?;
        }
        // A pending request cannot hold Stop indefinitely. Join cancellation
        // before taking the feed. Unchecked turns remain eligible at Stop.
        self.worker.abort();
        match self.worker.await {
            Ok(result) => result,
            Err(e) if e.is_cancelled() => Ok(()),
            Err(_) => Err(invalid()),
        }
    }
}

struct Pass<'a> {
    feed: &'a live::Feed,
    dir: &'a Path,
    file: &'a str,
    settings: &'a watch::Receiver<live::Settings>,
    server: &'a mut Option<astra_codex::Server>,
}

impl Pass<'_> {
    async fn run(
        &mut self,
        through: u64,
        clock: &watch::Receiver<u64>,
        bill: &mut impl FnMut(crate::pricing::Charge) -> Result<()>,
    ) -> std::result::Result<bool, Fault> {
        let path = self.dir.join(self.file);
        let Ok(readable) = recording::duration_ms(&path) else {
            return Ok(false);
        };
        let mut completed = false;
        let mut malformed = None;
        let turns = snapshot(&self.feed.lock().unwrap(), self.file, through.min(readable))?;
        for batch in windows(&turns, self.file)? {
            if clock.has_changed().is_err() {
                break;
            }
            if self.server.is_none() {
                *self.server = Some(astra_codex::Server::start().await?);
            }
            let server = self.server.as_mut().ok_or_else(invalid)?;
            let chunk: Vec<_> = batch.iter().map(|&i| turns[i].clone()).collect();
            let dir = self.dir.to_path_buf();
            let (chunk, window) = tokio::task::spawn_blocking(move || {
                let indices = (0..chunk.len()).collect::<Vec<_>>();
                let window = encode(&dir, &chunk, &indices, &Voices::default())?;
                Ok::<_, String>((chunk, window))
            })
            .await
            .map_err(|_| invalid())??;
            if clock.has_changed().is_err() {
                break;
            }
            // Names, edits and mute labels can change while starting Codex.
            let fresh = {
                let c = self.feed.lock().unwrap();
                chunk.iter().all(|t| current(&c, t))
            };
            if !fresh {
                continue;
            }
            let (prompt, schema) = {
                let settings = self.settings.borrow();
                astra_api::instructions(
                    &window.intervals,
                    &[],
                    &settings.languages,
                    &settings.keywords,
                )
            };
            let answer = server.transcribe(window.wav, prompt, schema, bill).await?;
            let readings = match decode(&answer, &window.intervals) {
                Ok(readings) => readings,
                Err(error) => {
                    defer(&mut self.feed.lock().unwrap(), &chunk);
                    malformed = Some(error);
                    continue;
                }
            };
            merge(&mut self.feed.lock().unwrap(), self.dir, chunk, readings);
            completed = true;
        }
        malformed.map_or(Ok(completed), |e| Err(Fault::Transient(e)))
    }
}

// Quarantine only the failed window until Stop. Other channels and later
// turns remain eligible even if this batch can never be decoded.
fn defer(c: &mut Captions, chunk: &[Turn]) {
    for t in chunk {
        if current(c, t)
            && let Some(row) = &t.layer
        {
            c.astra_deferred.insert(
                row.turn_id,
                (t.start - t.offset, t.source, t.end - t.offset),
            );
        }
    }
}

pub(in crate::quality) fn listener_snapshot(c: &Captions, file: &str) -> Result<Vec<Turn>> {
    collect(c, file, u64::MAX, usize::MAX)
}

fn snapshot(c: &Captions, file: &str, through: u64) -> Result<Vec<Turn>> {
    let mut turns = collect(c, file, through, usize::MAX)?;
    // A long continuation can still be open at the first settled tick.
    // Only the rolling editor must wait for the physical split to settle.
    if let Some((start, _)) = c.playback_tail {
        turns.retain(|t| t.source != 1 || t.start != c.offset_ms + start);
    }
    Ok(turns)
}

fn collect(c: &Captions, file: &str, through: u64, limit: usize) -> Result<Vec<Turn>> {
    let mut turns = Vec::new();
    let mut ends = [0; 2];
    for (&(start, source), &(end, voiced)) in &c.spans {
        if start >= through || turns.len() >= limit {
            break;
        }
        if source > 1 || start < ends[source] || end < start {
            return Err(invalid());
        }
        ends[source] = end;
        if end > through || end == start {
            continue;
        }
        let Some(row) = c.turns.get(&(start, source)) else {
            continue;
        };
        if c.astra_checked.get(&row.turn_id) == Some(&(start, source, end))
            || c.astra_deferred.get(&row.turn_id) == Some(&(start, source, end))
        {
            continue;
        }
        let mut t = Turn {
            start: c.offset_ms + start,
            end: c.offset_ms + end,
            source,
            offset: c.offset_ms,
            file: file.into(),
            voiced,
            layer: Some(row.clone()),
            ..Default::default()
        };
        t.line = t.format_line(
            if source == 0 {
                c.mic_label(start)
            } else {
                "Rozmówcy"
            },
            row.visible(),
        );
        if eligible(&t) && current(c, &t) {
            turns.push(t);
        }
    }
    Ok(turns)
}

fn current(c: &Captions, t: &Turn) -> bool {
    let key = (t.start - t.offset, t.source);
    let end = t.end - t.offset;
    c.offset_ms == t.offset
        && c.spans.get(&key).is_some_and(|s| s.0 == end)
        && c.turns.get(&key) == t.layer.as_ref()
        && !c.filtered.contains_key(&key)
        && (t.source != 0
            || (c.mic_label(key.0) == "Ja"
                && !c
                    .mute
                    .exclusions(key.0, end)
                    .iter()
                    .any(|&(a, b)| a < end && b > key.0)))
}

// Prefer matching speech boundaries to text guesses. When Astra heard one
// continuous voice, keep a boundary only if its neighboring words still match.
fn align_parts(t: &Turn, reading: &Reading, words: &str) -> Option<Vec<SpeakerPart>> {
    let mut parts = t.layer.as_ref()?.dialogue.clone();
    if reading.parts.len() == parts.len()
        && parts
            .iter()
            .zip(&reading.parts)
            .skip(1)
            .all(|(old, new)| old.start.abs_diff(t.start + new.offset_ms) <= 250)
    {
        let last = parts.len() - 1;
        for (i, (p, new)) in parts.iter_mut().zip(&reading.parts).enumerate() {
            p.text.clone_from(&new.text);
            if i != last {
                p.text.push(' ');
            }
        }
        return Some(parts);
    }
    let tokens: Vec<_> = words.split_whitespace().map(Turn::edge_word).collect();
    let positions: Vec<_> = words
        .match_indices(|c: char| !c.is_whitespace())
        .filter_map(|(i, _)| (i == 0 || words[..i].ends_with(char::is_whitespace)).then_some(i))
        .collect();
    let mut from = 0;
    for i in 1..parts.len() {
        let left = Turn::edge_word(parts[i - 1].text.split_whitespace().next_back()?);
        let right = Turn::edge_word(parts[i].text.split_whitespace().next()?);
        if left.is_empty() || right.is_empty() {
            return None;
        }
        let mut matches = tokens
            .windows(2)
            .enumerate()
            .filter(|(_, pair)| pair[0] == left && pair[1] == right);
        let cut = positions[matches.next()?.0 + 1];
        if matches.next().is_some() || cut <= from {
            return None;
        }
        parts[i - 1].text = words[from..cut].into();
        from = cut;
    }
    parts.last_mut()?.text = words[from..].into();
    Some(parts)
}

// Wording can improve while the local timeline is still learning who spoke.
// Keep its identities and any existing split, even if Astra numbers differently.
pub(super) fn revise(t: &mut Turn, reading: Reading) -> Option<bool> {
    // apply_repair replaces the correction layer, including its vocabulary
    // provenance. Keep accepted vocabulary edits intact on both passes.
    if reading.parts.is_empty()
        || t.layer.as_ref().is_some_and(|r| {
            r.correction
                .iter()
                .chain(&r.memory_edits)
                .any(|e| e.vocabulary)
        })
    {
        return Some(false);
    }
    let words = reading
        .parts
        .iter()
        .map(|p| p.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if words == t.text() {
        return Some(false);
    }
    let mut candidate = t.clone();
    candidate.apply_repair(words);
    if let Some(r) = &mut candidate.layer {
        if !r.dialogue.is_empty() {
            r.reconcile_dialogue(&candidate.line);
            if r.dialogue.is_empty() {
                r.dialogue = align_parts(t, &reading, r.visible())?;
                if r.parts(&candidate.line).is_empty() {
                    return None;
                }
            }
        }
        if let Some(edit) = &mut r.correction {
            edit.reason = "astra".into();
        }
    }
    *t = candidate;
    Some(true)
}

fn merge(c: &mut Captions, dir: &Path, turns: Vec<Turn>, readings: Vec<Reading>) {
    let mut changed = false;
    for (mut t, reading) in turns.into_iter().zip(readings) {
        if !current(c, &t) {
            continue;
        }
        let key = (t.start - t.offset, t.source);
        let Some(id) = t.layer.as_ref().map(|r| r.turn_id) else {
            continue;
        };
        let span = (key.0, key.1, t.end - t.offset);
        let Some(updated) = revise(&mut t, reading) else {
            c.astra_deferred.insert(id, span);
            continue;
        };
        c.astra_checked.insert(id, span);
        if updated && let Some(row) = t.layer {
            c.turns.insert(key, row);
            changed = true;
        }
    }
    if changed {
        c.revision += 1;
        c.checkpoint(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, ReplyStream, costs, quality_check};
    use std::{
        sync::{Arc, Mutex},
        time::{Duration, Instant},
    };

    fn captions() -> Captions {
        let mut c = Captions::default();
        c.offset_ms = 50_000;
        for (start, word) in [(0, "one"), (5000, "two"), (14000, "three")] {
            c.lines.insert((start, 1), word.into());
            c.spans.insert((start, 1), (start + 1000, 800));
            c.turns
                .insert((start, 1), store::TranscriptTurn::new(start + 10, word));
        }
        c
    }

    fn reading(text: &str) -> Reading {
        Reading {
            id: 1,
            parts: vec![Part {
                speaker: 47,
                offset_ms: 0,
                text: text.into(),
            }],
        }
    }

    #[test]
    fn rolling_astra_recovers_after_a_transient_error_and_stops_on_quota() {
        let mut c = captions();
        let mut state = Recovery::default();
        for (now, due) in [(20000, 40000), (40000, 80000)] {
            state
                .record(now, &mut c, Err(Fault::Transient("busy".into())))
                .unwrap();
            assert_eq!(state.retry_at, due);
            assert!(c.warning().is_some());
        }
        let batch = snapshot(&c, "audio.wav", 80000).unwrap();
        assert_eq!(batch.len(), 3);
        let dir = tempfile::tempdir().unwrap();
        merge(
            &mut c,
            dir.path(),
            batch,
            vec![reading("one"), reading("two"), reading("three")],
        );
        state.record(80000, &mut c, Ok(true)).unwrap();
        assert_eq!(state.retry_at, 0);
        assert!(c.warning().is_none());
        assert!(snapshot(&c, "audio.wav", 100000).unwrap().is_empty());
        assert!(
            state
                .record(100000, &mut c, Err(Fault::Permanent("quota".into())))
                .is_err()
        );
    }

    #[tokio::test]
    async fn rolling_playback_waits_for_the_onset_owner() {
        let dir = tempfile::tempdir().unwrap();
        let feed = live::Feed::default();
        live::local_playback_tail(&feed, dir.path(), 6000, 14000, "Done.", vec![]);
        let offered = {
            let mut c = feed.lock().unwrap();
            assert_eq!(c.turns()[0].visible(), "Done.");
            assert_eq!(listener_snapshot(&c, "audio.wav").unwrap().len(), 1);
            let batch = snapshot(&c, "audio.wav", PERIOD - SETTLE).unwrap();
            let offered = batch.len();
            merge(&mut c, dir.path(), batch, vec![reading("Done. Wait")]);
            offered
        };
        live::local_final(
            &feed,
            dir.path(),
            1,
            13600..21500,
            "Wait wait.",
            true,
            vec![],
        );
        assert!(live::finish_transcript(&feed, dir.path()).await.is_none());
        let c = feed.lock().unwrap();
        let rows = store::load_turns(dir.path(), &c.transcript()).unwrap();
        assert_eq!(
            (offered, rows[0].visible(), rows[1].visible()),
            (0, "Done.", "Wait wait.")
        );
        let stable = snapshot(&c, "audio.wav", PERIOD - SETTLE).unwrap();
        assert_eq!(stable.len(), 1);
        assert_eq!(stable[0].end, 13600);
    }

    #[test]
    fn rolling_astra_waits_for_stable_audio_and_respects_new_edits() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = captions();
        let batch = snapshot(&c, "audio-2.wav", PERIOD - SETTLE).unwrap();
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0].start, 50_000);
        c.turns.get_mut(&(5000, 1)).unwrap().manual_edit = Some("edited".into());
        c.corrections.insert(0, "Ada".into());
        merge(
            &mut c,
            dir.path(),
            batch,
            vec![reading("won"), reading("too")],
        );
        let row = &c.turns[&(0, 1)];
        assert_eq!(
            (&*row.raw_text, row.visible(), row.turn_id),
            ("one", "won", 10)
        );
        assert!(c.transcript().contains("Ada · won"));
        assert_eq!(c.turns[&(5000, 1)].visible(), "edited");
        assert_eq!(c.astra_checked.len(), 1);
        let next = snapshot(&c, "audio-2.wav", 40_000).unwrap();
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].text(), "three");
        c.spans.insert((14000, 1), (15500, 1100));
        merge(&mut c, dir.path(), next, vec![reading("tree")]);
        assert_eq!(c.turns[&(14000, 1)].visible(), "three");
        let mut stale = store::TranscriptTurn::new(10, "one");
        stale.correction = c.turns[&(0, 1)].correction.clone();
        stale.correction.as_mut().unwrap().source = "memory".into();
        c.correct_words(dir.path(), &[stale]).unwrap();
        assert_eq!(c.turns[&(0, 1)].visible(), "won");
    }

    #[test]
    fn rolling_astra_invalid_microphone_window_leaves_computer_audio_eligible() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = captions();
        c.turns.insert((0, 0), store::TranscriptTurn::new(1, "mic"));
        c.lines.insert((0, 0), "mic".into());
        c.spans.insert((0, 0), (1000, 800));
        let turns = snapshot(&c, "audio.wav", 4000).unwrap();
        let batches = windows(&turns, "audio.wav").unwrap();
        assert_eq!(batches.len(), 2);
        for batch in batches {
            let t = turns[batch[0]].clone();
            let reply = if t.source == 0 {
                r#"{"turns":[]}"#
            } else {
                r#"{"turns":[{"id":1,"parts":[{"speaker":1,"offset_ms":0,"text":"won"}]}]}"#
            };
            match decode(reply, &[[1, 0, 1000]]) {
                Ok(readings) => merge(&mut c, dir.path(), vec![t], readings),
                Err(_) => defer(&mut c, &[t]),
            }
        }
        assert_eq!(c.turns[&(0, 1)].visible(), "won");
        assert!(c.astra_deferred.contains_key(&1));
        assert!(!c.astra_checked.contains_key(&1));
        assert!(snapshot(&c, "audio.wav", 4000).unwrap().is_empty());
    }

    #[test]
    fn rolling_astra_preserves_accepted_vocabulary_and_sends_spelling_hints() {
        let (prompt, _) = astra_api::instructions(&[], &[], &[], &["Minuta".into()]);
        assert!(prompt.contains(r#""spelling_hints":["Minuta"]"#));
        let mut t = snapshot(&captions(), "audio.wav", 4000).unwrap().remove(0);
        t.apply_repair("Minuta".into());
        t.layer
            .as_mut()
            .unwrap()
            .correction
            .as_mut()
            .unwrap()
            .vocabulary = true;
        assert_eq!(revise(&mut t, reading("minute")), Some(false));
        assert_eq!(t.text(), "Minuta");
        let r = t.layer.as_mut().unwrap();
        r.memory_edits.push(r.correction.take().unwrap());
        assert_eq!(revise(&mut t, reading("minute")), Some(false));
        assert_eq!(t.text(), "Minuta");
    }

    #[test]
    fn rolling_astra_preserves_local_speaker_boundaries() {
        let mut c = captions();
        let r = c.turns.get_mut(&(0, 1)).unwrap();
        r.raw_text = "one two".into();
        r.display_text = r.raw_text.clone();
        r.dialogue = vec![
            SpeakerPart {
                start: 50000,
                speaker: "Speaker 1 (?)".into(),
                text: "one ".into(),
            },
            SpeakerPart {
                start: 50500,
                speaker: "Speaker 2 (?)".into(),
                text: "two".into(),
            },
        ];
        let mut t = snapshot(&c, "audio.wav", 4000).unwrap().remove(0);
        assert_eq!(revise(&mut t, reading("changed both")), None);
        let dir = tempfile::tempdir().unwrap();
        merge(
            &mut c,
            dir.path(),
            vec![t.clone()],
            vec![reading("changed both")],
        );
        assert!(c.astra_checked.is_empty());
        assert!(snapshot(&c, "audio.wav", 4000).unwrap().is_empty());
        let mut formatted = t.clone();
        assert_eq!(revise(&mut formatted, reading("One! Two?")), Some(true));
        assert_eq!(formatted.layer.unwrap().dialogue[1].text, "Two?");
        let mut aligned = t.clone();
        let mut both = reading("won");
        both.parts.push(Part {
            speaker: 7,
            offset_ms: 510,
            text: "too".into(),
        });
        assert_eq!(revise(&mut aligned, both), Some(true));
        assert_eq!(aligned.layer.unwrap().dialogue[0].text, "won ");
        assert_eq!(revise(&mut t, reading("one too")), Some(true));
        let parts = &t.layer.as_ref().unwrap().dialogue;
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[1].speaker, "Speaker 2 (?)");
        assert_eq!(parts[1].start, 50500);
        assert_eq!(parts[1].text, "too");
    }

    #[tokio::test]
    async fn rolling_astra_drain_cancels_stalled_work_and_allows_stop() {
        let (clock, _rx) = watch::channel(0);
        let worker = tokio::spawn(std::future::pending());
        let handle = worker.abort_handle();
        Rolling { clock, worker }
            .drain(Duration::from_millis(5))
            .await
            .unwrap();
        assert!(handle.is_finished());
    }

    #[tokio::test]
    async fn rolling_lane_follows_unchecked_speech_until_the_worker_stops() {
        let (clock, _rx) = watch::channel(0);
        let lane = Rolling {
            clock,
            worker: tokio::spawn(std::future::pending()),
        };
        let mut c = captions();
        let start = |c: &Captions, ms| lane.lane(c, "audio-2.wav", ms);
        assert_eq!(start(&c, 0), Some(None));
        assert_eq!(start(&c, 40_000), Some(Some(50_000)));
        let dir = tempfile::tempdir().unwrap();
        let batch = snapshot(&c, "audio-2.wav", PERIOD - SETTLE).unwrap();
        let readings = vec![reading("one"), reading("two")];
        merge(&mut c, dir.path(), batch, readings);
        assert_eq!(start(&c, 10_000), Some(None));
        assert_eq!(start(&c, 40_000), Some(Some(64_000)));
        lane.worker.abort();
        while !lane.worker.is_finished() {
            tokio::task::yield_now().await;
        }
        assert_eq!(start(&c, 40_000), None);
    }

    #[tokio::test]
    async fn rolling_astra_coalesces_ticks_and_skips_an_already_checked_tail() {
        let (clock, mut rx) = watch::channel(0u64);
        let worker = Rolling {
            clock,
            worker: tokio::spawn(async { Ok(()) }),
        };
        worker.tick(19999);
        assert!(!rx.has_changed().unwrap());
        worker.tick(20000);
        worker.tick(40000);
        worker.tick(60000);
        assert_eq!(*rx.borrow_and_update(), 60000);
        assert!(!rx.has_changed().unwrap());
        worker.finish().await.unwrap();
        let mut archive = Archive {
            latest: "audio.wav".into(),
            ..Default::default()
        };
        archive.sheet.turns = snapshot(&captions(), "audio.wav", 60000).unwrap();
        for t in &mut archive.sheet.turns {
            t.live_checked = true;
        }
        archive
            .transcribe_astra(
                Path::new("."),
                &serde_json::from_value(serde_json::json!({
                    "model":"gpt-live-transcribe","account":"personal","languages":[],
                    "delay":"low","keywords":[],"context":""
                }))
                .unwrap(),
                AstraPass::Automatic(AstraBackend::Rolling),
                |_, _| panic!(),
                |_| panic!(),
                &mut false,
            )
            .await
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    #[ignore = "Uses Codex plan audio on a temporary live replay at real recording speed"]
    async fn rolling_astra_replay() {
        let src = PathBuf::from(std::env::var_os("MINUTA_COMMENTARY").unwrap());
        let original = Archive::replay_before_repairs(&src);
        let meeting = store::read(&src).unwrap();
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(&meeting.id);
        fs::create_dir(&dir).unwrap();
        store::save(&dir, &meeting).unwrap();
        let file = "audio.wav";
        let mut writer = hound::WavWriter::create(dir.join(file), crate::audio::SPEC).unwrap();
        let mut audio = recording::replay(&src.join("audio.flac"));
        let feed = live::Feed::default();
        let mut report = costs::Report::new(&original.model);
        report.audio([0, meeting.duration]);
        let saved = Arc::new(Mutex::new(report));
        let charges = saved.clone();
        let start = Instant::now();
        let settings: Settings = serde_json::from_value(serde_json::json!({
            "model":original.model, "account":"personal", "languages":original.languages,
            "delay":"low", "keywords":[], "context":""
        }))
        .unwrap();
        let worker = Rolling::start(
            feed.clone(),
            dir.clone(),
            file.into(),
            watch::channel(settings.clone()).1,
            move |usage| {
                println!(
                    "Codex response {:.1}s input {} output {}",
                    start.elapsed().as_secs_f32(),
                    usage.input,
                    usage.output
                );
                charges.lock().unwrap().rolling_astra(usage);
                Ok(())
            },
        );
        let mut turns = original.sheet.turns.iter().peekable();
        let mut ms = 0;
        let mut prior = 0;
        let mut before_stop = 0;
        while ms < meeting.duration {
            ms = (ms + 1000).min(meeting.duration);
            tokio::time::sleep_until((start + Duration::from_millis(ms)).into()).await;
            let count = if ms == meeting.duration {
                usize::MAX
            } else {
                48_000
            };
            for sample in audio.by_ref().take(count) {
                writer.write_sample(sample).unwrap();
            }
            if ms.is_multiple_of(5000) {
                writer.flush().unwrap();
            }
            {
                let mut c = feed.lock().unwrap();
                while turns
                    .peek()
                    .is_some_and(|t| t.end + 1000 <= ms || ms == meeting.duration)
                {
                    let t = turns.next().unwrap();
                    let key = (t.start, t.source);
                    c.spans.insert(key, (t.end, t.voiced));
                    if let Some(row) = &t.layer {
                        let raw = store::TranscriptTurn::new(row.turn_id, &row.raw_text);
                        c.lines.insert(key, row.raw_text.clone());
                        c.turns.insert(key, raw);
                        if t.source == 1 {
                            c.corrections.insert(t.start, t.speaker().to_owned());
                        }
                    }
                }
                let checked = c.astra_checked.len();
                if checked != prior {
                    before_stop = checked;
                    println!(
                        "At {ms} ms checked {checked} of {} committed rows",
                        c.turns.len()
                    );
                    prior = checked;
                }
            }
            worker.tick(ms);
        }
        let stopped = Instant::now();
        writer.finalize().unwrap();
        worker.finish().await.unwrap();
        assert!(before_stop > 0);
        let (text, rows, checked) = {
            let mut c = feed.lock().unwrap();
            c.checkpoint(&dir);
            c.flush(&dir).unwrap();
            super::super::super::capture(&dir, &c, file, &settings).unwrap();
            (c.transcript(), c.turns(), c.astra_checked.len())
        };
        let report = saved.lock().unwrap().clone();
        report.save(&dir).unwrap();
        store::export(&dir).unwrap();
        let baseline = Archive::load(&dir, &text, meeting.duration, &meeting.language).unwrap();
        assert_eq!(
            baseline
                .sheet
                .turns
                .iter()
                .filter(|t| t.live_checked)
                .count(),
            checked
        );
        let app = App {
            root: root.path().into(),
            launched: Instant::now(),
            echo: crate::audio::echo_control(true),
            preload: Default::default(),
            cohere: Default::default(),
            probe: Default::default(),
            recording: Default::default(),
            processing: Default::default(),
            billing: Default::default(),
            question: Default::default(),
        };
        let result = quality_check(
            &app,
            meeting.id.clone(),
            text.clone(),
            Action::Astra {
                backend: AstraBackend::Rolling,
                settings,
                checks: Default::default(),
                fallback_repair: false,
            },
            None,
            false,
            ReplyStream::new(std::sync::mpsc::channel().0),
        )
        .await
        .unwrap();
        assert!(result["warning"].is_null(), "{}", result["warning"]);
        let doc = store::document(&dir).unwrap();
        for row in &rows {
            let after = doc.turns.iter().find(|r| r.turn_id == row.turn_id).unwrap();
            assert_eq!(after.raw_text, row.raw_text);
            if feed
                .lock()
                .unwrap()
                .astra_checked
                .contains_key(&row.turn_id)
            {
                assert_eq!(after.visible(), row.visible());
            }
        }
        let bill = serde_json::to_value(doc.costs.unwrap()).unwrap();
        assert!(bill["astra"].is_null());
        assert_eq!(bill["repair_ms"], 0);
        assert!(bill["astra_plan"]["plan_calls"].as_u64().unwrap() > 0);
        println!(
            "{} checked before Stop {before_stop}, with drain {checked}, rows {}, after Stop {:.2}s, plan {}",
            meeting.id,
            rows.len(),
            stopped.elapsed().as_secs_f32(),
            bill["astra_plan"]
        );
        if let Some(out) = std::env::var_os("MINUTA_ASTRA_RESULT") {
            use std::io::Write;
            fs::File::create_new(out)
                .unwrap()
                .write_all(doc.transcript.as_bytes())
                .unwrap();
        }
    }
}
