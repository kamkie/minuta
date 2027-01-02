//! Offline phrase recognizer. One child owns both models for the recording and
//! stays loaded for a while after it, so the next recording starts at once.
use crate::{
    audio::Packet,
    i18n::tr,
    live::{self, Feed},
    store::Result,
};
use futures_util::future::BoxFuture;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::{Mutex, mpsc, watch},
    time::timeout,
};

pub const ID: &str = "cohere-transcribe-2.0";
pub fn local(model: &str) -> bool {
    matches!(model, "whisper" | ID)
}
fn missing() -> String {
    tr(
        "Cohere files missing. Run cohere.ps1.",
        "Brak plików Cohere. Uruchom cohere.ps1.",
    )
    .into()
}
pub fn check() -> Result<PathBuf> {
    let root = crate::runtime_dir("cohere").ok_or_else(missing)?;
    if [
        "env/Scripts/python.exe",
        "cohere.gguf",
        "turn.gguf",
        "transcribe-native-windows-x86_64-cpu-vulkan/transcribe.dll",
    ]
    .iter()
    .all(|p| root.join(p).is_file())
    {
        Ok(root)
    } else {
        Err(missing())
    }
}

struct Worker {
    // Dropping the worker ends its process.
    _child: Option<Child>,
    input: Box<dyn AsyncWrite + Send + Unpin>,
    output: BufReader<Box<dyn AsyncRead + Send + Unpin>>,
}
type Starter = Arc<dyn Fn() -> BoxFuture<'static, Result<Worker>> + Send + Sync>;

/// How long the models stay loaded after a recording.
const IDLE: Duration = Duration::from_secs(600);
/// A wedged driver must not hold up a recording that found a loaded model.
const CHECK: Duration = Duration::from_secs(5);

/// The models left by the last recording. At most one worker exists, and it is
/// either here or in the running recording.
#[derive(Default)]
pub struct Warm(Arc<std::sync::Mutex<Option<Parked>>>);

struct Parked {
    engine: Engine,
    expiry: tokio::task::JoinHandle<()>,
}
impl Drop for Parked {
    fn drop(&mut self) {
        self.expiry.abort();
    }
}

impl Warm {
    /// Load the models while capture is already running, or take over the ones
    /// already in memory. Phrases spoken in the meantime queue behind either.
    pub fn launch(&self, feed: &Feed, dir: &Path, since: std::time::Instant) -> Engine {
        self.launch_with(Arc::new(|| Box::pin(Worker::start())), feed, dir, since)
    }

    fn launch_with(
        &self,
        starter: Starter,
        feed: &Feed,
        dir: &Path,
        since: std::time::Instant,
    ) -> Engine {
        let kept = self.0.lock().unwrap().take();
        let engine = kept.map_or_else(|| Engine::new(starter), |p| p.engine.clone());
        engine.load(feed, dir, since);
        engine
    }

    /// Keep the models for the next recording. A load still under way goes on
    /// in the background, so a restart right after Stop can join it.
    pub fn park(&self, engine: Engine) {
        self.park_for(engine, IDLE);
    }

    fn park_for(&self, engine: Engine, idle: Duration) {
        let (pool, kept) = (Arc::downgrade(&self.0), engine.clone());
        let mut slot = self.0.lock().unwrap();
        let expiry = tokio::spawn(async move {
            let until = tokio::time::Instant::now() + idle;
            // The last phrase of this meeting leaves the worker's buffers now,
            // not with the first phrase of the next one. A new recording ends
            // this task, but never halfway through a reply.
            let slot = kept.slot.clone();
            let check = tokio::spawn(async move { slot.lock_owned().await.check().await });
            if !check.await.unwrap_or(false) {
                Self::remove(&pool, &kept);
                return;
            }
            tokio::time::sleep_until(until).await;
            Self::remove(&pool, &kept);
        });
        *slot = Some(Parked { engine, expiry });
    }

    fn remove(pool: &std::sync::Weak<std::sync::Mutex<Option<Parked>>>, engine: &Engine) {
        let Some(pool) = pool.upgrade() else { return };
        // A recording may have taken this engine and another one may be parked.
        let mut slot = pool.lock().unwrap();
        if slot
            .as_ref()
            .is_some_and(|p| Arc::ptr_eq(&p.engine.slot, &engine.slot))
        {
            *slot = None;
        }
    }

    /// Give the memory back, for example when another recognizer takes over.
    pub fn clear(&self) {
        self.0.lock().unwrap().take();
    }
}

#[derive(Clone)]
pub struct Engine {
    slot: Arc<Mutex<Slot>>,
    // Closes with the last handle, which ends a load or a request nobody awaits.
    owner: Arc<watch::Sender<()>>,
}

struct Slot {
    starter: Starter,
    worker: Option<Worker>,
    failures: u8,
    #[cfg(test)]
    failed_starts: usize,
}

// Bits in the fifth byte of the worker request, independent even at Stop.
const ASSESS: u8 = 1;
const REMOTE_FINAL: u8 = 2;
const SECOND_PASS: u8 = 4;
pub(crate) type Word = (String, u64, u64);

#[derive(serde::Deserialize)]
struct Reading {
    text: String,
    ended: bool,
    #[serde(default)]
    words: Vec<Word>,
    #[serde(default)]
    continuations: Vec<usize>,
}

impl Reading {
    // Keep an unfinished sentence in the growing preview. Cut in the
    // acoustic gap, not at a proportional character or packet offset.
    fn sentence_cut(
        &self,
        quiet_packets: usize,
        playback: Option<&[i16]>,
    ) -> Option<(usize, usize)> {
        if self.words.len() != self.text.split_whitespace().count()
            || self
                .words
                .iter()
                .zip(self.text.split_whitespace())
                .any(|((word, a, b), actual)| word.trim() != actual || a > b || *b > 8000)
        {
            return None;
        }
        let stops = |s: &str| {
            let word = s.trim_end_matches(['"', '”', '»', ')', ']']);
            !word.ends_with("...") && word.ends_with(['.', '!', '?', '。', '！', '？'])
        };
        // A voiced edge can mean that the decoder stopped early, even by
        // a whole word. Look for an earlier sentence in that case. A single
        // quiet packet can also occur inside a word close to the edge.
        const PAUSE_MS: u64 = 300;
        let (_, last_start, last) = *self.words.last()?;
        let final_stop = last < 7900 && stops(self.text.trim_end());
        let near_edge = last >= 7900 || quiet_packets <= 1 && 8000 - last < PAUSE_MS;
        if final_stop && quiet_packets > 0 && !near_edge {
            return None;
        }
        let mut best = None;
        let mut fallback = None;
        let mut longest = 0;
        for (i, pair) in self.words.windows(2).enumerate().rev() {
            let (word, _, end) = &pair[0];
            let start = pair[1].1;
            if start < *end || *end < 3000 || start > 7950 {
                continue;
            }
            let gap = start - *end;
            let word = word.trim();
            if stops(word) && !self.continuations.contains(&i) {
                best = Some((i, *end, start));
                break;
            }
            // With room for a full pause after the last stop, an internal
            // pause alone is weak evidence for reopening a complete sentence.
            if near_edge && gap >= PAUSE_MS && fallback.is_none() {
                fallback = Some((i, *end, start));
            }
            if !final_stop
                && gap >= longest
                && (gap >= 350 || gap >= 250 && word.ends_with([',', ':', ';']))
            {
                longest = gap;
                best = Some((i, *end, start));
            }
        }
        let Some((i, end, start)) = best.or(fallback) else {
            // The decoder can finish a sentence and miss the next onset.
            // Keep just the normal pre-roll when it starts in a measured
            // pause after the last word. Leave continuous speech alone.
            let pcm = playback?;
            if !final_stop
                || quiet_packets != 0
                || last < 3000
                || last - last_start < 50
                || pcm.len() != 8 * SECOND
            {
                return None;
            }
            // The pause may extend into pre-roll. Count only whole packets
            // after the word and require the first pre-roll packet in the run.
            const PACKET: usize = SECOND / 20;
            const QUIET: usize = PAUSE_MS as usize / 50;
            let packets = pcm.as_chunks::<PACKET>().0;
            let edge = packets.len() - PREROLL / PACKET;
            let first = (last.div_ceil(50) as usize).max(edge + 1 - QUIET);
            return (first..=edge)
                .any(|start| {
                    packets[start..start + QUIET]
                        .iter()
                        .all(|packet| live::rms(packet) <= 115.)
                })
                .then_some((self.text.len(), edge * PACKET));
        };
        let split = self.text.match_indices(' ').nth(i)?.0;
        // Keep the remainder aligned to the 50 ms packet clock, so
        // repeated cuts never discard samples past the eight-second limit.
        Some((split, ((end + start + 50) / 100) as usize * (SECOND / 20)))
    }
}

