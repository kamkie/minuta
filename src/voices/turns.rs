//! A single warmed WhisperX process runs alongside the live activity detector.
//! Complete turns supply word boundaries and local speaker comparisons.
use super::evidence::Sample;
use super::*;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
};
use tokio::{
    process::{Child, ChildStdin, ChildStdout},
    sync::oneshot,
};

#[derive(Default)]
struct Audio(VecDeque<(u64, Vec<i16>)>);

impl Audio {
    fn push(&mut self, p: &Packet) {
        self.0.push_back((p.ms, p.pcm.clone()));
        // Cover model startup without retaining the entire recording.
        while self.0.len() > 1800 {
            self.0.pop_front();
        }
    }

    fn clip(&self, start: u64, end: u64) -> Option<Vec<i16>> {
        let mut next = start;
        let mut pcm = Vec::with_capacity(((end - start) * 24) as usize);
        for (ms, samples) in &self.0 {
            let until = ms + samples.len() as u64 / 24;
            if until <= next {
                continue;
            }
            if *ms > next {
                return None;
            }
            let stop = until.min(end);
            pcm.extend_from_slice(
                &samples[((next - ms) * 24) as usize..((stop - ms) * 24) as usize],
            );
            next = stop;
            if next == end {
                return Some(pcm);
            }
        }
        None
    }
}

struct Process {
    child: Child,
    input: ChildStdin,
    output: tokio::io::Lines<BufReader<ChildStdout>>,
}

// The app owns one unused process. Dropping this handle also cancels a load
// in progress. Once claimed, the recording owns it until Stop.
pub struct Preload {
    request: oneshot::Sender<()>,
    task: JoinSet<Option<Process>>,
    #[cfg(test)]
    pub ready: oneshot::Receiver<()>,
}

impl Preload {
    pub fn schedule(rt: &tokio::runtime::Handle, languages: Vec<String>) -> Self {
        let (request, mut claimed) = oneshot::channel();
        let mut task = JoinSet::new();
        #[cfg(test)]
        let (notify, ready) = oneshot::channel();
        task.spawn_on(
            async move {
                // Starting a recording immediately skips the idle delay.
                let early = tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(1)) => false,
                    result = &mut claimed => { result.ok()?; true }
                };
                let root = nemotron::runtime()?;
                let process = launch(&root, &languages).await.ok()?;
                #[cfg(test)]
                let _ = notify.send(());
                if !early {
                    timeout(Duration::from_secs(600), claimed)
                        .await
                        .ok()?
                        .ok()?;
                }
                Some(process)
            },
            rt,
        );
        Self {
            request,
            task,
            #[cfg(test)]
            ready,
        }
    }

    async fn claim(mut self) -> Option<Process> {
        self.request.send(()).ok()?;
        self.task.join_next().await?.ok()?
    }
}

pub(super) struct Aligner {
    audio: Arc<Mutex<Audio>>,
    task: JoinSet<()>,
}

