//! Optional local speaker labels for the computer channel. The worker receives
//! PCM and recording-clock timestamps, independently of transcription.
use crate::{audio::Packet, live::Feed};
use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::mpsc,
    task::JoinSet,
    time::timeout,
};

mod evidence;
mod nemotron;
mod turns;
pub use nemotron::{VoiceTrack, WordLabels, align, enhanced, timed_available};
pub use turns::Preload;
pub(crate) use turns::TimedVotes;

fn legacy() -> Option<PathBuf> {
    let path = crate::runtime_dir("pyannote")?;
    ["env/Scripts/python.exe", "model.onnx", "embedding.onnx"]
        .iter()
        .all(|file| path.join(file).is_file())
        .then_some(path)
}

pub fn installed() -> bool {
    enhanced() || legacy().is_some()
}

// Ordered non-overlapping intervals. ID zero represents overlap or uncertainty.
type Span = (u64, u64, usize);

#[derive(Default)]
pub struct Timeline {
    pub status: Option<&'static str>,
    pub deferred: bool,
    pub revision: u64,
    pub count: usize,
    pub(crate) separate: bool,
    offset: u64,
    through: u64,
    active_since: u64,
    spans: Vec<Span>,
    previous: Option<Rescore>,
}

pub(crate) fn reusable(c: &crate::live::Captions, end: u64) -> bool {
    c.voices.complete_through(end) && !turns::needs_split(c)
}

impl Timeline {
    pub(crate) fn voice_offset(&self) -> u64 {
        self.offset
    }

    pub(crate) fn complete_through(&self, end: u64) -> bool {
        self.separate
            && self.status == Some("ready")
            && !self.deferred
            && self.count > 0
            && self.through >= end
    }

    pub fn last_number(&self) -> u64 {
        self.offset + self.count as u64
    }

    pub fn resume(prefix: &str) -> Self {
        // A new worker has fresh centroids. Avoid reusing previous labels.
        let offset = prefix
            .lines()
            .filter_map(|line| {
                let (_, rest) = line.split_once("] ")?;
                let (speaker, _) = rest.split_once(" · ")?;
                let name = speaker.strip_suffix(" (?)")?;
                name.strip_prefix("Speaker ")
                    .or_else(|| name.strip_prefix("Mówca "))?
                    .parse::<u32>()
                    .ok()
            })
            .max()
            .unwrap_or_default();
        Self {
            offset: offset.into(),
            ..Self::default()
        }
    }

    pub fn reserve_labels(&mut self, retained: &str) {
        self.offset = Self::resume(retained).offset;
    }

    fn durations(&self, start: u64, end: u64) -> Option<[u64; 65]> {
        if end > self.through || end <= start {
            return None;
        }
        let first = self.spans.partition_point(|&(_, b, _)| b <= start);
        let mut totals = [0_u64; 65];
        for &(a, b, id) in self.spans[first..].iter().take_while(|&&(a, _, _)| a < end) {
            totals[id] += b.min(end) - a.max(start);
        }
        Some(totals)
    }

    fn name(&self, id: usize) -> String {
        format!(
            "{} {} (?)",
            crate::i18n::tr("Speaker", "Mówca"),
            self.offset + id as u64
        )
    }

    /// The latest stable voice, independent of the transcriber's turn boundaries.
    /// A pause, stale inference, silence or overlap must not pin the last speaker.
    pub fn current(&self, now: u64) -> Option<(u64, String)> {
        let &(_, end, id) = self.spans.last()?;
        // pyannote emits every two seconds with one second of right context.
        let expiry = if self.separate { 2000 } else { 4000 };
        if self.status != Some("ready")
            || id == 0
            || self.through - end > 240
            || now.saturating_sub(end) > expiry
        {
            return None;
        }
        let mut from = end;
        for &(a, b, voice) in self.spans.iter().rev() {
            if b != from || voice != id {
                break;
            }
            from = a;
            if end.saturating_sub(from.max(self.active_since)) >= 320 {
                return Some((end - 1, self.name(id)));
            }
        }
        None
    }

    pub fn resumed(&mut self, elapsed: u64) {
        self.active_since = elapsed.max(self.through);
    }

    pub fn draft(&self, start: u64, end: u64) -> Option<String> {
        self.label(start, end.min(self.through))
    }