pub(crate) fn failed() -> String {
    tr(
        "Cohere stopped responding. Check cohere.ps1 and the graphics driver.",
        "Cohere nie odpowiada. Sprawdź cohere.ps1 i sterownik graficzny.",
    )
    .into()
}
fn unavailable() -> String {
    tr(
        "Cohere did not start. Audio recording continues without live text. Check cohere.ps1 and the graphics driver.",
        "Nie uruchomiono Cohere. Nagrywanie trwa bez tekstu na żywo. Sprawdź cohere.ps1 i sterownik graficzny.",
    )
    .into()
}
fn recovered() -> String {
    tr(
        "Cohere resumed. The transcript may have a gap.",
        "Wznowiono transkrypcję Cohere. W zapisie może być przerwa.",
    )
    .into()
}

fn mark_recovered(feed: &Feed) {
    // All meeting inputs share one worker. A successful response on either
    // input ends its outage, but a different warning may have taken priority.
    let mut captions = feed.lock().unwrap();
    if let Some(error) = &captions.error
        && (*error == failed() || *error == missing() || *error == unavailable())
    {
        captions.error = Some(recovered());
    }
}

impl Engine {
    fn new(starter: Starter) -> Self {
        Self {
            slot: Arc::new(Mutex::new(Slot {
                starter,
                worker: None,
                failures: 0,
                #[cfg(test)]
                failed_starts: 0,
            })),
            owner: Arc::new(watch::channel(()).0),
        }
    }

    /// Make the worker ready for a new recording. Nothing of an earlier one
    /// carries over: the worker holds no language, terms or history.
    fn load(&self, feed: &Feed, dir: &Path, since: std::time::Instant) {
        // Take the lock before anyone else has a new engine, so that no phrase
        // can overtake this load and start a second worker. A parked engine can
        // still be loading. Then this waits its turn like a phrase would.
        let free = self.slot.clone().try_lock_owned().ok();
        let slot = self.slot.clone();
        let mut abandoned = self.owner.subscribe();
        let (feed, dir) = (feed.clone(), dir.to_owned());
        tokio::spawn(async move {
            let load = async {
                let mut slot = match free {
                    Some(slot) => slot,
                    None => slot.lock_owned().await,
                };
                slot.failures = 0;
                if slot.check().await {
                    return Ok(true);
                }
                match (slot.starter)().await {
                    Ok(worker) => {
                        slot.worker = Some(worker);
                        Ok(false)
                    }
                    Err(error) => {
                        // The next phrase tries again after a short delay.
                        slot.failures = 1;
                        Err(error)
                    }
                }
            };
            let result = tokio::select! {
                result = load => result,
                _ = abandoned.changed() => return,
            };
            crate::diagnostics::recognizer(&dir, None, since, result.is_ok(), result == Ok(true));
            let mut captions = feed.lock().unwrap();
            captions.starting = [false; 2];
            if let Err(error) = result {
                captions.error = Some(if error == missing() {
                    error
                } else {
                    unavailable()
                });
            }
        });
    }

    #[cfg(test)]
    pub async fn start() -> Result<Self> {
        let engine = Self::new(Arc::new(|| Box::pin(Worker::start())));
        engine.slot.lock().await.worker = Some(Worker::start().await?);
        Ok(engine)
    }

    // Stop owns the drained engine. Never restart it for optional work.
    // Cancellation drops the child with its unfinished pipe, before parking.
    pub(crate) async fn second_pass(&self, pcm: &[i16]) -> Result<Vec<Word>> {
        let mut slot = self.slot.try_lock().map_err(|_| failed())?;
        let mut worker = slot.worker.take().ok_or_else(failed)?;
        let reply = worker.decode(pcm, SECOND_PASS).await?;
        slot.worker = Some(worker);
        if !reply
            .words
            .iter()
            .map(|w| w.0.trim())
            .eq(reply.text.split_whitespace())
        {
            // A well-framed but unaligned reply affects only this window.
            return Ok(Vec::new());
        }
        Ok(reply.words)
    }

    async fn decode(&self, pcm: &[i16], flags: u8) -> Result<Reading> {
        // A cancelled caller can leave the queue, but once a frame starts,
        // its owner must read the reply before releasing the shared worker.
        let mut slot = self.slot.clone().lock_owned().await;
        let audio = pcm.to_vec();
        let mut abandoned = self.owner.subscribe();
        tokio::spawn(async move {
            tokio::select! {
                reading = slot.decode(&audio, flags) => reading,
                _ = abandoned.changed() => Err(failed()),
            }
        })
        .await
        .map_err(|_| failed())?
    }
}
impl Slot {
    /// Whether a loaded worker still answers. One second of silence also
    /// replaces the previous audio and text in the buffers of both models.
    async fn check(&mut self) -> bool {
        // Cancelled or failed, the worker is dropped. Its pipe may be mid-reply.
        let Some(mut worker) = self.worker.take() else {
            return false;
        };
        let silence = [0; SECOND];
        let alive = matches!(
            timeout(CHECK, worker.decode(&silence, ASSESS)).await,
            Ok(Ok(_))
        );
        if alive {
            self.worker = Some(worker);
        }
        alive
    }