impl Aligner {
    pub fn start(root: PathBuf, feed: &Feed, dir: &Path) -> Self {
        let mut task = JoinSet::new();
        let audio = Arc::new(Mutex::new(Audio::default()));
        let preload = feed.lock().unwrap().preload.take();
        let (buffer, feed, dir) = (audio.clone(), feed.clone(), dir.to_owned());
        task.spawn(async move {
            let mut warm = match preload {
                Some(p) => p.claim().await,
                None => None,
            };
            let mut tried = BTreeMap::new();
            for attempt in 0..3 {
                if run_aligner(&root, &feed, &dir, &buffer, &mut tried, warm.take())
                    .await
                    .is_ok()
                {
                    return;
                }
                feed.lock().unwrap().voices.deferred = true;
                crate::diagnostics::speech(&dir, "live_alignment_failed", 1, 0, false);
                if attempt < 2 {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        });
        Self { audio, task }
    }
    pub fn offer(&self, p: &Packet) {
        self.audio.lock().unwrap().push(p);
    }
    pub async fn finish(mut self) {
        self.task.shutdown().await;
    }
}

struct Job {
    start: u64,
    end: u64,
    id: u64,
    text: String,
    header: Vec<u8>,
    voice: Option<usize>,
}

impl Timeline {
    fn frames(&self, start: u64, end: u64) -> Vec<i8> {
        let base = start / 80;
        let mut frames = vec![0; (end.div_ceil(80) - base) as usize];
        let i = self.spans.partition_point(|&(_, b, _)| b <= start);
        for &(a, b, id) in self.spans[i..].iter().take_while(|&&(a, _, _)| a < end) {
            for frame in a.max(start) / 80..b.min(end).div_ceil(80) {
                let slot = &mut frames[(frame - base) as usize];
                let value = if id == 0 { -1 } else { id as i8 };
                *slot = if *slot == 0 || *slot == value {
                    value
                } else {
                    -1
                };
            }
        }
        frames
    }
}

// Inspect the final snapshot after both producers have drained. A late
// caption or an earlier failed split can outlive the background aligner.
pub(super) fn needs_split(c: &crate::live::Captions) -> bool {
    next_job(c, 0, &mut BTreeMap::new(), false).is_some()
}

fn next_job(
    c: &crate::live::Captions,
    recent: u64,
    tried: &mut BTreeMap<u64, (u64, u64, String)>,
    compare: bool,
) -> Option<Job> {
    tried.retain(|start, _| *start >= recent);
    for (&(start, source), row) in c.turns.range((recent, 0)..) {
        if source != 1
            || c.assigned.is_some()
            || c.corrections.contains_key(&start)
            || row.manual_edit.is_some()
            || row.resegment.is_some()
            || row.attribution.is_some()
            || !row.dialogue.is_empty()
        {
            continue;
        }
        let Some(&(end, _)) = c.spans.get(&(start, 1)) else {
            continue;
        };
        let text = row.visible();
        if end <= start
            || end - start > 30_000
            || end > c.voices.through
            || tried
                .get(&start)
                .is_some_and(|(id, b, old)| *id == row.turn_id && *b == end && old == text)
        {
            continue;
        }
        tried.insert(start, (row.turn_id, end, text.into()));
        let mixed = c.voices.mixed(start, end).is_some();
        let voice = if !mixed && compare && (750..=12000).contains(&(end - start)) {
            c.voices
                .number(start, end)
                .map(|id| (id - c.voices.offset) as usize)
                .filter(|v| (1..=8).contains(v))
        } else {
            None
        };
        if voice.is_none() && (!mixed || text.split_whitespace().nth(1).is_none()) {
            continue;
        }
        let previous = c
            .turns
            .range(..(start, source))
            .next_back()
            .map(|(_, r)| r.visible())
            .unwrap_or_default();
        let mut header = if voice.is_some() {
            serde_json::json!({"duration":end-start,"embedding":true})
        } else {
            serde_json::json!({
                "duration":end-start,"shift":start%80,"frames":c.voices.frames(start,end),
                "languages":c.languages,"text":text,"previous":previous
            })
        }
        .to_string()
        .into_bytes();
        header.push(b'\n');
        return Some(Job {
            start,
            end,
            id: row.turn_id,
            text: text.into(),
            header,
            voice,
        });
    }
    None
}

fn compare_turns(feed: &Feed, dir: &Path, samples: &mut Vec<Sample>, new: Sample) {
    let mut c = feed.lock().unwrap();
    if c.assigned.is_some() {
        return;
    }
    samples.retain(|s| new.start.abs_diff(s.start) <= 90_000 && new.start != s.start);
    samples.push(new);
    samples.retain(|s| {
        c.spans
            .get(&(s.start, 1))
            .is_some_and(|&(end, _)| end == s.end)
            && c.voices.number(s.start, s.end) == Some(c.voices.offset + s.voice as u64)
            && c.can_revise_voice(s.start)
            && c.turns
                .get(&(s.start, 1))
                .is_some_and(|row| row.dialogue.is_empty())
    });
    let mut changed = false;
    for sample in samples.iter() {
        // Give the short rolling rescore priority while it can see this turn.
        if c.voices.through < sample.end + 22_000 {
            continue;
        }
        let Some(voice) = sample.consensus(samples).filter(|&v| v != sample.voice) else {
            continue;
        };
        let spans = &mut c.voices.spans;
        let from = spans.partition_point(|&(_, end, _)| end <= sample.start);
        let to = spans.partition_point(|&(start, _, _)| start < sample.end);
        let region = &mut spans[from..to];
        if region.iter().any(|&(a, b, id)| {
            a < sample.start || b > sample.end || (id != 0 && id != sample.voice)
        }) {
            continue;
        }
        for (_, _, id) in region {
            if *id != 0 {
                *id = voice;
            }
        }
        changed = true;
    }
    if changed {
        c.voices.revision += 1;
        c.checkpoint(dir);
    }
}

async fn launch(root: &Path, languages: &[String]) -> io::Result<Process> {
    let mut cmd = Command::new(root.join("env/Scripts/python.exe"));
    cmd.current_dir(root)
        .args([
            "-I",
            "-B",
            "-u",
            "-c",
            include_str!("../nemotron.py"),
            "--turns",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let mut child = cmd.spawn()?;
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let languages = serde_json::to_string(languages)?;
    input.write_all(format!("{languages}\n").as_bytes()).await?;
    if timeout(Duration::from_secs(90), output.next_line())
        .await??
        .as_deref()
        != Some("ready")
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Process {
        child,
        input,
        output,
    })
}

async fn run_aligner(
    root: &Path,
    feed: &Feed,
    dir: &Path,
    audio: &Mutex<Audio>,
    tried: &mut BTreeMap<u64, (u64, u64, String)>,
    warm: Option<Process>,
) -> io::Result<()> {
    let Process {
        mut child,
        mut input,
        mut output,
    } = match warm {
        Some(process) => process,
        None => {
            let languages = feed.lock().unwrap().languages.clone();
            launch(root, &languages).await?
        }
    };
    feed.lock().unwrap().voices.deferred = false;
    let mut comparisons = Vec::new();
    let compare =
        root.join("embedding.onnx").is_file() || root.join("../pyannote/embedding.onnx").is_file();
    loop {
        if child.try_wait()?.is_some() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let recent = audio.lock().unwrap().0.front().map_or(0, |p| p.0);
        let next = next_job(&feed.lock().unwrap(), recent, tried, compare);
        let Some(job) = next else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let Some(samples) = audio.lock().unwrap().clip(job.start, job.end) else {
            continue;
        };
        let bytes: Vec<_> = samples.into_iter().flat_map(i16::to_le_bytes).collect();
        let reply = timeout(Duration::from_secs(60), async {
            input.write_all(&job.header).await?;
            input.write_all(&bytes).await?;
            output.next_line().await
        })
        .await??
        .ok_or(io::ErrorKind::UnexpectedEof)?;
        let reply = if reply == "loading" {
            timeout(Duration::from_secs(90), output.next_line())
                .await??
                .ok_or(io::ErrorKind::UnexpectedEof)?
        } else {
            reply
        };
        if let Some(voice) = job.voice {
            if let Some(vector) =
                serde_json::from_str::<Option<Vec<f32>>>(&reply)?.filter(|v| v.len() == 256)
            {
                compare_turns(
                    feed,
                    dir,
                    &mut comparisons,
                    Sample {
                        start: job.start,
                        end: job.end,
                        voice,
                        reference: true,
                        cluster: None,
                        vector,
                    },
                );
            }
            continue;
        }
        let Some(mut words) = serde_json::from_str::<Option<WordLabels>>(&reply)? else {
            feed.lock().unwrap().voices.deferred = true;
            crate::diagnostics::speech(dir, "live_alignment_deferred", 1, job.start, false);
            continue;
        };
        feed.lock().unwrap().voices.deferred = false;
        if words.is_empty() {
            continue;
        }
        if words.len() != job.text.split_whitespace().count()
            || words.windows(2).any(|p| p[0].0 > p[1].0)
            || words
                .iter()
                .any(|&(ms, id)| ms >= job.end - job.start || id > 8)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut c = feed.lock().unwrap();
        // A FIFO rescore may have withdrawn this mixed turn during alignment.
        if c.voices.mixed(job.start, job.end).is_none() {
            continue;
        }
        for (ms, _) in &mut words {
            *ms += c.offset_ms + job.start;
        }
        let parts = crate::quality::dialogue::speaker_parts(&job.text, words, c.voices.offset);
        c.apply_split(dir, job.start, job.end, job.id, &job.text, parts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn joined_turn_is_excluded_from_alignment_jobs() {
        let mut c = crate::live::Captions::default();
        c.voices.separate = true;
        c.voices
            .extend(2000, vec![(0, 1000, 1), (1000, 2000, 2)])
            .unwrap();
        c.spans.insert((0, 1), (2000, 0));
        c.turns
            .insert((0, 1), crate::store::TranscriptTurn::new(1, "One two"));
        assert!(needs_split(&c));
        assert!(c.turns()[0].mixed_voices);
        c.turns.get_mut(&(0, 1)).unwrap().resegment = Some(crate::store::Resegmentation {
            group: vec![1, 2],
            text: "One two three".into(),
        });
        assert!(!needs_split(&c));
    }
    #[test]
    fn clip_requires_contiguous_packets() {
        let mut a = Audio::default();
        for ms in [0, 50, 150] {
            a.push(&Packet {
                ms,
                source: 1,
                pcm: vec![ms as i16; 1200],
            });
        }
        let x = a.clip(25, 75).unwrap();
        assert_eq!(x.len(), 1200);
        assert_eq!((x[599], x[600]), (0, 50));
        assert!(a.clip(0, 200).is_none());
    }
}