    // Display only. The final pass attributes individual words after Stop.
    pub fn mixed(&self, start: u64, end: u64) -> Option<String> {
        if !self.separate {
            return None;
        }
        let totals = self.durations(start, end)?;
        let ids: Vec<_> = totals
            .iter()
            .enumerate()
            .skip(1)
            .filter(|&(_, &ms)| ms >= 320)
            .map(|(id, _)| (self.offset + id as u64).to_string())
            .collect();
        (ids.len() > 1).then(|| {
            format!(
                "{} {} (?)",
                crate::i18n::tr("Speakers", "Mówcy"),
                ids.join(" + ")
            )
        })
    }

    pub fn number(&self, start: u64, end: u64) -> Option<u64> {
        let totals = self.durations(start, end)?;
        let voiced = totals.iter().sum::<u64>();
        let (id, &best) = totals.iter().enumerate().skip(1).max_by_key(|(_, n)| *n)?;
        // One label per transcription turn. Keep mixed or short turns generic.
        if best < 550
            || best * 10 < voiced * 7
            || self.separate && totals.iter().skip(1).filter(|&&ms| ms >= 320).count() > 1
        {
            return None;
        }
        Some(self.offset + id as u64)
    }

    pub fn label(&self, start: u64, end: u64) -> Option<String> {
        self.number(start, end)
            .map(|id| self.name((id - self.offset) as usize))
    }

    pub fn numbers(&self) -> impl Iterator<Item = u64> + '_ {
        (1..=self.count as u64).map(|n| n + self.offset)
    }

    pub(crate) fn extend(&mut self, through: u64, spans: Vec<Span>) -> io::Result<()> {
        let mut last = self.through;
        if through <= last {
            return Err(io::ErrorKind::InvalidData.into());
        }
        for &(start, end, id) in &spans {
            if start < last || end <= start || end > through || id > 64 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            last = end;
        }
        for span in spans {
            self.count = self.count.max(span.2);
            self.spans.push(span);
        }
        self.through = through;
        Ok(())
    }
}