    async fn decode(&mut self, pcm: &[i16], flags: u8) -> Result<Reading> {
        let slot = self;
        if let Some(mut worker) = slot.worker.take()
            && let Ok(reply) = worker.decode(pcm, flags).await
        {
            slot.worker = Some(worker);
            return Ok(reply);
        }
        // A transient driver reset can outlast the first restart. Limit
        // repeated loads across both lanes and reset the delay on success.
        if slot.failures > 0 {
            tokio::time::sleep(Duration::from_millis(250 << slot.failures.min(4))).await;
        }
        slot.failures = slot.failures.saturating_add(1);
        #[cfg(test)]
        if slot.failed_starts > 0 {
            slot.failed_starts -= 1;
            return Err(failed());
        }
        let mut worker = (slot.starter)().await?;
        let reply = worker.decode(pcm, flags).await?;
        slot.failures = 0;
        slot.worker = Some(worker);
        Ok(reply)
    }
}
impl Worker {
    async fn start() -> Result<Self> {
        let root = check()?;
        let mut command = Command::new(root.join("env/Scripts/python.exe"));
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        let mut child = command
            .current_dir(root)
            .args(["-I", "-B", "-u", "-c", include_str!("cohere.py")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| failed())?;
        let mut output: BufReader<Box<dyn AsyncRead + Send + Unpin>> =
            BufReader::new(Box::new(child.stdout.take().unwrap()));
        let mut ready = String::new();
        timeout(Duration::from_secs(90), output.read_line(&mut ready))
            .await
            .map_err(|_| failed())?
            .map_err(|_| failed())?;
        if !matches!(ready.trim(), "vulkan" | "cpu") {
            return Err(failed());
        }
        Ok(Self {
            input: Box::new(child.stdin.take().unwrap()),
            _child: Some(child),
            output,
        })
    }
    async fn decode(&mut self, pcm: &[i16], flags: u8) -> Result<Reading> {
        let mut data = Vec::with_capacity(5 + pcm.len() * 2);
        data.extend((pcm.len() as u32).to_le_bytes());
        data.push(flags);
        data.extend(pcm.iter().flat_map(|x| x.to_le_bytes()));
        let mut line = String::new();
        timeout(Duration::from_secs(30), async {
            self.input.write_all(&data).await?;
            self.input.flush().await?;
            self.output.read_line(&mut line).await
        })
        .await
        .map_err(|_| failed())?
        .map_err(|_| failed())?;
        let mut reply: Reading = serde_json::from_str(&line).map_err(|_| failed())?;
        reply.text = reply.text.split_whitespace().collect::<Vec<_>>().join(" ");
        Ok(reply)
    }
}

// Only exact, whole words agreed by successive passes get normal contrast.
// A later correction can shorten the stable prefix, including at a word edge.
fn agreed(previous: &str, next: &str) -> usize {
    let count = previous
        .split_whitespace()
        .zip(next.split_whitespace())
        .take_while(|(a, b)| a == b)
        .count();
    if count == 0 {
        return 0;
    }
    next.match_indices(' ')
        .nth(count - 1)
        .map_or(next.len(), |(i, _)| i)
}

#[derive(Default)]
struct Phrase {
    pcm: Vec<i16>,
    start: Option<u64>,
    quiet: usize,
    next_preview: usize,
    previous: String,
    voiced: usize,
}
const SECOND: usize = 24_000;
const PREROLL: usize = 8 * (SECOND / 20);
// Dictation has its own lifecycle. Keep a muted command (including a
// transition into mute) on the original recognition window.
fn can_carry(feed: &Feed, source: usize, start: u64, end: u64) -> bool {
    if source == 1 {
        return true;
    }
    let c = feed.lock().unwrap();
    !c.private && c.mute.state != Some(true) && c.mute.exclusions(start, end).is_empty()
}

impl Phrase {
    fn push(&mut self, p: &Packet, speech: bool, adaptive: bool) -> bool {
        if self.start.is_none() {
            if !speech {
                let retain = if adaptive { PREROLL } else { SECOND / 4 };
                self.pcm.extend_from_slice(&p.pcm);
                self.pcm.drain(..self.pcm.len().saturating_sub(retain));
                return false;
            }
            self.start = Some(p.ms.saturating_sub(self.pcm.len() as u64 / 24));
            self.next_preview = SECOND;
        }
        self.pcm.extend_from_slice(&p.pcm);
        self.voiced += usize::from(speech);
        self.quiet = if speech { 0 } else { self.quiet + 1 };
        self.quiet >= if adaptive { 15 } else { 12 } || self.pcm.len() >= 8 * SECOND
    }
    // A click can open the mic detector. Check whether almost all the
    // energy was in a single 20 ms burst, including across packet edges.
    fn isolated_click(&self) -> bool {
        if self.voiced > 3 {
            return false;
        }
        let mut recent = [0u64; 4];
        let (mut total, mut peak) = (0, 0);
        for (i, chunk) in self.pcm.chunks(SECOND / 200).enumerate() {
            let energy = chunk
                .iter()
                .map(|&x| i64::from(x).pow(2) as u64)
                .sum::<u64>();
            recent[i % 4] = energy;
            total += energy;
            peak = peak.max(recent.iter().sum::<u64>());
        }
        peak * 10 > total * 7
    }
    async fn publish(
        &mut self,
        engine: &Engine,
        feed: &Feed,
        dir: &Path,
        source: usize,
        finish: bool,
    ) -> Result<()> {
        let Some(start) = self.start else {
            // Stop, a timeout or a source gap ends any inactive pre-roll.
            if source == 1 && finish {
                feed.lock().unwrap().playback_tail = None;
            }
            return Ok(());
        };
        if source == 0 && self.previous.is_empty() && self.isolated_click() {
            if finish {
                *self = Self::default();
            } else {
                self.next_preview = self.pcm.len() + SECOND;
            }
            return Ok(());
        }
        let end = start + self.pcm.len() as u64 / 24;
        let audio = &self.pcm[..self.pcm.len().min(8 * SECOND)];
        let mut flags = 0;
        if finish && self.quiet > 0 {
            flags |= ASSESS;
        }
        if finish && source == 1 && feed.lock().unwrap().cohere_words.is_some() {
            flags |= REMOTE_FINAL;
        }
        let mut reading = match engine.decode(audio, flags).await {
            Ok(r) => r,
            Err(e) => {
                live::recover_gemini_preview(feed, dir, source, start, end);
                *self = Self::default();
                let mut captions = feed.lock().unwrap();
                if captions.private {
                    return Err(e);
                }
                captions.error = Some(e);
                return Ok(());
            }
        };
        mark_recovered(feed);
        if finish {
            if self.pcm.len() == 8 * SECOND
                && self.quiet < 12
                && can_carry(feed, source, start, end)
                // Inactive pre-roll must not follow the mic into a command.
                && let Some((at, samples)) = reading.sentence_cut(self.quiet, (source == 1).then_some(audio))
            {
                let edge = start + samples as u64 / 24;
                self.pcm.drain(..samples);
                if at == reading.text.len() {
                    // The onset belongs to this clip until another caption
                    // actually claims it. Stop can arrive on this very packet.
                    live::local_playback_tail(feed, dir, start, end, &reading.text, reading.words);
                    // Only new speech can open the next phrase. Stop or
                    // a source gap must not decode a fragment on its own.
                    *self = Self {
                        pcm: std::mem::take(&mut self.pcm),
                        ..Self::default()
                    };
                    return Ok(());
                }
                let prefix = &reading.text[..at];
                reading.words.truncate(prefix.split_whitespace().count());
                live::local_final(feed, dir, source, start..edge, prefix, true, reading.words);
                self.voiced = self.pcm.len() / (SECOND / 20);
                self.start = Some(edge);
                self.previous = reading.text[at..].trim().to_owned();
                self.next_preview = self.pcm.len() + SECOND;
                live::local_partial(feed, source, &self.previous, edge, end, 0);
                return Ok(());
            }
            // Empty final recognition of an isolated mic burst often
            // contradicts an optimistic preview of playback leakage.
            let rejected_burst = source == 0 && self.voiced <= 3;
            if reading.text.is_empty() && !self.previous.is_empty() && !rejected_burst {
                live::recover_gemini_preview(feed, dir, source, start, end);
            } else {
                live::local_final(
                    feed,
                    dir,
                    source,
                    start..end,
                    &reading.text,
                    reading.ended,
                    reading.words,
                );
            }
            *self = Self::default();
        } else {
            self.next_preview = self.pcm.len() + SECOND;
            if !reading.text.is_empty() {
                live::local_partial(
                    feed,
                    source,
                    &reading.text,
                    start,
                    end,
                    agreed(&self.previous, &reading.text),
                );
                self.previous = reading.text;
            }
        }
        Ok(())
    }
}

/// Follow the same phrase boundaries while replaying packet activity without
/// loading the recognizer. An eight-second boundary has no decoded sentence
/// cut to carry over in a replay.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct ReplayActivity {
    detector: live::Detector,
    phrase: Phrase,
}

#[cfg(test)]
impl ReplayActivity {
    pub(crate) fn observe(&mut self, packet: &Packet) -> bool {
        let speech = self
            .detector
            .speech(&packet.pcm, self.phrase.start.is_some());
        if self.phrase.push(packet, speech, true) {
            self.phrase = Phrase::default();
        }
        speech
    }
}

