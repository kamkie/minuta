//! Keep short answers in context. Each lane revises only its current block.
use crate::{audio::Packet, whisper};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Language {
    Polish,
    English,
    Auto,
}

impl Language {
    pub fn code(self) -> &'static str {
        match self {
            Self::Polish => "pl",
            Self::English => "en",
            Self::Auto => "auto",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "pl" => Some(Self::Polish),
            "en" => Some(Self::English),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }
}

const QUIET_SPEECH: whisper::Detection = whisper::Detection {
    threshold: 55,
    preroll: 8,
    silence: 15,
};
const MAX_SAMPLES: usize = 16 * 24_000;

#[derive(Clone, Default)]
pub struct Activity(Arc<[AtomicU64; 2]>);
impl Activity {
    pub fn observe(&self, p: &Packet) {
        if QUIET_SPEECH.voiced(p) {
            self.0[p.source].store(p.ms + 1, Ordering::Relaxed);
        }
    }
}

#[derive(Default)]
struct Block {
    start: u64,
    end: u64,
    pcm: Vec<i16>,
    published: String,
}
impl Block {
    fn append(&mut self, ms: u64, pcm: &[i16], other: u64) {
        // Keep the original samples and a bounded amount of silence around each
        // phrase. A speaker change, long gap or full window starts a new row.
        if self.pcm.is_empty()
            || other > self.start
            || ms.saturating_sub(self.end) > 12_000
            || self.pcm.len() + pcm.len() > MAX_SAMPLES
        {
            self.pcm.clear();
            self.published.clear();
            self.start = ms;
        }
        self.end = ms + pcm.len() as u64 / 24;
        self.pcm.extend_from_slice(pcm);
    }
}

// A longer decode can drop a phrase, especially with repeated answers.
// Keep the previous row and retry only the new audio if the revision regresses.
fn extends(previous: &str, next: &str) -> bool {
    let words = |s: &str| {
        s.split_whitespace()
            .map(|w| {
                w.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase()
            })
            .collect::<Vec<_>>()
    };
    let old = words(previous);
    let new = words(next);
    new.len() > old.len()
        && (old.len() < 3
            || old
                .iter()
                .take(3)
                .any(|w| new.iter().take(4).any(|v| w == v)))
}

async fn decode(root: &std::path::Path, pcm: &[i16], language: Language) -> Result<String, String> {
    whisper::recognize(
        root,
        &whisper::prepare_audio(pcm)?,
        language.code(),
        "",
        true,
    )
    .await
}

pub async fn stream(
    source: usize,
    rx: &mut tokio::sync::mpsc::Receiver<Packet>,
    language: Language,
    activity: Activity,
    mut publish: impl FnMut(u64, u64, Result<String, String>) -> Result<(), String>,
) -> Result<(), String> {
    let root = whisper::runtime()?;
    let mut block = Block::default();
    while let Some((ms, pcm)) = whisper::next_turn(rx, QUIET_SPEECH).await {
        block.append(ms, &pcm, activity.0[1 - source].load(Ordering::Relaxed));
        let mut result = decode(&root, &block.pcm, language).await;
        if !block.published.is_empty()
            && let Ok(next) = &result
            && !extends(&block.published, next)
        {
            block = Block::default();
            block.append(ms, &pcm, 0);
            result = decode(&root, &block.pcm, language).await;
        }
        if let Ok(text) = &result {
            block.published.clone_from(text);
        }
        if !matches!(&result,Ok(s) if s.is_empty()) {
            publish(block.start, block.end, result)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn revisions_must_add_speech_and_keep_context() {
        assert!(extends(
            "Dzień dobry, zaczynamy.",
            "Dzień dobry. Zaczynamy od budżetu."
        ));
        assert!(!extends("Dzień dobry, zaczynamy.", "Zaczynamy."));
        assert!(!extends("Dzień dobry, zaczynamy.", "Termin jest w środę."));
        assert!(!extends("Tak.", "Tak."));
    }

    #[test]
    fn short_phrases_keep_context_until_the_speaker_changes() {
        let mut b = Block::default();
        b.append(100, &[1; 2400], 0);
        b.append(5200, &[2; 2400], 0);
        assert_eq!((b.start, b.end, b.pcm.len()), (100, 5300, 4800));
        b.append(7200, &[3; 2400], 5600);
        assert_eq!((b.start, b.end, b.pcm.len()), (7200, 7300, 2400));
        b.append(25000, &[4; 2400], 5600);
        assert_eq!(b.start, 25000);
        b.append(26000, &vec![1; MAX_SAMPLES], 0);
        assert_eq!(b.start, 26000);
    }

    #[tokio::test]
    async fn quiet_speech_survives_the_gate_and_silence_flushes_it() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        for n in 0..50 {
            tx.send(Packet {
                source: 0,
                ms: n * 50,
                pcm: vec![if (16..32).contains(&n) { 85 } else { 0 }; 1200],
            })
            .await
            .unwrap();
        }
        drop(tx);
        let (ms, pcm) = whisper::next_turn(&mut rx, QUIET_SPEECH).await.unwrap();
        assert_eq!(ms, 400);
        assert_eq!(pcm.len(), (8 + 16 + 15) * 1200);
        assert!(whisper::next_turn(&mut rx, QUIET_SPEECH).await.is_none());
    }
}