pub async fn full_track(
    files: &[(u64, PathBuf)],
    mut progress: impl FnMut(usize, usize),
) -> crate::store::Result<Timeline> {
    use crate::i18n::tr;
    let root = legacy().ok_or(tr(
        "Speaker detection is unavailable.",
        "Wykrywanie mówców jest niedostępne.",
    ))?;
    let failed = tr(
        "Speaker analysis failed. The transcript is unchanged.",
        "Analiza mówców nie powiodła się. Transkrypcja pozostała bez zmian.",
    );
    let mut cmd = Command::new(root.join("env/Scripts/python.exe"));
    cmd.current_dir(&root)
        .args(["-I", "-B", "-u", "-c", include_str!("voices.py"), "--full"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let mut child = cmd.spawn().map_err(|_| failed)?;
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut timeline = Timeline::default();
    let mut last = 0u64;
    let mut spans_by_file = Vec::new();
    for (i, (offset, path)) in files.iter().enumerate() {
        let length = crate::recording::duration_ms(path)?;
        let base = last;
        spans_by_file.push((base, length, *offset));
        if length == 0 {
            return Err(failed.into());
        }
        let mut start = 0;
        while start < length {
            let ms = (length - start).min(30000);
            let audio = crate::recording::computer_clip(path, start, ms)?;
            let mut buf = Vec::with_capacity(2408 * 600);
            for (j, chunk) in audio.chunks(1200).enumerate() {
                let at = base.checked_add(start + j as u64 * 50).ok_or(failed)?;
                buf.extend_from_slice(&at.to_le_bytes());
                for sample in chunk {
                    buf.extend_from_slice(&sample.to_le_bytes());
                }
                buf.resize(buf.len() + 2 * (1200 - chunk.len()), 0);
                last = at.checked_add(50).ok_or(failed)?;
            }
            timeout(Duration::from_secs(120), input.write_all(&buf))
                .await
                .map_err(|_| failed)?
                .map_err(|_| failed)?;
            start += ms;
            progress(i * 100 + (start * 100 / length) as usize, files.len() * 100);
        }
    }
    drop(input);
    timeout(Duration::from_secs(180), async {
        if output.next_line().await?.as_deref() != Some("ready") {
            return Err(io::ErrorKind::InvalidData.into());
        }
        while let Some(line) = output.next_line().await? {
            let (through, spans) = serde_json::from_str::<(u64, Vec<Span>)>(&line)?;
            timeline.extend(through, spans)?;
        }
        if !child.wait().await?.success() || timeline.through != last || last == 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok::<_, io::Error>(())
    })
    .await
    .map_err(|_| failed)?
    .map_err(|_| failed)?;
    let mut mapped = Timeline::default();
    for (base, len, offset) in spans_by_file {
        let end = offset.checked_add(len).ok_or(failed)?;
        let spans = timeline
            .spans
            .iter()
            .filter_map(|&(a, b, id)| {
                let start = a.max(base);
                let stop = b.min(base + len);
                (start < stop).then(|| (offset + (start - base), offset + (stop - base), id))
            })
            .collect();
        mapped.extend(end, spans).map_err(|_| failed)?;
    }
    Ok(mapped)
}

// The same model invocation scores recent audio again. Compare consecutive
// windows over speech, not the pre-roll and trailing silence of an ASR turn.
#[derive(serde::Deserialize)]
struct Rescore(u64, Vec<i8>);

impl Rescore {
    fn voice(&self, spans: &[Span]) -> Option<usize> {
        let start = spans.first()?.0.checked_sub(self.0)?;
        let end = spans.last()?.1.checked_sub(self.0)?;
        let frames = self
            .1
            .get((start / 80) as usize..end.div_ceil(80) as usize)?;
        let voice = *frames.iter().find(|&&id| id != 0)?;
        if !(1..=8).contains(&voice)
            || frames.iter().rfind(|&&id| id != 0) != Some(&voice)
            || frames.iter().any(|&id| id > 0 && id != voice)
        {
            return None;
        }
        let mixed = spans.iter().any(|&(_, _, id)| id == voice as usize);
        // A breath inside a question contributes neither votes nor duration.
        let (mut speech, mut exclusive) = (0, 0);
        for &(a, b, original) in spans {
            let (a, b) = (a - self.0, b - self.0);
            speech += b - a;
            for i in a / 80..b.div_ceil(80) {
                if self.1[i as usize] == voice {
                    exclusive += b.min(i * 80 + 80) - a.max(i * 80);
                } else if mixed
                    && self.1[i as usize] < 0
                    && original != 0
                    && original != voice as usize
                {
                    // Overlap cannot disprove another speaker. A brief silence
                    // only reduces the overall coverage checked below.
                    return None;
                }
            }
        }
        (exclusive >= 1600 && exclusive * 100 >= speech * 85 && speech - exclusive <= 640)
            .then_some(voice as usize)
    }
}

// Legacy pyannote emits only the through time and new spans.
#[derive(serde::Deserialize)]
struct Update(u64, Vec<Span>, #[serde(default)] Option<Rescore>);

fn revise(c: &mut crate::live::Captions, previous: &Rescore, current: &Rescore) -> bool {
    if !c.voices.separate || c.assigned.is_some() {
        return false;
    }
    let mut changed = false;
    let recent = current.0.saturating_sub(30_000);
    for (&(start, source), &(end, _)) in c.spans.range((recent, 0)..) {
        if source != 1 || end <= start || end > c.voices.through || end <= current.0 {
            continue;
        }
        let spans = &c.voices.spans;
        let from = spans.partition_point(|&(_, stop, _)| stop <= start);
        let to = spans.partition_point(|&(begin, _, _)| begin < end);
        let region = &spans[from..to];
        let Some(voice) = current.voice(region) else {
            continue;
        };
        if !region.iter().any(|&(_, _, id)| id != 0 && id != voice)
            || region.iter().any(|&(s, e, _)| s < start || e > end)
            || previous.voice(region) != Some(voice)
            || !c.can_revise_voice(start)
        {
            continue;
        }
        for (_, _, id) in &mut c.voices.spans[from..to] {
            if *id != 0 {
                *id = voice;
            }
        }
        if let Some(row) = c.turns.get_mut(&(start, 1)) {
            row.dialogue.clear();
        }
        c.voices.count = c.voices.count.max(voice);
        changed = true;
    }
    changed
}

#[cfg(test)]
pub(crate) fn rescore_twice(c: &mut crate::live::Captions, frames: Vec<i8>) -> bool {
    let scores = Rescore(0, frames);
    revise(c, &scores, &scores)
}

fn apply_update(
    feed: &Feed,
    dir: &Path,
    Update(through, spans, revisions): Update,
) -> io::Result<()> {
    let mut c = feed.lock().unwrap();
    let prior = c.voices.through;
    c.voices.extend(through, spans)?;
    let prior_scores = c.voices.previous.take();
    let revised = prior_scores
        .as_ref()
        .zip(revisions.as_ref())
        .is_some_and(|(previous, current)| revise(&mut c, previous, current));
    c.voices.previous = revisions;
    // A provider can finish before or after diarization. Late captions look
    // up their own interval during normal rendering. Refresh earlier ones now.
    if revised
        || c.lines.keys().any(|&(ms, src)| {
            src == 1
                && c.spans.get(&(ms, src)).is_some_and(|&(end, _)| {
                    end > prior
                        && end <= through
                        && c.assigned.is_none()
                        && !c.corrections.contains_key(&ms)
                        && (c.voices.label(ms, end).is_some() || c.voices.mixed(ms, end).is_some())
                })
        })
    {
        c.voices.revision += 1;
        c.checkpoint(dir);
    }
    Ok(())
}

pub struct Worker {
    tx: mpsc::Sender<(u64, Vec<i16>)>,
    task: JoinSet<io::Result<()>>,
    turns: Option<turns::Aligner>,
    missed: bool,
}

impl Worker {
    pub fn start(feed: &Feed, dir: &Path, timed: bool) -> Self {
        let (tx, rx) = mpsc::channel(160);
        let mut task = JoinSet::new();
        let cohere = {
            let mut c = feed.lock().unwrap();
            c.voices.status = Some("starting");
            c.cohere_words.is_some()
        };
        let runtime = if cohere {
            nemotron::timed_runtime()
        } else {
            nemotron::runtime()
        };
        let turns = if timed {
            runtime
                .clone()
                .map(|root| turns::Aligner::start(root, feed, dir))
        } else {
            None
        };
        let (feed, dir) = (feed.clone(), dir.to_owned());
        task.spawn(async move {
            let result = run(runtime.or_else(legacy), rx, &feed, &dir).await;
            if let Err(error) = &result {
                failed(&feed, &dir, error.kind());
            }
            result
        });
        Self {
            tx,
            task,
            turns,
            missed: false,
        }
    }

    pub fn offer(&mut self, p: &Packet) {
        if p.source == 1 && !self.tx.is_closed() {
            // If inference falls behind, skip these frames only in the worker.
            // Absolute timestamps reset its window at the next discontinuity.
            if self.tx.try_send((p.ms, p.pcm.clone())).is_err() {
                self.missed = true;
            } else if let Some(worker) = &self.turns {
                worker.offer(p);
            }
        }
    }

    pub async fn finish(mut self, feed: &Feed, dir: &Path) {
        drop(self.tx);
        if let Some(worker) = self.turns.take() {
            worker.finish().await;
        }
        if self.missed {
            feed.lock().unwrap().voices.deferred = true;
        }
        // Drain concurrently with transcription. Include the eight seconds
        // of queued audio and allow extra time for the final model pass.
        match timeout(Duration::from_secs(12), self.task.join_next()).await {
            Ok(Some(Ok(_))) => (),
            Err(_) => {
                self.task.shutdown().await;
                feed.lock().unwrap().voices.deferred = true;
                crate::diagnostics::speech(
                    dir,
                    "voices_incomplete",
                    1,
                    feed.lock().unwrap().voices.through,
                    false,
                );
            }
            _ => failed(feed, dir, io::ErrorKind::Other),
        }
    }
}

fn failed(feed: &Feed, dir: &Path, kind: io::ErrorKind) {
    let mut c = feed.lock().unwrap();
    let event = match kind {
        io::ErrorKind::NotFound => "voices_runtime_missing",
        io::ErrorKind::TimedOut => "voices_start_timeout",
        io::ErrorKind::Unsupported => "voices_import_failed",
        io::ErrorKind::InvalidInput => "voices_model_failed",
        _ if c.voices.status == Some("ready") => "voices_inference_failed",
        _ => "voices_start_failed",
    };
    c.voices.status = Some("failed");
    crate::diagnostics::speech(dir, event, 1, c.voices.through, false);
}

async fn run(
    root: Option<PathBuf>,
    mut rx: mpsc::Receiver<(u64, Vec<i16>)>,
    feed: &Feed,
    dir: &Path,
) -> io::Result<()> {
    let root = root.ok_or(io::ErrorKind::NotFound)?;
    let mut cmd = Command::new(root.join("env/Scripts/python.exe"));
    let worker = if root.join("sortformer.onnx").is_file() {
        include_str!("nemotron.py")
    } else {
        include_str!("voices.py")
    };
    cmd.current_dir(&root)
        .args(["-I", "-B", "-u", "-c", worker])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let mut child = cmd.spawn()?;
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let ready = timeout(Duration::from_secs(45), output.next_line()).await??;
    match ready.as_deref().map(str::trim) {
        Some("ready") => (),
        Some("imports") => return Err(io::ErrorKind::Unsupported.into()),
        Some("models") => return Err(io::ErrorKind::InvalidInput.into()),
        _ => return Err(io::ErrorKind::InvalidData.into()),
    }
    {
        let mut captions = feed.lock().unwrap();
        captions.voices.status = Some("ready");
        captions.voices.separate = root.join("sortformer.onnx").is_file();
    }
    crate::diagnostics::speech(dir, "voices_ready", 1, 0, false);
    let writer = async move {
        let mut active = false;
        loop {
            let mut frame = [0_u8; 2408];
            match timeout(Duration::from_millis(850), rx.recv()).await {
                Ok(None) => break,
                Ok(Some((ms, pcm))) => {
                    frame[..8].copy_from_slice(&ms.to_le_bytes());
                    for (dst, sample) in frame[8..].as_chunks_mut::<2>().0.iter_mut().zip(pcm) {
                        dst.copy_from_slice(&sample.to_le_bytes());
                    }
                    active = true;
                }
                Err(_) if active => {
                    frame[..8].copy_from_slice(&u64::MAX.to_le_bytes());
                    active = false;
                }
                Err(_) => continue,
            }
            // Only the worker waits on pipe backpressure. Cancelling a partial
            // frame would corrupt the stream. Stop bounds the entire drain.
            input.write_all(&frame).await?;
        }
        input.shutdown().await
    };
    let reader = async {
        while let Some(line) = output.next_line().await? {
            apply_update(feed, dir, serde_json::from_str(&line)?)?;
        }
        if !child.wait().await?.success() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok::<_, io::Error>(())
    };
    tokio::try_join!(writer, reader)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::{self, Captions};

    #[test]
    fn fast_stop_uses_only_complete_live_speaker_results() {
        let mut t = Timeline {
            separate: true,
            status: Some("ready"),
            ..Default::default()
        };
        t.extend(1000, vec![(0, 900, 1)]).unwrap();
        assert!(t.complete_through(1000));
        assert!(!t.complete_through(1050));
        t.deferred = true;
        assert!(!t.complete_through(1000));
        t.deferred = false;
        t.status = Some("failed");
        assert!(!t.complete_through(1000));
    }
    fn apply(feed: &Feed, dir: &Path, through: u64, spans: Vec<Span>) -> io::Result<()> {
        apply_update(feed, dir, Update(through, spans, None))
    }

    #[test]
    fn late_phrase_replaces_one_whole_voice_and_refreshes_transcript() {
        let feed = Feed::default();
        let dir = tempfile::tempdir().unwrap();
        {
            let mut c = feed.lock().unwrap();
            c.voices.separate = true;
            c.spans.insert((1000, 1), (5000, 0));
            c.spans.insert((5000, 1), (8000, 0));
        }
        live::complete(&feed, dir.path(), 1, 1000, "A question").unwrap();
        live::complete(&feed, dir.path(), 1, 5000, "An answer").unwrap();
        let first = serde_json::from_str(
            "[8000,[[1200,3000,1],[3000,4800,1],[5100,6400,1],[6500,8000,2]]]",
        )
        .unwrap();
        apply_update(&feed, dir.path(), first).unwrap();
        let mut labels = vec![2; 100];
        labels[64..80].fill(1);
        for at in [9500, 10200] {
            apply_update(
                &feed,
                dir.path(),
                Update(at, vec![], Some(Rescore(0, labels.clone()))),
            )
            .unwrap();
            if at == 9500 {
                assert_eq!(feed.lock().unwrap().voices.number(1000, 5000), Some(1));
            }
        }
        let mut c = feed.lock().unwrap();
        assert_eq!(c.voices.number(1000, 5000), Some(2));
        assert!(c.voices.mixed(5000, 8000).is_some());
        assert!(
            std::fs::read_to_string(dir.path().join("transcript.txt"))
                .unwrap()
                .contains(" 2 (?) · A question")
        );
        let tail = Rescore(3500, vec![1; 20]);
        assert!(!revise(&mut c, &tail, &tail));
        c.corrections.insert(1000, "Ada".into());
        let first = Rescore(0, vec![1; 60]);
        assert!(!revise(&mut c, &first, &first));
    }

    #[test]
    fn late_phrase_handles_pauses_and_padded_or_delayed_final() {
        for (silence, padding) in [(1, 600), (2, 650), (5, 850), (5, 1800)] {
            let mut c = Captions::default();
            c.voices.separate = true;
            let end = 4800 + padding;
            c.spans.insert((0, 1), (end, 0));
            c.voices
                .extend(8000, vec![(160, 2240, 1), (2240 + silence * 80, 4800, 1)])
                .unwrap();
            let mut labels = vec![2; 60];
            labels[28..28 + silence as usize].fill(0);
            let result = Rescore(0, labels);
            assert!(revise(&mut c, &result, &result));
            assert_eq!(c.voices.number(0, end), Some(2));
        }
    }

    #[test]
    fn late_phrase_preserves_global_names_without_pinning_the_turn() {
        let dir = tempfile::tempdir().unwrap();
        let feed = Feed::default();
        live::complete(&feed, dir.path(), 1, 0, "Answer").unwrap();
        live::complete(&feed, dir.path(), 1, 3000, "Question").unwrap();
        let mut c = feed.lock().unwrap();
        c.voices.separate = true;
        c.spans.insert((0, 1), (3000, 0));
        c.spans.insert((3000, 1), (6000, 0));
        c.voices
            .extend(7000, vec![(0, 2800, 1), (3200, 5800, 1)])
            .unwrap();
        c.name_voice(dir.path(), 1, "Ada").unwrap();
        assert!(c.transcript().ends_with("Ada · Question"));
        let scores = Rescore(3200, vec![2; 40]);
        assert!(revise(&mut c, &scores, &scores));
        assert!(c.transcript().contains("Ada · Answer"));
        assert!(c.transcript().ends_with(" 2 (?) · Question"));
    }

    #[test]
    fn late_phrase_corrects_an_automatic_split_but_preserves_names() {
        let dir = tempfile::tempdir().unwrap();
        let feed = Feed::default();
        live::complete(&feed, dir.path(), 1, 0, "Two words").unwrap();
        let mut c = feed.lock().unwrap();
        c.voices.separate = true;
        c.spans.insert((0, 1), (4000, 0));
        c.voices
            .extend(5000, vec![(0, 1000, 1), (1000, 4000, 2)])
            .unwrap();
        let id = c.turns()[0].turn_id;
        let parts =
            crate::quality::dialogue::speaker_parts("Two words", vec![(0, 1), (1000, 2)], 0);
        assert!(c.apply_split(dir.path(), 0, 4000, id, "Two words", parts));
        c.name_voice(dir.path(), 1, "Ada").unwrap();
        assert_eq!(c.turns()[0].dialogue[0].speaker, "Ada");
        for range in [0..7, 43..50, 3..8] {
            let mut labels = vec![2; 50];
            labels[range].fill(-1);
            let overlap = Rescore(0, labels);
            assert!(!revise(&mut c, &overlap, &overlap));
            assert_eq!(c.turns()[0].dialogue.len(), 2);
        }
        let mut inside = Rescore(0, vec![2; 50]);
        inside.1[6] = 0;
        let mut edge = Rescore(0, vec![2; 50]);
        edge.1[..2].fill(0);
        assert!(revise(&mut c, &inside, &edge));
        assert!(c.turns()[0].dialogue.is_empty());
        assert_eq!(c.voice_choices()[0].1.map(String::as_str), Some("Ada"));
        assert!(c.transcript().ends_with(" 2 (?) · Two words"));
    }

    #[test]
    fn resume_requires_fresh_voice_activity_without_erasing_history() {
        let mut t = Timeline {
            status: Some("ready"),
            ..Default::default()
        };
        t.extend(1000, vec![(0, 1000, 1)]).unwrap();
        t.resumed(1500);
        assert!(t.current(1500).is_none());
        t.extend(1600, vec![(1000, 1600, 1)]).unwrap();
        assert!(t.current(1650).is_none());
        t.extend(2100, vec![(1600, 2100, 2)]).unwrap();
        assert!(t.current(2400).unwrap().1.ends_with(" 2 (?)"));
        assert!(t.label(0, 1000).unwrap().ends_with(" 1 (?)"));
    }

    #[test]
    fn current_voice_survives_the_pyannote_update_interval() {
        let mut t = Timeline {
            status: Some("ready"),
            ..Default::default()
        };
        t.extend(2000, vec![(0, 2000, 1)]).unwrap();
        assert!(t.current(5300).is_some());
        assert!(t.current(6100).is_none());
    }

    #[test]
    fn live_voice_expires_and_mixed_turns_stay_display_only() {
        let feed = Captions::resume("[00:00] Speaker 3 (?) · Earlier".into(), 9000);
        let dir = tempfile::tempdir().unwrap();
        {
            let mut c = feed.lock().unwrap();
            c.voices.separate = true;
            c.voices.status = Some("ready");
            c.spans.insert((0, 1), (2000, 0));
        }
        live::gemini_partial(&feed, 1, "First", 0, 1200);
        apply(&feed, dir.path(), 800, vec![(0, 560, 1), (560, 800, 1)]).unwrap();
        {
            let c = feed.lock().unwrap();
            assert!(c.current_voice(1400).unwrap().ends_with(" 4 (?)"));
            assert!(c.current_voice(3000).is_none());
            assert!(c.preview().ends_with(" 4 (?) · First"));
        }
        live::complete(&feed, dir.path(), 1, 0, "First. Second.").unwrap();
        apply(
            &feed,
            dir.path(),
            2000,
            vec![(800, 1200, 0), (1200, 2000, 2)],
        )
        .unwrap();
        {
            let c = feed.lock().unwrap();
            assert!(c.current_voice(2500).unwrap().ends_with(" 5 (?)"));
            assert!(c.voices.complete_through(2000));
            assert!(!reusable(&c, 2000));
            assert_eq!(c.voices.revision, 1);
            assert!(
                c.mixed_voices()
                    .values()
                    .next()
                    .unwrap()
                    .ends_with(" 4 + 5 (?)")
            );
            assert!(c.transcript().ends_with("Rozmówcy · First. Second."));
        }
        apply(&feed, dir.path(), 2400, vec![]).unwrap();
        assert!(feed.lock().unwrap().current_voice(2500).is_none());
        apply(
            &feed,
            dir.path(),
            3200,
            vec![(2400, 3100, 2), (3100, 3200, 0)],
        )
        .unwrap();
        assert!(feed.lock().unwrap().current_voice(3300).is_none());
        apply(&feed, dir.path(), 4000, vec![(3200, 4000, 2)]).unwrap();
        let mut c = feed.lock().unwrap();
        c.assign_channel(dir.path(), "Ewa").unwrap();
        assert_eq!(c.current_voice(4100).as_deref(), Some("Ewa"));
        assert!(c.mixed_voices().is_empty());
    }

    #[test]
    fn short_mixed_or_overlapping_turns_stay_generic() {
        let mut t = Timeline::default();
        t.extend(
            4000,
            vec![
                (0, 1000, 1),
                (1000, 2000, 2),
                (2000, 3000, 0),
                (3000, 4000, 1),
            ],
        )
        .unwrap();
        assert!(t.label(0, 400).is_none());
        assert!(t.label(0, 2000).is_none());
        assert!(t.label(1000, 3000).is_none());
        assert!(t.label(3000, 4200).is_none());
        assert!(t.label(2950, 4000).unwrap().ends_with(" 1 (?)"));
        assert!(t.extend(5000, vec![(3500, 4100, 2)]).is_err());
        assert!(t.extend(5000, vec![(4000, 4200, 65)]).is_err());
    }

    #[test]
    fn labels_align_in_either_order_without_overwriting_other_sources() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let feed = Captions::resume("[00:00] Speaker 3 (?) · Old".into(), 2000);
        {
            let mut c = feed.lock().unwrap();
            c.spans.insert((0, 1), (1500, 0));
            c.spans.insert((1500, 1), (3000, 0));
        }
        live::complete(&feed, path, 0, 0, "Microphone").unwrap();
        live::complete(&feed, path, 1, 0, "First").unwrap();
        let revision = feed.lock().unwrap().revision;
        apply(&feed, path, 3000, vec![(0, 1400, 1), (1600, 2950, 2)]).unwrap();
        let saved = std::fs::read_to_string(path.join("transcript.txt")).unwrap();
        assert!(saved.contains(" 4 (?) · First"));
        assert!(saved.contains("Ja · Microphone"));
        assert_eq!(feed.lock().unwrap().revision, revision);
        live::complete(&feed, path, 1, 1500, "Second").unwrap();
        let mut c = feed.lock().unwrap();
        assert!(c.transcript().contains(" 5 (?) · Second"));
        assert_eq!(c.voices.last_number(), 5);
        c.correct(path, 2, saved.lines().nth(2).unwrap(), "Jan")
            .unwrap();
        c.assign_channel(path, "Ewa").unwrap();
        assert!(c.transcript().contains("Jan · First"));
        assert!(c.transcript().contains("Ewa · Second"));
        c.spans.insert((3000, 1), (4500, 0));
        let before = c.voices.revision;
        drop(c);
        live::complete(&feed, path, 1, 3000, "Third").unwrap();
        apply(&feed, path, 4500, vec![(3000, 4500, 2)]).unwrap();
        assert_eq!(feed.lock().unwrap().voices.revision, before);
    }

    #[tokio::test]
    #[ignore = "Uses a local Nemotron installation and the mixed English fixture"]
    async fn nemotron_live_packets() {
        let path = PathBuf::from(std::env::var_os("MINUTA_SPEAKER_AUDIO").unwrap());
        let duration = crate::recording::duration_ms(&path).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let feed = Feed::default();
        let (tx, rx) = mpsc::channel(160);
        let send = async {
            for start in (0..duration).step_by(30000) {
                let clip =
                    crate::recording::computer_clip(&path, start, (duration - start).min(30000))
                        .unwrap();
                for (n, chunk) in clip.chunks(1200).enumerate() {
                    let mut packet = chunk.to_vec();
                    packet.resize(1200, 0);
                    tx.send((start + n as u64 * 50, packet)).await.unwrap();
                }
            }
            drop(tx)
        };
        let (result, ()) = tokio::join!(run(nemotron::runtime(), rx, &feed, dir.path()), send);
        result.unwrap();
        let c = feed.lock().unwrap();
        let v = &c.voices;
        println!(
            "{} voices through {}ms, {} segments",
            v.count,
            v.through,
            v.spans.len()
        );
        assert_eq!(v.count, 3);
        assert_eq!(v.through, duration.div_ceil(50) * 50);
        assert!(v.label(81050, 96500).is_none());
        assert!(v.label(82000, 84400).is_some());
    }

    #[tokio::test]
    async fn missing_runtime_leaves_transcription_alone() {
        let (_tx, rx) = mpsc::channel(1);
        let feed = Feed::default();
        let dir = tempfile::tempdir().unwrap();
        assert!(run(None, rx, &feed, dir.path()).await.is_err());
        failed(&feed, dir.path(), io::ErrorKind::NotFound);
        live::complete(&feed, dir.path(), 1, 500, "Still here").unwrap();
        assert!(
            feed.lock()
                .unwrap()
                .transcript()
                .contains("Rozmówcy · Still here")
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "Uses installed Whisper, pyannote and four alternating synthetic voices from tests/voices.ps1"]
    async fn live_fixture() {
        let fixtures = PathBuf::from(std::env::var_os("MINUTA_VOICE_FIXTURE").unwrap());
        assert!(installed());
        let settings: live::Settings = serde_json::from_value(serde_json::json!({
            "account":"","model":"whisper","languages":["en"],"delay":"medium",
            "keywords":[],"context":"","voices":true
        }))
        .unwrap();
        let lanes = live::open(&settings, false, true, std::time::Instant::now()).unwrap();
        let (_settings, updates) = tokio::sync::watch::channel(settings);
        let (additions, receiver) = mpsc::unbounded_channel();
        additions.send(lanes).unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(240);
        let dir = tempfile::tempdir().unwrap();
        let feed = Feed::default();
        let worker = tokio::spawn(live::run(
            receiver,
            rx.into(),
            feed.clone(),
            dir.path().to_owned(),
            updates,
            Default::default(),
            None,
        ));
        let mut ms = 0;
        let mut starts = Vec::new();
        let begin = tokio::time::Instant::now();
        for i in 0..4 {
            let mut wav = hound::WavReader::open(fixtures.join(format!("{i}.wav"))).unwrap();
            assert_eq!(wav.spec().sample_rate, 24000);
            assert_eq!(wav.spec().channels, 1);
            let mut audio: Vec<i16> = wav.samples().collect::<hound::Result<_>>().unwrap();
            audio.resize(audio.len() + 24000, 0);
            starts.push(ms);
            for frame in audio.chunks(1200) {
                tokio::time::sleep_until(begin + Duration::from_millis(ms)).await;
                let mut pcm = frame.to_vec();
                pcm.resize(1200, 0);
                tx.try_send(Packet { source: 1, ms, pcm }).unwrap();
                ms += 50;
            }
        }
        let live = feed.lock().unwrap().transcript();
        println!("Before stop at {ms} ms: {live}");
        drop(tx);
        timeout(Duration::from_secs(40), worker)
            .await
            .unwrap()
            .unwrap();
        let c = feed.lock().unwrap();
        println!("After stop at {:?}: {}", begin.elapsed(), c.transcript());
        assert!(live.contains(" 1 (?)") && live.contains(" 2 (?)"));
        assert_eq!(c.voices.status, Some("ready"));
        assert_eq!(c.voices.count, 2);
        assert!(c.warning().is_none());
        starts.push(ms);
        for (i, pair) in starts.windows(2).enumerate() {
            let id = i % 2 + 1;
            assert!(c.spans.iter().any(|(&(start, _), &(end, _))| {
                start + 300 >= pair[0]
                    && start + 300 < pair[1]
                    && c.lines.contains_key(&(start, 1))
                    && c.voices
                        .label(start, end)
                        .is_some_and(|s| s.ends_with(&format!(" {id} (?)")))
            }));
        }
        assert_eq!(
            std::fs::read_to_string(dir.path().join("transcript.txt")).unwrap(),
            c.transcript()
        );
    }
}