pub async fn stream(
    source: usize,
    rx: &mut mpsc::Receiver<Packet>,
    feed: &Feed,
    dir: &Path,
    engine: Engine,
    adaptive: bool,
) -> Result<()> {
    let mut phrase = Phrase::default();
    let mut detector = live::Detector::default();
    let mut next_ms: Option<u64> = None;
    loop {
        let p = match timeout(Duration::from_millis(750), rx.recv()).await {
            Ok(Some(p)) => p,
            result => {
                if source == 1 {
                    // Input stopped. Silence now follows the recording clock.
                    feed.lock().unwrap().remote_processed = None;
                }
                phrase.publish(&engine, feed, dir, source, true).await?;
                if result.is_ok() {
                    return Ok(());
                }
                phrase = Phrase::default();
                continue;
            }
        };
        // A disabled input can resume before the receive timeout. A gap
        // belongs to neither phrase and must not shift later audio spans.
        if next_ms.is_some_and(|ms| p.ms.abs_diff(ms) > 5) {
            phrase.publish(&engine, feed, dir, source, true).await?;
            phrase = Phrase::default();
        }
        let packet_end = p.ms + p.pcm.len() as u64 / 24;
        next_ms = Some(packet_end);
        let speech = if adaptive {
            detector.speech(&p.pcm, phrase.start.is_some())
        } else {
            live::rms(&p.pcm) > 115.
        };
        let finish = phrase.push(&p, speech, adaptive);
        if source == 1 {
            let mut captions = feed.lock().unwrap();
            captions.remote_processed = next_ms;
            // Once quiet packets displace the onset, no future caption can claim it.
            if phrase.start.is_none()
                && let Some((_, end)) = captions.playback_tail
                && packet_end.saturating_sub(phrase.pcm.len() as u64 / 24) >= end
            {
                captions.playback_tail = None;
            }
            if speech {
                captions.remote_speech_end = next_ms;
            }
        }
        // Coalesce stale previews under load. A final always reaches the worker.
        if finish
            || phrase.start.is_some()
                && phrase.pcm.len() >= phrase.next_preview
                && rx.len() < 5
                && !rx.is_closed()
        {
            phrase.publish(&engine, feed, dir, source, finish).await?;
        }
    }
}

/// A recognizer behind an in-memory pipe, for tests without the runtime.
#[cfg(test)]
pub(crate) mod mock {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::AsyncReadExt;

    pub fn ready(words: Vec<Word>) -> Engine {
        let text = words
            .iter()
            .map(|w| w.0.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let reply = serde_json::json!({"text":text,"ended":true,"words":words});
        let engine = Engine::new(Arc::new(|| Box::pin(async { Err(failed()) })));
        engine.slot.try_lock().unwrap().worker = Some(Worker {
            _child: None,
            input: Box::new(tokio::io::sink()),
            output: BufReader::new(Box::new(std::io::Cursor::new(
                format!("{reply}\n").into_bytes(),
            ))),
        });
        engine
    }

    /// Answers each request with its loudest sample in thousands.
    fn worker() -> Worker {
        let (input, mut requests) = tokio::io::duplex(1 << 16);
        let (mut replies, output) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let mut header = [0; 5];
            while requests.read_exact(&mut header).await.is_ok() {
                let count = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
                let mut pcm = vec![0; count * 2];
                requests.read_exact(&mut pcm).await.unwrap();
                let peak = pcm
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| i16::from_le_bytes(*b))
                    .max();
                let text = format!("Phrase {}.", peak.unwrap() / 1000);
                let reply = serde_json::json!({"text":text,"ended":true});
                if replies
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .is_err()
                {
                    return;
                }
            }
        });
        Worker {
            _child: None,
            input: Box::new(input),
            output: BufReader::new(Box::new(output)),
        }
    }

    /// Each entry is one load: a gate to wait for and whether it succeeds. The
    /// last one repeats. The counter tells how many loads are still running.
    pub fn engine(
        feed: &Feed,
        dir: &Path,
        loads: Vec<(Option<watch::Receiver<bool>>, bool)>,
    ) -> (Engine, Arc<std::sync::atomic::AtomicUsize>) {
        let (engine, running, _) = launch(&Warm::default(), feed, dir, loads);
        (engine, running)
    }

    /// Like `engine`, after whatever `warm` kept. The last counter tells how
    /// many loads this recognizer has started.
    pub fn launch(
        warm: &Warm,
        feed: &Feed,
        dir: &Path,
        loads: Vec<(Option<watch::Receiver<bool>>, bool)>,
    ) -> (Engine, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        struct Running(Arc<AtomicUsize>);
        impl Drop for Running {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let running = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(AtomicUsize::new(0));
        let (count, attempt) = (running.clone(), started.clone());
        let starter: Starter = Arc::new(move || {
            let n = attempt.fetch_add(1, Ordering::SeqCst).min(loads.len() - 1);
            let (gate, ok) = loads[n].clone();
            count.fetch_add(1, Ordering::SeqCst);
            let guard = Running(count.clone());
            Box::pin(async move {
                let _guard = guard;
                if let Some(mut gate) = gate {
                    let _ = gate.wait_for(|open| *open).await;
                }
                if ok { Ok(worker()) } else { Err(failed()) }
            })
        });
        let engine = warm.launch_with(starter, feed, dir, std::time::Instant::now());
        (engine, running, started)
    }

    impl Warm {
        pub fn parked(&self) -> bool {
            self.0.lock().unwrap().is_some()
        }
        pub fn park_briefly(&self, engine: Engine, idle: Duration) {
            self.park_for(engine, idle);
        }
    }
    impl Engine {
        /// The process behind a loaded worker is gone, for example killed.
        pub async fn break_worker(&self) {
            let (_, output) = tokio::io::duplex(1);
            let mut slot = self.slot.lock().await;
            slot.worker.as_mut().unwrap().output = BufReader::new(Box::new(output));
        }
        pub async fn loaded(&self) -> bool {
            self.slot.lock().await.worker.is_some()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn a_check_clears_both_models() {
        let (input, mut requests) = tokio::io::duplex(1 << 17);
        let (mut replies, output) = tokio::io::duplex(1 << 10);
        let mut slot = Slot {
            starter: Arc::new(|| Box::pin(async { Err(failed()) })),
            worker: Some(Worker {
                _child: None,
                input: Box::new(input),
                output: BufReader::new(Box::new(output)),
            }),
            failures: 0,
            failed_starts: 0,
        };
        let model = async {
            let mut frame = vec![0; 5 + SECOND * 2];
            tokio::io::AsyncReadExt::read_exact(&mut requests, &mut frame)
                .await
                .unwrap();
            // The flag asks Smart Turn to listen as well.
            assert_eq!(frame[4], 1);
            assert!(frame[5..].iter().all(|b| *b == 0));
            replies
                .write_all(b"{\"text\":\"\",\"ended\":true}\n")
                .await
                .unwrap();
        };
        assert!(tokio::join!(slot.check(), model).0);
    }

    #[test]
    fn timed_boundary_keeps_the_next_sentence_in_the_preview() {
        let mut r = Reading {
            text: "trzyma się twardo. Szybko".into(),
            continuations: vec![],
            ended: true,
            words: vec![
                ("trzyma".into(), 0, 3200),
                ("się".into(), 3200, 4500),
                ("twardo.".into(), 4500, 7000),
                ("Szybko".into(), 7600, 8000),
            ],
        };
        let (at, sample) = r.sentence_cut(0, None).unwrap();
        assert_eq!((&r.text[..at], sample), ("trzyma się twardo.", 7300 * 24));
        r.words[3].1 = 7651;
        assert_eq!(r.sentence_cut(0, None).unwrap().1, 7350 * 24);
        r.text.push('.');
        r.words[3].0.push('.');
        assert_eq!(r.sentence_cut(0, None).unwrap().1, 7350 * 24);
        r.words[3].1 = 6800;
        assert!(r.sentence_cut(0, None).is_none());
        r.words.clear();
        assert!(r.sentence_cut(0, None).is_none());
    }

    #[test]
    fn clipped_words_use_a_clear_pause_even_with_decoder_punctuation() {
        let mut r = Reading {
            text: "one two three four.".into(),
            continuations: vec![],
            ended: true,
            words: vec![
                ("one".into(), 0, 3600),
                ("two".into(), 4300, 6400),
                ("three".into(), 6750, 7720),
                ("four.".into(), 7720, 7860),
            ],
        };
        let (at, samples) = r.sentence_cut(0, None).unwrap();
        assert_eq!((&r.text[..at], samples), ("one two", 6600 * 24));
        // A longer word can also be clipped. Two quiet packets support
        // the final stop, whereas a single quiet packet can be internal.
        r.words[2].2 = 7350;
        r.words[3].1 = 7350;
        assert_eq!(r.sentence_cut(0, None), Some((at, samples)));
        assert_eq!(r.sentence_cut(1, None), Some((at, samples)));
        assert!(r.sentence_cut(2, None).is_none());
        r.words[3].2 = 8000;
        r.words[1].1 = 3750;
        r.words[2].1 = 6690;
        assert!(r.sentence_cut(0, None).is_none());
        r.words[2].1 = 6700;
        assert_eq!(r.sentence_cut(0, None).unwrap().1, 6550 * 24);
        r.words[1].0 = "other".into();
        assert!(r.sentence_cut(0, None).is_none());
    }

    #[test]
    fn voiced_edge_reopens_an_early_stop_at_a_confirmed_sentence() {
        for (start, end) in [(7500, 7860), (7010, 7330), (6800, 7160)] {
            let mut r = Reading {
                text: "Good. Total 900.".into(),
                continuations: vec![],
                ended: true,
                words: vec![
                    ("Good.".into(), 0, 4000),
                    ("Total".into(), 4200, start),
                    ("900.".into(), start, end),
                ],
            };
            assert_eq!(r.sentence_cut(0, None), Some((5, 4100 * 24)));
            for quiet in [2, 4, 11] {
                assert!(r.sentence_cut(quiet, None).is_none());
            }
            r.continuations.push(0);
            assert!(r.sentence_cut(0, None).is_none());
        }
    }

    #[test]
    fn an_internal_pause_alone_does_not_reopen_a_completed_sentence() {
        let r = Reading {
            text: "One long sentence.".into(),
            continuations: vec![],
            ended: true,
            words: vec![
                ("One".into(), 0, 3500),
                ("long".into(), 4300, 6300),
                ("sentence.".into(), 6300, 7200),
            ],
        };
        assert!(r.sentence_cut(0, None).is_none());
    }

    fn onset_audio() -> Vec<i16> {
        let mut pcm = vec![1000; 8 * SECOND];
        pcm[7500 * 24..7850 * 24].fill(0);
        pcm[7850 * 24..].fill(3141);
        pcm
    }

    #[test]
    fn a_completed_sentence_needs_a_quiet_gap_before_playback_pre_roll() {
        let mut r = Reading {
            text: "Done.".into(),
            continuations: vec![],
            ended: true,
            words: vec![("Done.".into(), 6300, 6900)],
        };
        let mut pcm = onset_audio();
        for end in [6900, 7000, 7050, 7100] {
            r.words[0].2 = end;
            assert_eq!(r.sentence_cut(0, Some(&pcm)), Some((5, 7600 * 24)));
            assert!(r.sentence_cut(1, Some(&pcm)).is_none());
            assert!(r.sentence_cut(0, None).is_none());
        }
        for (start, end) in [(0, 0), (0, 40), (7000, 7000), (6980, 7000), (6900, 7601)] {
            r.words[0] = ("Done.".into(), start, end);
            assert!(r.sentence_cut(0, Some(&pcm)).is_none());
        }
        r.words[0].2 = 7100;
        pcm[7650 * 24..7700 * 24].fill(1000);
        assert!(r.sentence_cut(0, Some(&pcm)).is_none());
    }

    #[test]
    fn a_late_pause_must_cover_the_first_pre_roll_packet() {
        let mut r = Reading {
            text: "Done.".into(),
            continuations: vec![],
            ended: true,
            words: vec![("Done.".into(), 6800, 7450)],
        };
        let cut = Some((r.text.len(), 7600 * 24));
        for (end, from) in [(7450, 7450), (7460, 7500), (7600, 7600)] {
            r.words[0].2 = end;
            let mut pcm = vec![1000; 8 * SECOND];
            pcm[from * 24..(from + 300) * 24].fill(115);
            assert_eq!(r.sentence_cut(0, Some(&pcm)), cut);
            assert!(r.sentence_cut(1, Some(&pcm)).is_none());
            assert!(r.sentence_cut(0, None).is_none());
            pcm[7600 * 24..7650 * 24].fill(116);
            assert!(r.sentence_cut(0, Some(&pcm)).is_none());
        }
        let mut pcm = vec![1000; 8 * SECOND];
        r.words[0].2 = 7460;
        // The first packet still contains the end of the word.
        pcm[7450 * 24..7750 * 24].fill(0);
        assert!(r.sentence_cut(0, Some(&pcm)).is_none());
        // Even a long pause after the onset cannot justify the cut.
        pcm.fill(1000);
        pcm[7650 * 24..7950 * 24].fill(0);
        assert!(r.sentence_cut(0, Some(&pcm)).is_none());
    }

    async fn scripted_engine(replies: &str) -> Engine {
        let engine = Engine::new(Arc::new(|| Box::pin(async { Err(failed()) })));
        engine.slot.lock().await.worker = Some(Worker {
            _child: None,
            input: Box::new(tokio::io::sink()),
            output: BufReader::new(Box::new(std::io::Cursor::new(replies.as_bytes().to_vec()))),
        });
        engine
    }

    #[tokio::test]
    async fn only_remote_finals_with_live_speaker_analysis_request_extra_timing() {
        use tokio::io::AsyncReadExt;
        let feed = Feed::default();
        let dir = tempfile::tempdir().unwrap();
        for (source, finish, speakers, flags) in [
            (1, false, true, 0),
            (0, true, true, ASSESS),
            (1, true, true, ASSESS | REMOTE_FINAL),
            (1, true, false, ASSESS),
        ] {
            feed.lock().unwrap().cohere_words = speakers.then(Default::default);
            let engine = scripted_engine("{\"text\":\"Hello\",\"ended\":true}\n").await;
            let (input, mut requests) = tokio::io::duplex(5 + 2 * SECOND);
            engine.slot.lock().await.worker.as_mut().unwrap().input = Box::new(input);
            let mut phrase = Phrase {
                pcm: vec![1000; SECOND],
                start: Some(0),
                voiced: 19,
                quiet: 1,
                ..Default::default()
            };
            phrase
                .publish(&engine, &feed, dir.path(), source, finish)
                .await
                .unwrap();
            assert_eq!(requests.read_u32_le().await.unwrap(), SECOND as u32);
            assert_eq!(requests.read_u8().await.unwrap(), flags);
        }
    }

    const ONSET: &str = concat!(
        r#"{"text":"Done.","ended":true,"words":[["Done.",6300,7460]]}"#,
        "\n",
        r#"{"text":"Wait wait.","ended":true}"#,
        "\n",
    );

    #[tokio::test]
    async fn only_new_playback_can_activate_the_untranscribed_tail() {
        let dir = tempfile::tempdir().unwrap();
        for adaptive in [false, true] {
            for source in [0, 1] {
                let feed = Feed::default();
                let engine = scripted_engine(ONSET).await;
                let pcm = onset_audio();
                let mut phrase = Phrase {
                    start: Some(0),
                    pcm: pcm.clone(),
                    voiced: 140,
                    previous: "Old preview".into(),
                    ..Default::default()
                };
                live::local_partial(&feed, source, &phrase.previous, 0, 7000, 0);
                phrase
                    .publish(&engine, &feed, dir.path(), source, true)
                    .await
                    .unwrap();
                assert!(phrase.start.is_none() && phrase.previous.is_empty());
                assert!(feed.lock().unwrap().preview().is_empty());
                let edge = if source == 1 { 7600 } else { 8000 };
                assert_eq!(phrase.pcm, &pcm[edge * 24..]);
                if source == 0 {
                    let mut c = feed.lock().unwrap();
                    c.private = adaptive;
                    c.mute.state = Some(!adaptive);
                }
                let packet = Packet {
                    source,
                    ms: 8000,
                    pcm: vec![2000; SECOND / 20],
                };
                assert!(!phrase.push(&packet, true, adaptive));
                assert_eq!(phrase.start, Some(edge as u64));
                assert_eq!(
                    &phrase.pcm[..phrase.pcm.len() - packet.pcm.len()],
                    &pcm[edge * 24..]
                );
            }
        }
    }

    fn playback_packets(pcm: &[i16]) -> (mpsc::Sender<Packet>, mpsc::Receiver<Packet>) {
        let packets = pcm.as_chunks::<{ SECOND / 20 }>().0;
        let (tx, rx) = mpsc::channel(packets.len() + 3);
        for (i, packet) in packets.iter().enumerate() {
            tx.try_send(Packet {
                source: 1,
                ms: i as u64 * 50,
                pcm: packet.to_vec(),
            })
            .unwrap();
        }
        (tx, rx)
    }

    #[tokio::test(start_paused = true)]
    async fn playback_pre_roll_survives_only_contiguous_speech() {
        for adaptive in [false, true] {
            // First voiced packet, timeout, intervening quiet packets, next clip start.
            for (next, expire, quiet, start) in [
                (None, false, 0, 8000),
                (Some(8000), false, 0, 7600),
                (Some(9000), false, 0, 9000),
                (Some(8000), true, 0, 8000),
                (Some(8100), false, 2, if adaptive { 7700 } else { 7850 }),
                (Some(8500), false, 10, if adaptive { 8100 } else { 8250 }),
                (None, false, 10, 8000),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let feed = Feed::default();
                let mut pcm = onset_audio();
                pcm.resize((8000 + quiet * 50) * 24, 0);
                let (tx, mut rx) = playback_packets(&pcm);
                let resume = async move {
                    if expire {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    if let Some(ms) = next {
                        for i in 0..3 {
                            tx.try_send(Packet {
                                source: 1,
                                ms: ms + i * 50,
                                pcm: vec![2000; SECOND / 20],
                            })
                            .unwrap();
                        }
                    }
                    drop(tx);
                };
                // Only the timeout case leaves the sender open. As the
                // backlog drains, the stream requests one draft before 8 s.
                let engine = if expire {
                    scripted_engine(&format!("{{\"text\":\"Draft\",\"ended\":false}}\n{ONSET}"))
                        .await
                } else {
                    scripted_engine(ONSET).await
                };
                let ((), result) = tokio::join!(
                    biased;
                    resume,
                    stream(1, &mut rx, &feed, dir.path(), engine, adaptive)
                );
                result.unwrap();
                let c = feed.lock().unwrap();
                let expected_end = start.min(8000);
                assert!(c.playback_tail.is_none());
                assert_eq!(
                    c.spans[&(0, 1)].0,
                    expected_end,
                    "{adaptive} {next:?} {expire}"
                );
                assert_eq!(c.turns().len(), 1 + usize::from(next.is_some()));
                assert!(c.preview().is_empty() && c.error.is_none());
                if let Some(ms) = next {
                    assert_eq!(c.spans[&(start, 1)].0, ms + 150);
                    assert_eq!(c.turns()[1].raw_text, "Wait wait.");
                    pcm.resize(ms as usize * 24, 0);
                    pcm.extend(vec![2000; 3 * SECOND / 20]);
                }
                check_archived_audio(dir.path(), &c, &pcm, 1);
            }
        }
    }

    #[tokio::test]
    async fn repeated_playback_cuts_keep_the_recording_clock() {
        let dir = tempfile::tempdir().unwrap();
        let feed = Feed::default();
        let mut pcm = onset_audio();
        pcm.extend_from_slice(&onset_audio()[400 * 24..]);
        pcm.extend(vec![2000; 3 * SECOND / 20]);
        let (tx, mut rx) = playback_packets(&pcm);
        drop(tx);
        let first = ONSET.lines().next().unwrap();
        let engine = scripted_engine(&format!("{first}\n{ONSET}")).await;
        stream(1, &mut rx, &feed, dir.path(), engine, true)
            .await
            .unwrap();
        let c = feed.lock().unwrap();
        let rows = c.turns();
        let spans = rows
            .iter()
            .map(|r| {
                let s = r.span.unwrap();
                (s.start, s.end, r.raw_text.as_str())
            })
            .collect::<Vec<_>>();
        assert_eq!(
            spans,
            [
                (0, 7600, "Done."),
                (7600, 15200, "Done."),
                (15200, 15750, "Wait wait.")
            ]
        );
        check_archived_audio(dir.path(), &c, &pcm, 2);
    }

    fn check_archived_audio(dir: &Path, c: &live::Captions, pcm: &[i16], count: usize) {
        let file = "audio.wav";
        let mut wav = hound::WavWriter::create(dir.join(file), crate::audio::SPEC).unwrap();
        for &sample in pcm {
            wav.write_sample(-1i16).unwrap();
            wav.write_sample(sample).unwrap();
        }
        wav.finalize().unwrap();
        let settings = serde_json::from_value(serde_json::json!({
            "account":"test","model":ID,"languages":["en"],"delay":"medium","keywords":[],"context":""
        })).unwrap();
        crate::quality::capture(dir, c, file, &settings).unwrap();
        let rows = c.turns();
        let mut onset = 0;
        for (i, row) in rows.iter().enumerate() {
            let span = row.span.unwrap();
            let clip =
                crate::quality::Archive::selected_audio(dir, i, row, None, &mut String::new())
                    .unwrap();
            assert!(clip == pcm[span.start as usize * 24..span.end as usize * 24]);
            onset += clip.iter().filter(|&&s| s == 3141).count();
        }
        assert_eq!(onset, count * 150 * 24);
    }

    async fn split_number_engine() -> Engine {
        let replies = concat!(
            r#"{"text":"Total was 200.","ended":true,"words":[["Total",0,4740],["was",5050,7500],["200.",7500,7860]]}"#,
            "\n",
            r#"{"text":"was 245 very very small units.","ended":true}"#,
            "\n",
            r#"{"text":"New input.","ended":true}"#,
            "\n",
        );
        scripted_engine(replies).await
    }

    #[tokio::test]
    async fn a_split_number_stays_in_the_preview_until_decoded_whole() {
        let dir = tempfile::tempdir().unwrap();
        let feed = Feed::default();
        feed.lock().unwrap().cohere_words = Some(Default::default());
        let engine = split_number_engine().await;
        let mut phrase = Phrase {
            start: Some(1000),
            pcm: (0..160)
                .flat_map(|i| std::iter::repeat_n(i, SECOND / 20))
                .collect(),
            ..Default::default()
        };
        let tail = phrase.pcm[4900 * 24..].to_vec();
        phrase
            .publish(&engine, &feed, dir.path(), 1, true)
            .await
            .unwrap();
        assert_eq!(phrase.start, Some(5900));
        assert_eq!(phrase.pcm, tail);
        assert_eq!(phrase.next_preview, tail.len() + SECOND);
        {
            let c = feed.lock().unwrap();
            assert_eq!(c.turns()[0].raw_text, "Total");
            assert_eq!(
                c.cohere_words.as_ref().unwrap()[&1000],
                [("Total".into(), 0, 4740)]
            );
            assert!(c.preview().contains("was 200."));
            assert_eq!(c.spans[&(1000, 1)].0, 5900);
        }
        phrase.pcm.extend(vec![1; SECOND]);
        phrase
            .publish(&engine, &feed, dir.path(), 1, true)
            .await
            .unwrap();
        let c = feed.lock().unwrap();
        assert_eq!(c.turns()[1].raw_text, "was 245 very very small units.");
        assert_eq!(c.spans[&(5900, 1)].0, 10000);
        assert!(c.preview().is_empty());
    }

    #[tokio::test]
    async fn a_source_gap_finishes_the_carried_audio_before_new_input() {
        let dir = tempfile::tempdir().unwrap();
        let feed = Feed::default();
        let (tx, mut rx) = mpsc::channel(161);
        for n in (0..160).chain([180]) {
            tx.try_send(Packet {
                source: 1,
                ms: n * 50,
                pcm: vec![1000; SECOND / 20],
            })
            .unwrap();
        }
        drop(tx);
        stream(
            1,
            &mut rx,
            &feed,
            dir.path(),
            split_number_engine().await,
            true,
        )
        .await
        .unwrap();
        let c = feed.lock().unwrap();
        assert_eq!(c.spans[&(4900, 1)].0, 8000);
        assert_eq!(c.spans[&(9000, 1)].0, 9050);
        assert_eq!(c.turns()[2].raw_text, "New input.");
    }

    #[test]
    fn timed_boundary_uses_a_pause_instead_of_a_short_abbreviation() {
        let mut r = Reading {
            text: "Next we asked Dr. Lee".into(),
            continuations: vec![3],
            ended: true,
            words: vec![
                ("Next".into(), 0, 1450),
                ("we".into(), 1450, 3260),
                ("asked".into(), 3700, 5100),
                ("Dr.".into(), 5150, 6290),
                ("Lee".into(), 6300, 8000),
            ],
        };
        let (split, cut) = r.sentence_cut(0, None).unwrap();
        assert_eq!((&r.text[..split], cut), ("Next we", 3500 * 24));
        r.words[2].1 = 3260;
        assert!(r.sentence_cut(0, None).is_none());

        // These are simulated Smart Turn responses, indexed by word.
        for (prefix, tail, continues) in [
            ("godz.", "dziesiątej", true),
            ("godz.", "10", true),
            ("Prof.", "Nowak", true),
            ("prof.", "Nowak", true),
            ("Tak.", "Teraz", false),
            ("gotowe.", "10", false),
        ] {
            r.text = format!("{prefix} {tail}");
            r.words = vec![(prefix.into(), 0, 5450), (tail.into(), 5500, 8000)];
            r.continuations = if continues { vec![0] } else { vec![] };
            assert_eq!(r.sentence_cut(0, None).is_none(), continues, "{}", r.text);
        }
    }

    #[test]
    fn microphone_carry_respects_mute_and_dictation() {
        let feed = Feed::default();
        assert!(can_carry(&feed, 0, 500, 8500));
        feed.lock().unwrap().mute.state = Some(true);
        assert!(!can_carry(&feed, 0, 500, 8500));
        assert!(can_carry(&feed, 1, 500, 8500));
        let mut c = feed.lock().unwrap();
        c.mute.state = Some(false);
        c.private = true;
        drop(c);
        assert!(!can_carry(&feed, 0, 500, 8500));
    }

    #[test]
    fn short_speech_survives_a_click_across_packet_boundaries() {
        let mut phrase = Phrase {
            pcm: vec![0; SECOND],
            voiced: 2,
            ..Default::default()
        };
        phrase.pcm[1080..1320].fill(4000);
        assert!(phrase.isolated_click());
        phrase.pcm[1500..3900].fill(1500);
        assert!(!phrase.isolated_click());
        phrase.pcm.fill(500);
        assert!(!phrase.isolated_click());
    }

    #[tokio::test]
    #[ignore = "Local Polish recording with a sentence crossing the 8 s cutoff"]
    async fn polish_boundary_replay() {
        let path =
            PathBuf::from(std::env::var_os("MINUTA_BOUNDARY_DIR").unwrap()).join("audio.flac");
        let packets = crate::audio::replay_packets(&path);
        let (tx, mut rx) = mpsc::channel(packets.len());
        for packet in packets
            .into_iter()
            .filter(|p| p.source == 1 && p.ms < 204000)
        {
            tx.try_send(packet).unwrap();
        }
        drop(tx);
        let dir = tempfile::tempdir().unwrap();
        let feed = Feed::default();
        stream(
            1,
            &mut rx,
            &feed,
            dir.path(),
            Engine::start().await.unwrap(),
            true,
        )
        .await
        .unwrap();
        let c = feed.lock().unwrap();
        assert!(c.error.is_none());
        if let Some(path) = std::env::var_os("MINUTA_BOUNDARY_EXPECTED") {
            let expected = std::fs::read_to_string(path).unwrap();
            let raw = c
                .turns()
                .into_iter()
                .map(|t| t.raw_text)
                .collect::<Vec<_>>()
                .join(" ");
            let words = |s: &str| {
                s.split(|c: char| !c.is_alphanumeric())
                    .filter(|s| !s.is_empty())
                    .map(str::to_lowercase)
                    .collect::<Vec<_>>()
            };
            let (actual, expected) = (words(&raw), words(&expected));
            assert!(!expected.is_empty());
            assert_eq!(actual.len(), expected.len());
            for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
                assert!(a == &b, "unexpected word at position {i}");
            }
        } else {
            let speech = crate::notes::speech(&c.transcript(), &c.turns());
            for phrase in ["trzyma się twardo", "szybka operacja", "ormus, tkwi"] {
                assert_eq!(speech.to_lowercase().matches(phrase).count(), 1, "{phrase}");
            }
        }
        let ranges = c
            .spans
            .iter()
            .map(|(&(a, _), &(b, _))| (a, b))
            .collect::<Vec<_>>();
        if let Some(path) = std::env::var_os("MINUTA_BOUNDARY_INTERVALS") {
            let expected: Vec<(u64, u64)> =
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!(ranges, expected);
        }
        assert!(ranges.windows(2).all(|p| p[0].1 <= p[1].0));
    }

    #[tokio::test]
    #[ignore = "Local dual-channel Minuta test recording via MINUTA_FLOW_DIR"]
    async fn home_office_echo_replay() {
        let path = PathBuf::from(std::env::var_os("MINUTA_FLOW_DIR").unwrap()).join("audio.flac");
        let packets = crate::audio::replay_packets(&path);
        let (tx, mut rx) = mpsc::channel(packets.len());
        for packet in packets.into_iter().filter(|p| p.source == 0) {
            tx.try_send(packet).ok().unwrap();
        }
        drop(tx);
        let dir = tempfile::tempdir().unwrap();
        let feed = Feed::default();
        stream(
            0,
            &mut rx,
            &feed,
            dir.path(),
            Engine::start().await.unwrap(),
            true,
        )
        .await
        .unwrap();
        let c = feed.lock().unwrap();
        assert!(c.error.is_none());
        let starts = c.lines.keys().map(|k| k.0).collect::<Vec<_>>();
        println!("Mic turns {} at {starts:?}", starts.len());
        for (lo, hi) in [
            (118850, 124000),
            (130000, 139000),
            (372600, 373750),
            (445000, 447000),
        ] {
            assert!(
                !starts.iter().any(|t| (lo..hi).contains(t)),
                "unexpected mic turn near {lo}"
            );
        }
        for ms in [
            116150, 124100, 126800, 143950, 155900, 181800, 203200, 221650, 373800, 491000, 627450,
        ] {
            assert!(
                starts.iter().any(|t| t.abs_diff(ms) <= 500),
                "missing speech near {ms}"
            );
        }
    }

    #[test]
    fn recovery_changes_the_outage_notice_and_preserves_other_errors() {
        let feed = Feed::default();
        for error in [failed(), missing(), failed()] {
            feed.lock().unwrap().error = Some(error);
            mark_recovered(&feed);
            assert_eq!(feed.lock().unwrap().error, Some(recovered()));
        }
        feed.lock().unwrap().error = Some("Storage error".into());
        mark_recovered(&feed);
        assert_eq!(feed.lock().unwrap().error.as_deref(), Some("Storage error"));
    }

    #[test]
    fn previews_require_agreement_and_can_correct_a_word() {
        assert_eq!(agreed("", "Słowo"), 0);
        assert_eq!(agreed("Zażółć gęślą", "Zażółć gęślą!"), "Zażółć".len());
        assert_eq!(agreed("two days", "two days remain"), 8);
        assert_eq!(agreed("one day", "one"), 3);
        assert_eq!(agreed("not ready", "ready"), 0);
    }
    #[test]
    fn phrase_boundaries_keep_preroll_and_cap_narration() {
        let mut phrase = Phrase::default();
        let packet = |n: u64| Packet {
            source: 1,
            ms: n * 50,
            pcm: vec![0; 1200],
        };
        for n in 0..15 {
            assert!(!phrase.push(&packet(n), false, true));
        }
        assert_eq!(phrase.pcm.len(), 8 * 1200);
        assert!(!phrase.push(&packet(15), true, true));
        assert_eq!(phrase.start, Some(350));
        for n in 16..31 {
            assert_eq!(phrase.push(&packet(n), false, true), n == 30);
        }
        let mut sustained = Phrase::default();
        for n in 0..160 {
            assert_eq!(sustained.push(&packet(n), true, true), n == 159);
        }
    }

    #[tokio::test]
    async fn local_agent_distinguishes_decoder_backlog_from_quiet_and_lost_input() {
        let dir = tempfile::tempdir().unwrap();
        let feed = Feed::default();
        feed.lock().unwrap().connected[1] = true;
        let (engine, _) = mock::engine(&feed, dir.path(), vec![(None, true)]);
        // Hold the shared decoder as the other channel can do during a preview.
        let busy = engine.slot.clone().lock_owned().await;
        let (tx, mut rx) = mpsc::channel(64);
        let driver = async {
            let send = |n: u64, sample| {
                tx.try_send(Packet {
                    source: 1,
                    ms: n * 50,
                    pcm: vec![sample; 1200],
                })
                .unwrap();
            };
            let processed = async |expected| {
                while feed.lock().unwrap().remote_processed != expected {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
            };
            for n in 0..20 {
                send(n, 3000);
            }
            processed(Some(1000)).await;
            // Another second of uninterrupted speech queues during the decode.
            for n in 20..40 {
                send(n, 3000);
            }
            tokio::time::sleep(Duration::from_millis(800)).await;
            {
                let c = feed.lock().unwrap();
                assert_eq!(
                    (c.remote_processed, c.remote_speech_end),
                    (Some(1000), Some(1000))
                );
                assert!(
                    c.agent_speaking(2000),
                    "queued speech should keep collection active"
                );
            }
            drop(busy);
            for n in 40..54 {
                send(n, 0);
            }
            processed(Some(2700)).await;
            assert!(feed.lock().unwrap().agent_speaking(3700));
            send(54, 0);
            processed(Some(2750)).await;
            assert!(!feed.lock().unwrap().agent_speaking(3750));
            send(55, 3000);
            processed(Some(2800)).await;
            {
                let mut c = feed.lock().unwrap();
                assert!(c.agent_speaking(3800));
                c.connected[1] = false;
                assert!(!c.agent_speaking(3800));
                c.connected[1] = true;
            }
            // No packets while paused. The receiver expires even on a frozen
            // recording clock, and the next voiced packet starts fresh.
            processed(None).await;
            assert!(!feed.lock().unwrap().agent_speaking(3800));
            send(56, 3000);
            processed(Some(2850)).await;
            assert!(feed.lock().unwrap().agent_speaking(3850));
            drop(tx);
        };
        timeout(Duration::from_secs(10), async {
            let (result, ()) =
                tokio::join!(stream(1, &mut rx, &feed, dir.path(), engine, true), driver);
            result.unwrap();
        })
        .await
        .unwrap();
        assert!(!feed.lock().unwrap().agent_speaking(3850));
    }

    #[test]
    fn smart_turn_defers_analysis_without_hiding_text() {
        let dir = tempfile::tempdir().unwrap();
        let feed = Feed::default();
        live::local_partial(&feed, 1, "Hello world", 0, 2000, 5);
        assert!(feed.lock().unwrap().transcript().is_empty());
        live::local_final(&feed, dir.path(), 1, 0..2260, "Hello world", false, vec![]);
        let c = feed.lock().unwrap();
        assert!(c.preview().is_empty());
        assert!(c.transcript().contains("Hello world"));
        assert_eq!(c.defer_turn, Some(c.turns[&(0, 1)].turn_id));
        drop(c);
        live::local_final(&feed, dir.path(), 0, 2500..3200, "Hi", true, vec![]);
        assert_eq!(feed.lock().unwrap().defer_turn, None);
    }

    fn process(slot: &mut Slot) -> &mut Child {
        slot.worker.as_mut().unwrap()._child.as_mut().unwrap()
    }

    #[tokio::test]
    #[ignore = "Requires the local Cohere runtime"]
    async fn cohere_worker_recovery() {
        let engine = Engine::start().await.unwrap();
        let other = engine.clone();
        let silence = vec![0; SECOND];
        engine.decode(&silence, 0).await.unwrap();
        let pid = process(&mut *engine.slot.lock().await).id().unwrap();
        // Poll once, then drop the dictation wait while its task owns the pipe.
        tokio::select! {
            biased;
            _ = other.decode(&silence,0) => panic!("worker finished synchronously"),
            _ = std::future::ready(()) => {}
        }
        assert_eq!(process(&mut *engine.slot.lock().await).id(), Some(pid));
        process(&mut *engine.slot.lock().await)
            .kill()
            .await
            .unwrap();
        let (mic, playback) =
            tokio::join!(engine.decode(&silence, ASSESS), other.decode(&silence, 0));
        mic.unwrap();
        assert!(playback.unwrap().ended);
        assert!(engine.slot.lock().await.worker.is_some());

        let dir = tempfile::tempdir().unwrap();
        let feed = Feed::default();
        let (tx, mut rx) = mpsc::channel(64);
        {
            let mut slot = engine.slot.lock().await;
            slot.worker = None;
            slot.failed_starts = 2;
        }
        // Three phrases. The first two starts fail. The third should
        // successfully reach the worker on this same input channel.
        for n in 0..39 {
            tx.send(Packet {
                source: 0,
                ms: n * 50,
                pcm: vec![if n % 13 == 0 { 1000 } else { 0 }; 1200],
            })
            .await
            .unwrap();
        }
        drop(tx);
        stream(0, &mut rx, &feed, dir.path(), engine.clone(), false)
            .await
            .unwrap();
        assert_eq!(feed.lock().unwrap().error, Some(recovered()));
        let slot = engine.slot.lock().await;
        assert!(slot.worker.is_some());
        assert_eq!(slot.failures, 0);
    }

    #[tokio::test]
    #[ignore = "Installed Cohere runtime and the M4 recording. Local processing only."]
    async fn cohere_echo_replay() {
        let engine = Engine::start().await.unwrap();
        let path =
            PathBuf::from(std::env::var_os("MINUTA_COMMENTARY_DIR").unwrap()).join("audio.flac");
        let packets = crate::audio::replay_packets(&path);
        let feed = Feed::default();
        let dir = tempfile::tempdir().unwrap();
        // Two simultaneous lanes, real pacing and the live echo filter. Keep
        // the end of local commentary and the start of playback only.
        let (a, mut mic) = mpsc::channel(240);
        let (b, mut output) = mpsc::channel(240);
        let push = async {
            let start = tokio::time::Instant::now();
            let mut draft = false;
            for p in packets
                .into_iter()
                .filter(|p| (128000..202000).contains(&p.ms))
            {
                tokio::time::sleep_until(start + Duration::from_millis(p.ms - 128000)).await;
                draft |= !feed.lock().unwrap().preview().is_empty();
                if p.source == 0 {
                    a.send(p).await.unwrap()
                } else {
                    b.send(p).await.unwrap()
                }
            }
            drop((a, b));
            assert!(draft);
        };
        let (_, one, two) = tokio::join!(
            push,
            stream(0, &mut mic, &feed, dir.path(), engine.clone(), true),
            stream(1, &mut output, &feed, dir.path(), engine, true)
        );
        one.unwrap();
        two.unwrap();
        let c = feed.lock().unwrap();
        let mut counts = [0; 3];
        for &(ms, ch) in c.lines.keys() {
            counts[if ch == 1 {
                2
            } else {
                usize::from(ms >= 180000)
            }] += 1;
        }
        println!("Local speech, playback leaking into mic, computer turns: {counts:?}");
        assert!(counts[0] > 0 && counts[2] > 0);
        assert_eq!(counts[1], 0);
        assert!(c.preview().is_empty());
    }
}
