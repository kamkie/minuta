//! Persistent alignment between transcript lines and the actual recording clock.
use crate::{
    live::{self, Captions, Settings},
    recording,
    store::{self, Result},
};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

const MISSING_SPEECH_MS: u64 = 650;
mod astra;
mod astra_agent;
#[expect(
    dead_code,
    reason = "Codex threads are never deleted or seeded with items by Minuta"
)]
mod astra_agent_rpc;
mod astra_api;
mod astra_codex;
mod astra_delta;
mod listener;
pub use astra::{read_clip, reinterpret_astra, rolling::Rolling};
pub use astra_agent::{
    Activity, Agent, AgentAudio, AgentOptions, Command, Config as AgentConfig, DrainReview,
    LiveInterruption, thread_name,
};
pub use astra_agent_rpc::{AgentKind, Function, NamespaceTool, ToolCall, ToolSpec, WebSearch};
pub use astra_codex::review_login;
pub use astra_delta::{Bill, ToolRequest, ToolSource};
pub use listener::Listener;

#[cfg(test)]
pub(crate) fn replay_clip_ids(dir: &Path) -> Vec<u64> {
    let doc = store::document(dir).unwrap();
    let meeting = store::read(dir).unwrap();
    let archive = Archive::load(dir, &doc.transcript, meeting.duration, &meeting.language).unwrap();
    archive
        .sheet
        .turns
        .iter()
        .filter(|t| {
            t.file == archive.latest
                && astra::eligible(t)
                && !t.masked_speech()
                && t.end - t.start <= 30_000
        })
        .filter_map(|t| {
            t.layer
                .as_ref()
                .filter(|r| !r.private_audio && !r.hidden())
                .map(|r| r.turn_id)
        })
        .collect()
}

#[cfg(test)]
pub(crate) const LIVE_NOTE_GUIDES: [&str; 3] =
    [listener::GUIDE, astra_delta::GUIDE, astra_agent::GUIDE];
mod proposal;
pub use proposal::{Review, prepare_review};
pub enum AstraPass {
    Automatic(AstraBackend),
    Review(String),
}
pub mod context;
mod verification;
pub use verification::{Background, ProofUsage, review_reading};

/// Exact, per-session snapshots of live recognition results to check at stop.
pub type AudioChecks = std::collections::BTreeMap<u64, AudioCheck>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AstraBackend {
    Api,
    Codex,
    Rolling,
}

pub struct AudioCheck {
    pub raw: String,
    quotes: std::collections::BTreeSet<String>,
    reference: bool,
    cached: Option<(store::TurnSpan, String)>,
}

impl AudioCheck {
    fn cached_for(&self, turn: &Turn) -> Option<&(store::TurnSpan, String)> {
        let cached = self.cached.as_ref()?;
        // A later reference flag can require context the isolated job lacked.
        if self.reference
            && (turn.end.saturating_sub(turn.start) <= 2500 || cached.1.trim() == turn.text())
        {
            return None;
        }
        Some(cached)
    }

    fn overlaps_quote(&self, start: usize, len: usize) -> bool {
        self.quotes.iter().any(|quote| {
            self.raw
                .char_indices()
                .take_while(|(i, _)| *i < start + len)
                .any(|(i, _)| start < i + quote.len() && self.raw[i..].starts_with(quote))
        })
    }

    // Keep an independent spelling repair if the audio pass repeated the
    // original mistake. A changed or ambiguous span belongs to the audio.
    fn independent_span(
        &self,
        replacement: &str,
        span: &store::corrections::Span<'_>,
    ) -> Option<std::ops::Range<usize>> {
        let edit = span.edit;
        if edit.source != "memory" || self.overlaps_quote(span.raw.start, span.raw.len()) {
            return None;
        }
        if replacement == self.raw {
            return Some(span.raw.clone());
        }
        if !replacement.contains(&edit.heard) {
            return self.aligned_spelling(replacement, edit, span.raw.start);
        }
        let start = if self.raw.find(&edit.heard) == self.raw.rfind(&edit.heard) {
            let at = replacement.find(&edit.heard)?;
            (replacement.rfind(&edit.heard) == Some(at)).then_some(at)?
        } else {
            // A recheck can change another occurrence. Locate this one
            // from an intact edge, including the complete heard phrase.
            let prefix = replacement
                .starts_with(&self.raw[..span.raw.end])
                .then_some(span.raw.start);
            let suffix = replacement
                .strip_suffix(&self.raw[span.raw.start..])
                .map(str::len);
            match (prefix, suffix) {
                (Some(a), Some(b)) if a != b => return None,
                _ => prefix.or(suffix)?,
            }
        };
        let end = start + edit.heard.len();
        (!replacement[..start].ends_with(char::is_alphanumeric)
            && !replacement[end..].starts_with(char::is_alphanumeric))
        .then_some(start..end)
    }

    fn preserve_wording(&self, replacement: &mut String, edits: &[store::Correction], shown: &str) {
        let Some(spans) = store::corrections::replay(&self.raw, shown, edits) else {
            return;
        };
        let mut changes = spans
            .iter()
            .filter_map(|span| {
                self.independent_span(replacement, span)
                    .map(|range| (range, &span.edit.likely))
            })
            .collect::<Vec<_>>();
        changes.sort_by_key(|(r, _)| r.start);
        let mut limit = replacement.len();
        for (range, likely) in changes.into_iter().rev() {
            if range.end <= limit {
                limit = range.start;
                replacement.replace_range(range, likely);
            }
        }
    }
}

pub fn merge_audio_checks(
    checks: &mut AudioChecks,
    incoming: impl IntoIterator<Item = (u64, AudioCheck)>,
) {
    for (id, mut check) in incoming {
        if let Some(current) = checks.get_mut(&id)
            && current.raw == check.raw
        {
            current.quotes.append(&mut check.quotes);
            current.reference |= check.reference;
        } else {
            checks.insert(id, check);
        }
    }
}

pub fn audio_checks(data: &serde_json::Value, turns: &[serde_json::Value]) -> AudioChecks {
    let mut checks = AudioChecks::new();
    let flags = data["audio_checks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|check| {
            let id = check["turn_id"].as_u64()?;
            let quote = check["quote"].as_str()?.trim();
            if quote.is_empty()
                || !matches!(
                    check["issue"].as_str()?,
                    "missing_value"
                        | "conflict"
                        | "ambiguous_unit"
                        | "unclear_reference"
                        | "unclear_wording"
                )
            {
                return None;
            }
            let turn = turns.iter().find(|t| {
                t["turn_id"] == id
                    && t["muted"] != true
                    && (t["display_text"].is_null() || t["memory_edit"] == true)
            })?;
            let text = turn["text"].as_str()?;
            text.contains(quote).then(|| {
                (
                    id,
                    AudioCheck {
                        cached: None,
                        raw: text.to_owned(),
                        quotes: [quote.to_owned()].into(),
                        reference: check["issue"] == "unclear_reference",
                    },
                )
            })
        });
    merge_audio_checks(&mut checks, flags);
    checks
}

// A compressed term or isolated fragment can hide more than a spelling
// change. Check the original audio even if the same reply omitted its flag.
pub fn check_shortened_references(checks: &mut AudioChecks, edits: &[store::TranscriptTurn]) {
    for row in edits {
        let Some(combined) = &row.correction else {
            continue;
        };
        let changes = if row.memory_edits.is_empty() {
            std::slice::from_ref(combined)
        } else {
            &row.memory_edits
        };
        for edit in changes {
            let joined = |text: &str| text.split_whitespace().collect::<String>().to_lowercase();
            if edit.likely.split_whitespace().count() < edit.heard.split_whitespace().count()
                && joined(&edit.likely) != joined(&edit.heard)
                && (edit.vocabulary
                    || (edit.heard == row.raw_text && edit.likely.split_whitespace().count() == 1))
            {
                merge_audio_checks(
                    checks,
                    [(
                        row.turn_id,
                        AudioCheck {
                            cached: None,
                            raw: row.raw_text.clone(),
                            // If audio repeats the original words, the
                            // shortening must not override that confirmation.
                            quotes: [edit.heard.clone()].into(),
                            reference: true,
                        },
                    )],
                );
            }
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Turn {
    pub start: u64,
    pub end: u64,
    pub source: usize,
    offset: u64,
    file: String,
    voiced: u64,
    pub line: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    filtered: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    private_audio: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    muted_ranges: Vec<(u64, u64)>,
    // Protect completed windows during this Stop's standard fallback only.
    #[serde(skip)]
    astra_done: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    live_checked: bool,
    #[serde(default)]
    layer: Option<store::TranscriptTurn>,
    manual: bool,
    repaired: bool,
    estimated: bool,
    #[serde(default)]
    remote: Option<String>,
}
impl Turn {
    fn masked_speech(&self) -> bool {
        let start = self.start.saturating_sub(self.offset);
        let end = self.end.saturating_sub(self.offset);
        self.source == 0 && self.muted_ranges.iter().any(|&(a, b)| a < end && b > start)
    }

    fn parts(&self) -> Option<(&str, &str)> {
        store::TranscriptTurn::split_body(self.line.split_once("] ")?.1)
    }
    // A live correction changes only the words and keeps the recognized text.
    fn corrected_to(&self, row: &store::TranscriptTurn, line: &str) -> bool {
        fn label(s: &str) -> &str {
            store::TranscriptTurn::split_body(s).map_or(s, |(label, _)| label)
        }
        row.manual_edit.is_none()
            && row.visible() == store::TranscriptTurn::words(line)
            && label(&self.line) == label(line)
            && self
                .layer
                .as_ref()
                .is_none_or(|old| old.raw_text == row.raw_text)
    }
    fn speaker(&self) -> &str {
        self.parts().map_or(
            if self.source == 0 {
                "Ja"
            } else {
                self.remote.as_deref().unwrap_or("Rozmówcy")
            },
            |p| p.0,
        )
    }
    fn text(&self) -> &str {
        self.parts().map_or("", |p| p.1)
    }
    fn format_line(&self, name: &str, text: &str) -> String {
        format!(
            "[{:02}:{:02}] {name} · {text}",
            self.start / 60000,
            self.start / 1000 % 60
        )
    }
    fn named_split(&self) -> bool {
        self.layer
            .as_ref()
            .is_some_and(store::TranscriptTurn::named_split)
    }

    fn can_attribute(&self) -> bool {
        !self.astra_done
            && self
                .layer
                .as_ref()
                .is_none_or(|r| r.resegment.is_none() && r.attribution.is_none())
            && !self.manual
            && !self.named_split()
            && self.source == 1
            && !self.line.is_empty()
            && self.remote.is_none()
            && crate::speakers::automatic_label(self.speaker())
    }
    fn rename(&mut self, name: &str) {
        if !self.manual && self.source == 1 && self.parts().is_some() {
            if let Some(row) = &mut self.layer {
                row.lock_speaker();
            }
            self.line = self.format_line(name, self.text());
            self.manual = true;
        }
    }
    fn needs_audio_check(&self, checks: &AudioChecks) -> bool {
        !self.repaired
            && !self.estimated
            && !live::muted_line(&self.line)
            && self.end.saturating_sub(self.start) <= 30_000
            && self.layer.as_ref().is_some_and(|r| {
                r.manual_edit.is_none()
                    && r.correction.as_ref().is_none_or(|c| c.source == "memory")
                    && checks
                        .get(&r.turn_id)
                        .is_some_and(|check| check.raw == r.raw_text)
                    && self.text() == r.visible()
            })
    }

    fn apply_repair(&mut self, repaired: String) {
        if let Some(row) = &mut self.layer {
            let reason = if row.short_reference() {
                "short_reference"
            } else {
                "repair"
            };
            row.remember_evidence();
            row.display_text = repaired.clone();
            row.memory_edits.clear();
            row.correction = Some(store::Correction {
                vocabulary: false,
                heard: row.raw_text.clone(),
                likely: repaired.clone(),
                reason: reason.into(),
                source: "repair".into(),
                confidence: 1.,
            });
        }
        self.line = self.format_line(self.speaker(), &repaired);
        self.repaired = true;
    }

    fn edge_spelling(token: &str) -> &str {
        token.trim_matches([
            '.', ',', '?', '!', ':', ';', '…', '—', '–', '‑', '“', '”', '„', '‘', '’', '"', '\'',
            '(', ')', '[', ']', '{', '}', '«', '»',
        ])
    }

    fn edge_word(token: &str) -> String {
        Self::edge_spelling(token).to_lowercase()
    }

    fn reference_context(&self, adjacent: &Self) -> bool {
        (adjacent.end == self.start || adjacent.start == self.end)
            && adjacent.start < adjacent.end
            && self.end.saturating_sub(self.start) <= 2500
            && self
                .end
                .max(adjacent.end)
                .saturating_sub(self.start.min(adjacent.start))
                <= 6500
            && adjacent.source == self.source
            && adjacent.file == self.file
            && adjacent.offset == self.offset
            && adjacent.speaker() == self.speaker()
            && !self.estimated
            && !adjacent.estimated
            && !adjacent.private_audio
            && adjacent.muted_ranges.is_empty()
            && !adjacent.astra_done
            && !live::muted_line(&adjacent.line)
            && adjacent
                .layer
                .as_ref()
                .is_some_and(|row| row.manual_edit.is_none() && row.resegment.is_none())
            && adjacent.text().split_whitespace().count() >= 2
    }

    fn after_lead_in(&self, transcript: &str, following: Option<&Self>) -> Option<String> {
        let mut words = transcript.split_whitespace();
        let key = |s: &str| Self::edge_word(s).replace('’', "'");
        for expected in self.text().split_whitespace() {
            if key(words.next()?) != key(expected) {
                return None;
            }
        }
        if let Some(next) = following {
            let raw = next.layer.as_ref()?.raw_text.as_str();
            let suffix = [next.text(), raw]
                .into_iter()
                .filter_map(|text| {
                    let expected = text.split_whitespace();
                    let count = expected.clone().count();
                    (count >= 2
                        && words
                            .clone()
                            .rev()
                            .take(count)
                            .map(key)
                            .eq(expected.rev().map(key)))
                    .then_some(count)
                })
                .max()?;
            for _ in 0..suffix {
                words.next_back()?;
            }
        }
        let rest = words.collect::<Vec<_>>().join(" ");
        (!rest.is_empty()).then_some(rest)
    }

    // A word can be decoded on both sides of a single cut. Equality only
    // selects the recording to check, never authorizes deleting a word.
    fn repeated_edge(&self, next: &Self) -> Option<&str> {
        if self.end != next.start
            || self.file != next.file
            || self.offset != next.offset
            || self.source != next.source
            || self.speaker() != next.speaker()
            || next.end.saturating_sub(self.start) > 30_000
            || [self, next].iter().any(|t| {
                t.estimated
                    || t.private_audio
                    || !t.muted_ranges.is_empty()
                    || t.astra_done
                    || t.start >= t.end
                    || live::muted_line(&t.line)
                    || t.layer.as_ref().is_none_or(|r| {
                        r.manual_edit.is_some()
                            || r.resegment.is_some()
                            || r.visible() != t.text()
                            || match &r.correction {
                                Some(c) => c.source != "memory" && c.source != "repair",
                                None => t.repaired,
                            }
                    })
            })
        {
            return None;
        }
        let (prefix, last) = self.text().rsplit_once(char::is_whitespace)?;
        let (first, rest) = next.text().split_once(char::is_whitespace)?;
        let word = Self::edge_word(last);
        (!prefix.trim().is_empty()
            && !rest.trim().is_empty()
            && word.chars().any(char::is_alphanumeric)
            && word == Self::edge_word(first))
        .then_some(last)
    }

    fn joined_wording(&self, next: &Self, joined: &str) -> Option<(String, String)> {
        let edge = self.repeated_edge(next)?;
        let left = self.text().strip_suffix(edge)?.trim_end();
        let (first, rest) = next.text().split_once(char::is_whitespace)?;
        let words = joined.split_whitespace().collect::<Vec<_>>();
        let key = Self::edge_word;
        let word = key(edge);
        let mut positions = words
            .iter()
            .enumerate()
            .filter(|(_, token)| key(token) == word);
        let (split, token) = positions.next()?;
        // A spelling edit on either side can change token counts. Match each
        // side against its raw or displayed words, edit only the displayed cut.
        let after = &words[split + 1..];
        let row = next.layer.as_ref()?;
        if positions.next().is_some()
            || ![self.text(), &self.layer.as_ref()?.raw_text]
                .iter()
                .any(|text| {
                    text.split_whitespace().count() == split + 1
                        && text
                            .split_whitespace()
                            .next_back()
                            .is_some_and(|s| key(s) == word)
                })
            || ![next.text(), &row.raw_text].iter().any(|text| {
                let mut tokens = text.split_whitespace();
                tokens.next().is_some_and(|s| key(s) == word)
                    && tokens.clone().count() == after.len()
                    && tokens
                        .take(2)
                        .map(key)
                        .eq(after.iter().take(2).map(|w| key(w)))
            })
        {
            return None;
        }
        let spelling = Self::edge_spelling(first);
        let prior = Self::edge_spelling(edge);
        let earlier = self.layer.as_ref()?;
        // Match surviving words from the outside toward the cut. An earlier
        // occurrence consumed by the context cannot stand in for the edge.
        let changed = |r: &store::TranscriptTurn, displayed: &str, left: bool| {
            let mut raw = r.raw_text.split_whitespace().collect::<Vec<_>>();
            let mut visible = r.visible().split_whitespace().collect::<Vec<_>>();
            if !left {
                raw.reverse();
                visible.reverse();
            }
            visible.pop();
            let mut remaining = raw.as_slice();
            for token in visible {
                let expected = key(token);
                if let Some(i) = remaining.iter().position(|w| key(w) == expected) {
                    remaining = &remaining[i + 1..];
                }
            }
            remaining
                .iter()
                .find(|w| key(w) == word)
                .is_none_or(|w| Self::edge_spelling(w) != displayed)
        };
        let right_edited = changed(row, spelling, false);
        let left_edited = changed(earlier, prior, true);
        let vocabulary = |r: &store::TranscriptTurn, displayed: &str, left: bool| {
            r.correction.iter().chain(&r.memory_edits).any(|edit| {
                let mut words = edit.likely.split_whitespace();
                let boundary = if left {
                    words.next_back()
                } else {
                    words.next()
                };
                edit.vocabulary
                    && boundary.is_some_and(|v| Self::edge_spelling(v) == displayed)
                    && r.raw_text
                        .split_once(&edit.heard)
                        .is_some_and(|(before, after)| {
                            let outside = if left { after } else { before };
                            Self::edge_spelling(outside.trim()).trim().is_empty()
                        })
            })
        };
        // A capital at the start of an isolated clip may just be sentence case.
        // Dictionary spellings and internal capitals carry independent evidence.
        let internal = |s: &str, edited: bool| {
            s.chars().skip(1).any(char::is_uppercase)
                && (edited || s.chars().any(char::is_lowercase))
        };
        let preferred = if vocabulary(row, spelling, false) {
            spelling
        } else if vocabulary(earlier, prior, true) {
            prior
        } else if internal(spelling, right_edited) && (right_edited || !left_edited) {
            spelling
        } else if left_edited
            || (prior == spelling && (right_edited || internal(prior, true)))
            || (internal(prior, left_edited) && (!right_edited || spelling != word))
        {
            prior
        } else {
            Self::edge_spelling(token)
        };
        let kept = token.replacen(Self::edge_spelling(token), preferred, 1);
        let mut right = format!("{kept} {rest}");
        if right.ends_with('?')
            && joined.ends_with('.')
            && key(words.last()?) == key(right.split_whitespace().next_back()?)
        {
            right.pop();
            right.push('.');
        }
        Some((left.to_owned(), right))
    }

    fn issue(&self, languages: &[String]) -> Option<&'static str> {
        if self.repaired || self.layer.as_ref().is_some_and(|r| r.resegment.is_some()) {
            return None;
        }
        let text = self.text();
        if self.filtered.is_some()
            || self
                .layer
                .as_ref()
                .and_then(|r| r.correction.as_ref())
                .is_some_and(|c| c.source == "script")
            || unexpected(text, languages)
        {
            Some("alfabet")
        } else if text.starts_with("[niepotwierdzone]") {
            Some("niepotwierdzone")
        } else if self.voiced >= MISSING_SPEECH_MS && self.line.is_empty() {
            Some("brak tekstu")
        } else if self.voiced >= 3000 && text.split_whitespace().count() as u64 * 1500 < self.voiced
        {
            Some("krótki wynik")
        } else {
            None
        }
    }
    fn clip(&self, dir: &Path) -> Result<Vec<i16>> {
        Ok(self.read_clip(dir, false)?.pcm)
    }
    fn read_clip(&self, dir: &Path, automatic: bool) -> Result<recording::RepairClip> {
        let valid = recording::stem(&self.file).is_some_and(|stem| {
            stem == "audio"
                || stem
                    .strip_prefix("audio-")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        });
        if !valid || self.source > 1 || self.end <= self.start || self.start < self.offset {
            return Err(
                crate::i18n::tr("Missing recording range.", "Brak zakresu nagrania.").into(),
            );
        }
        let path = dir.join(&self.file);
        let start = self.start - self.offset;
        let length = self.end - self.start;
        let mut clip = if automatic && self.source == 0 {
            recording::repair_mic(&path, start, length)?
        } else {
            recording::RepairClip {
                pcm: recording::clip(&path, self.source, start, length)?,
                echo_reduced: false,
            }
        };
        if self.source == 0 {
            let frames = clip.pcm.len();
            for &(a, b) in &self.muted_ranges {
                let index = |ms: u64| {
                    ms.saturating_sub(start)
                        .saturating_mul(24)
                        .min(frames as u64) as usize
                };
                if b > a {
                    clip.pcm[index(a)..index(b)].fill(0);
                }
            }
        }
        Ok(clip)
    }
}

fn unexpected(text: &str, languages: &[String]) -> bool {
    if languages.is_empty() {
        return false;
    }
    text.chars().any(|c| {
        let codes = match c {
            '\u{0400}'..='\u{052f}' => "ru uk be bg mk sr kk ky mn tg uz az bs",
            '\u{0370}'..='\u{03ff}' => "el",
            '\u{0590}'..='\u{05ff}' => "he yi",
            '\u{0600}'..='\u{06ff}' => "ar fa ur ps sd",
            '\u{0900}'..='\u{097f}' => "hi mr ne sa",
            '\u{3040}'..='\u{30ff}' => "ja",
            '\u{4e00}'..='\u{9fff}' => "zh ja ko yue cmn",
            '\u{ac00}'..='\u{d7af}' => "ko",
            _ => return false,
        };
        c.is_alphabetic()
            && !languages.iter().any(|l| {
                codes
                    .split_whitespace()
                    .any(|code| l.split('-').next() == Some(code))
            })
    })
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Sheet {
    turns: Vec<Turn>,
    crlf: bool,
    trailing: bool,
}
impl Sheet {
    // Another review or a later recording can consume the archive's single
    // Undo slot. The physical wording still supplies a complete snapshot.
    fn before_presentation(&self) -> Option<Self> {
        let group = self
            .turns
            .iter()
            .rev()
            .filter_map(|t| t.layer.as_ref()?.resegment.as_ref())
            .map(|s| &s.group)
            .find(|ids| {
                !ids.is_empty()
                    && ids.iter().all(|id| {
                        self.turns.iter().filter_map(|t| t.layer.as_ref()).any(|r| {
                            r.turn_id == *id
                                && r.resegment.as_ref().is_some_and(|s| s.group == **ids)
                        })
                    })
            });
        if group.is_none()
            && !self
                .turns
                .iter()
                .any(|t| t.layer.as_ref().is_some_and(|r| r.attribution.is_some()))
        {
            return None;
        }
        let mut earlier = self.clone();
        let mut changed = false;
        for t in &mut earlier.turns {
            let Some(row) = &t.layer else { continue };
            let joined = group.is_some_and(|ids| ids.contains(&row.turn_id));
            let attributed = row.active_attribution(t.speaker()).is_some()
                && row.manual_edit.is_none()
                && (joined || row.resegment.is_none());
            if !joined && !attributed {
                continue;
            }
            let mut row = row.clone();
            row.unjoin();
            let name = if attributed {
                row.undo_attribution()
            } else {
                None
            };
            t.line = t.format_line(
                name.as_deref().unwrap_or_else(|| t.speaker()),
                row.visible(),
            );
            row.reconcile_dialogue(&t.line);
            t.layer = Some(row);
            changed = true;
        }
        changed.then_some(earlier)
    }

    fn render(&self) -> String {
        let sep = if self.crlf { "\r\n" } else { "\n" };
        let mut output = self
            .turns
            .iter()
            .filter(|t| !t.line.is_empty())
            .map(|t| t.line.as_str())
            .collect::<Vec<_>>()
            .join(sep);
        if self.trailing {
            output.push_str(sep)
        }
        output
    }
    fn legacy(dir: &Path, text: &str, duration: u64) -> Self {
        let mut rows = Vec::new();
        let mut end = duration;
        for line in text.lines().rev() {
            let start = parse_time(line).unwrap_or(end);
            let source = usize::from(
                !line
                    .split_once("] ")
                    .is_some_and(|(_, body)| body.starts_with("Ja · ")),
            );
            rows.push(Turn {
                start,
                end,
                source,
                // Legacy files cannot distinguish confirmed names from edits.
                manual: source == 1
                    && line
                        .split_once("] ")
                        .and_then(|(_, s)| s.split_once(" · "))
                        .is_some_and(|(name, _)| name != "Rozmówcy" && !name.ends_with(" (?)")),
                line: line.to_string(),
                file: "audio.wav".into(),
                estimated: true,
                ..Turn::default()
            });
            end = start;
        }
        rows.reverse();
        let first = if dir.join("audio.wav").exists() {
            "audio.wav"
        } else {
            "audio.flac"
        };
        let mut files = vec![(0, first.to_owned())];
        let mut parts: Vec<_> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let file = entry.file_name().to_str()?.to_owned();
                let n = recording::stem(&file)?
                    .strip_prefix("audio-")?
                    .parse::<u64>()
                    .ok()?;
                Some((n, file))
            })
            .collect();
        // Both files may exist if a stop was interrupted after publication.
        parts.sort_by_key(|(n, file)| (*n, file.ends_with(".flac")));
        parts.dedup_by_key(|(n, _)| *n);
        for (_, file) in parts {
            let (offset, previous) = files.last().unwrap();
            let Ok(ms) = recording::duration_ms(&dir.join(previous)) else {
                break;
            };
            files.push((offset + ms, file));
        }
        let mut gaps = Vec::new();
        for row in &mut rows {
            let (offset, file) = files
                .iter()
                .rev()
                .find(|(offset, _)| *offset <= row.start)
                .unwrap();
            row.offset = *offset;
            row.file = file.clone();
            // Legacy mono has only second-resolution starts. Look for an
            // additional phrase past a likely split in unusually long turns.
            if row.end.saturating_sub(row.start) > 18500
                && let Ok(pcm) = row.clip(dir)
            {
                let mut quiet = 0;
                let mut split = 18000;
                for (i, frame) in pcm.as_chunks::<1200>().0.iter().take(360).enumerate() {
                    quiet = if live::rms(frame) > 115.0 {
                        0
                    } else {
                        quiet + 1
                    };
                    if i >= 219 && quiet >= 4 {
                        split = (i + 1) as u64 * 50;
                        break;
                    }
                }
                let mut gap = row.clone();
                gap.line.clear();
                gap.start += split;
                gap.end = gap.end.min(row.start + pcm.len() as u64 / 24);
                gap.remote = Some(row.speaker().to_owned());
                gap.voiced = pcm
                    .as_chunks::<1200>()
                    .0
                    .iter()
                    .skip(split as usize / 50)
                    .filter(|frame| live::rms(*frame) > 115.0)
                    .count() as u64
                    * 50;
                if gap.voiced >= 1000 {
                    row.end = gap.start;
                    gaps.push(gap);
                }
            }
        }
        rows.extend(gaps);
        rows.sort_by_key(|r| r.start);
        Self {
            turns: rows,
            crlf: text.contains("\r\n"),
            trailing: text.ends_with('\n'),
        }
    }
}
fn parse_time(line: &str) -> Option<u64> {
    let (m, s) = line
        .strip_prefix('[')?
        .split_once("] ")?
        .0
        .split_once(':')?;
    m.parse::<u64>()
        .ok()?
        .checked_mul(60000)?
        .checked_add(s.parse::<u64>().ok()?.checked_mul(1000)?)
}

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Archive {
    sheet: Sheet,
    // Clip boundaries already selected by the listener in the latest segment.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    listener_edges: std::collections::BTreeMap<u64, u64>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    voice_tracks: std::collections::BTreeMap<u64, crate::voices::VoiceTrack>,
    undo: Option<Sheet>,
    languages: Vec<String>,
    latest: String,
    model: String,
}
// Older turn files have no recording times. Use the existing audio index only
// when it still describes this transcript and the timestamps are measured.
pub fn restore_spans(dir: &Path, text: &str, rows: &mut [store::TranscriptTurn]) {
    let Some(archive) = fs::read(dir.join("quality.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Archive>(&b).ok())
    else {
        return;
    };
    if !archive.sheet.render().lines().eq(text.lines()) {
        return;
    }
    for (row, t) in rows
        .iter_mut()
        .zip(archive.sheet.turns.iter().filter(|t| !t.line.is_empty()))
    {
        row.audio_file.clone_from(&t.file);
        row.private_audio |= t.private_audio || t.masked_speech();
        if row.span.is_none() && !t.estimated && t.end > t.start {
            row.span = Some(store::TurnSpan {
                start: t.start,
                end: t.end,
                source: t.source,
            });
        }
    }
}

impl Archive {
    pub fn load(dir: &Path, text: &str, duration: u64, language: &str) -> Result<Self> {
        let mut data: Self = match fs::read(dir.join("quality.json")) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|e| format!("quality.json: {e}"))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self {
                sheet: Sheet::legacy(dir, text, duration),
                languages: language
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect(),
                ..Self::default()
            },
            Err(e) => return Err(e.to_string()),
        };
        // A per-line correction or an external edit remains authoritative.
        if data.sheet.render().replace("\r\n", "\n") != text.replace("\r\n", "\n") {
            let mut lines = text.lines();
            // During a resumed recording turns.json also covers later turns.
            let rows = fs::read(dir.join("turns.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<Vec<store::TranscriptTurn>>(&b).ok())
                .unwrap_or_default();
            for (i, turn) in data
                .sheet
                .turns
                .iter_mut()
                .filter(|t| !t.line.is_empty())
                .enumerate()
            {
                let next = lines.next().ok_or(crate::i18n::tr(
                    "The number of turns has changed.",
                    "Zmieniła się liczba wypowiedzi.",
                ))?;
                if turn.line != next {
                    if parse_time(next) != Some(turn.start / 1000 * 1000) {
                        return Err(crate::i18n::tr(
                            "Transcript timestamps have changed.",
                            "Zmieniono czasy transkrypcji.",
                        )
                        .into());
                    }
                    if !rows.get(i).is_some_and(|row| turn.corrected_to(row, next)) {
                        turn.manual = true;
                        turn.repaired = turn.text() != next.split_once(" · ").map_or("", |p| p.1)
                            || turn.repaired;
                    }
                    turn.line = next.into();
                }
            }
            data.undo = None;
            // A previous stop may have saved the resumed transcript but
            // failed to index the additional segment. Preserve the known prefix.
            let tail = lines.collect::<Vec<_>>().join("\n");
            if !tail.is_empty() {
                let extra = Sheet::legacy(dir, &tail, duration);
                data.sheet.turns.extend(extra.turns);
                data.sheet.trailing = text.ends_with('\n');
            }
            if data.sheet.render().replace("\r\n", "\n") != text.replace("\r\n", "\n") {
                return Err(crate::i18n::tr(
                    "Transcript structure changed. The original was preserved.",
                    "Zmieniono układ transkrypcji. Zachowano oryginał.",
                )
                .into());
            }
        }
        let layers = store::load_turns(dir, text)?;
        for (t, row) in data
            .sheet
            .turns
            .iter_mut()
            .filter(|t| !t.line.is_empty())
            .zip(layers)
        {
            t.layer = Some(row);
        }
        if data.undo.is_none() {
            data.undo = data.sheet.before_presentation();
        }
        Ok(data)
    }
    pub fn selected_audio(
        dir: &Path,
        index: usize,
        row: &store::TranscriptTurn,
        active: Option<(String, live::Feed)>,
        context: &mut String,
    ) -> Result<Vec<i16>> {
        let missing = crate::i18n::tr(
            "No aligned audio for this turn.",
            "Brak dopasowanego nagrania tej wypowiedzi.",
        );
        let group = row.resegment.as_ref().map(|s| &s.group);
        let mut sources = if let Some((file, feed)) = active
            && let Some(s) = row.span
        {
            let captions = feed.lock().unwrap();
            let offset = captions.offset_ms;
            let spans = if let Some(ids) = group {
                let current = captions.turns();
                if current.get(index) != Some(row) {
                    return Err(missing.into());
                }
                ids.iter()
                    .map(|id| {
                        current
                            .iter()
                            .find(|r| r.turn_id == *id && !r.private_audio && r.audio_file == file)
                            .and_then(|r| r.span)
                            .ok_or(missing)
                    })
                    .collect::<std::result::Result<Vec<_>, _>>()?
            } else {
                vec![s]
            };
            spans
                .into_iter()
                .map(|span| {
                    if span.start < offset || span.end <= span.start || span.source != s.source {
                        return Err(missing);
                    }
                    Ok(Turn {
                        muted_ranges: if span.source == 0 {
                            captions
                                .mute
                                .exclusions(span.start - offset, span.end - offset)
                        } else {
                            Vec::new()
                        },
                        file: file.clone(),
                        offset,
                        start: span.start,
                        end: span.end,
                        source: span.source,
                        ..Default::default()
                    })
                })
                .collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            let archive: Self =
                serde_json::from_slice(&fs::read(dir.join("quality.json")).map_err(|_| missing)?)
                    .map_err(|_| missing)?;
            let selected = archive
                .sheet
                .turns
                .iter()
                .filter(|t| !t.line.is_empty())
                .nth(index)
                .filter(|t| {
                    t.text() == row.visible()
                        && row
                            .span
                            .is_none_or(|s| s.start == t.start && s.source == t.source)
                })
                .ok_or(missing)?;
            if let Some(ids) = group {
                let mut sources = Vec::new();
                for id in ids {
                    let t = archive
                        .sheet
                        .turns
                        .iter()
                        .find(|t| {
                            t.layer.as_ref().is_some_and(|r| {
                                r.turn_id == *id
                                    && r.resegment.as_ref().is_some_and(|s| s.group == *ids)
                            })
                        })
                        .ok_or(missing)?;
                    if t.file != selected.file
                        || t.offset != selected.offset
                        || t.source != selected.source
                        || t.private_audio
                        || t.masked_speech()
                        || live::muted_line(&t.line)
                        || t.end <= t.start
                    {
                        return Err(missing.into());
                    }
                    sources.push(t.clone());
                }
                sources
            } else {
                context::for_clip(context, selected, &archive.sheet.turns);
                vec![selected.clone()]
            }
        };
        // Union the actual intervals. A bounding box could include unrelated
        // speech in pauses, and concatenating overlaps would repeat samples.
        sources.sort_by_key(|t| t.start);
        let mut ranges: Vec<Turn> = Vec::new();
        for t in sources {
            if let Some(last) = ranges.last_mut()
                && t.start <= last.end
            {
                last.end = last.end.max(t.end);
                last.muted_ranges.extend(t.muted_ranges);
            } else {
                ranges.push(t);
            }
        }
        let duration = ranges
            .iter()
            .map(|t| t.end.saturating_sub(t.start))
            .sum::<u64>();
        if duration > 30_000 {
            return Err(crate::i18n::tr(
                "This turn exceeds the 30-second repair limit.",
                "Wypowiedź przekracza limit 30 sekund korekty.",
            )
            .into());
        }
        let mut pcm = Vec::new();
        for turn in ranges {
            pcm.extend(turn.read_clip(dir, true)?.pcm);
        }
        if pcm.len() < 3600 || (pcm.len() as u64) < duration * 24 {
            return Err(crate::i18n::tr(
                "Audio is incomplete. Try again shortly.",
                "Nagranie jest niepełne. Spróbuj za chwilę.",
            )
            .into());
        }
        Ok(pcm)
    }
    /// The same turns with the wording they had before this recording's live
    /// corrections, so one Undo restores it after Stop.
    fn before_live_corrections(&mut self, c: &Captions) -> Option<Sheet> {
        let rows = c.turns();
        let spoken = |t: &&mut Turn| !t.line.is_empty();
        if self.sheet.turns.iter_mut().filter(spoken).count() != rows.len() {
            return None;
        }
        for (t, row) in self.sheet.turns.iter_mut().filter(spoken).zip(&rows) {
            t.layer = Some(row.clone());
        }
        let mut earlier = self.sheet.clone();
        let mut changed = false;
        let prefix = c.prefix_turns.len();
        for (i, t) in earlier.turns.iter_mut().filter(spoken).enumerate() {
            let row = &rows[i];
            let mut speaker = None;
            let old = if i < prefix {
                if let Some((text, _)) = &c.prefix_before
                    && !row.speaker_locked
                {
                    speaker = text
                        .lines()
                        .nth(i)
                        .and_then(|line| line.split_once("] "))
                        .and_then(|(_, body)| store::TranscriptTurn::split_body(body))
                        .map(|(name, _)| name.to_owned());
                }
                c.prefix_before
                    .as_ref()
                    .and_then(|(_, old)| old.get(i))
                    .filter(|old| *old != row)
                    .cloned()
            } else {
                let mut old = row.clone();
                old.unjoin();
                if old.active_attribution(t.speaker()).is_some() {
                    speaker = old.undo_attribution();
                }
                if row.manual_edit.is_none()
                    && row
                        .correction
                        .as_ref()
                        .is_some_and(|e| e.source == "memory" && e.reason != "astra")
                {
                    old.correction = None;
                    old.memory_edits.clear();
                    old.display_text.clone_from(&old.raw_text);
                }
                (old != *row).then_some(old)
            };
            let Some(mut old) = old else { continue };
            t.line = t.format_line(
                speaker.as_deref().unwrap_or_else(|| t.speaker()),
                old.visible(),
            );
            old.reconcile_dialogue(&t.line);
            t.layer = Some(old);
            changed = true;
        }
        changed.then_some(earlier)
    }

    pub fn correct_words(&mut self, changes: &[store::TranscriptTurn]) {
        for t in &mut self.sheet.turns {
            if let Some(row) = &t.layer
                && row.manual_edit.is_none()
                && let Some(update) = changes
                    .iter()
                    .find(|r| r.turn_id == row.turn_id && r.raw_text == row.raw_text)
            {
                let Some(line) = update.patched_line(row, &t.line) else {
                    continue;
                };
                t.line = line;
                let mut next = update.clone();
                next.inherit_evidence(row);
                if !update.attributes(row) {
                    next.dialogue.clone_from(&row.dialogue);
                }
                next.reconcile_dialogue(&t.line);
                t.layer = Some(next);
            }
        }
    }
    fn save(&self, dir: &Path) -> Result<()> {
        store::replace(
            &dir.join("quality.json"),
            serde_json::to_vec(self).map_err(|e| e.to_string())?,
        )
    }
    #[cfg(test)]
    pub fn replay_before_repairs(dir: &Path) -> Self {
        let mut archive: Self =
            serde_json::from_slice(&fs::read(dir.join("quality.json")).unwrap()).unwrap();
        archive.sheet = archive.undo.take().unwrap();
        archive
    }

    #[cfg(test)]
    pub fn replay_document(&self) -> (String, Vec<store::TranscriptTurn>) {
        (
            self.sheet.render(),
            self.sheet
                .turns
                .iter()
                .filter_map(|t| t.layer.clone())
                .collect(),
        )
    }

    pub fn view(&self) -> serde_json::Value {
        let mut line_index = 0usize;
        let mut unknown = 0;
        let mut issues = 0;
        let mut rows = Vec::new();
        for (id, t) in self.sheet.turns.iter().enumerate() {
            if t.layer.as_ref().is_some_and(store::TranscriptTurn::hidden) {
                line_index += 1;
                continue;
            }
            let issue = t.issue(&self.languages);
            let unnamed = t.source == 1
                && !t.line.is_empty()
                && !t.named_split()
                && (t.speaker() == "Rozmówcy" || t.speaker().ends_with(" (?)"));
            if issue.is_none() && t.line.is_empty() {
                continue;
            }
            unknown += usize::from(unnamed);
            issues += usize::from(issue.is_some());
            rows.push(serde_json::json!({
                "line_index":(!t.line.is_empty()).then_some(line_index),"id":id,"start":t.start,"end":t.end,"source":t.source,
                "speaker":t.speaker(),"text":t.text(),"issue":issue,"unknown":unnamed,
                "manual":t.manual,"estimated":t.estimated,"repaired":t.repaired,
                "original":t.layer.as_ref().filter(|r|!t.private_audio && !live::muted_line(&t.line) && r.raw_text!=t.text()).map(|r|&r.raw_text)
            }));
            line_index += usize::from(!t.line.is_empty());
        }
        serde_json::json!({"rows":rows,"issues":issues,"unknown":unknown,"undo":self.undo.is_some()})
    }
}

pub fn remember_speaker(dir: &Path, original: &str, index: usize, updated: &str) -> Result<()> {
    let m = store::read(dir)?;
    let mut archive = Archive::load(dir, original, m.duration, &m.language)?;
    let mut found = false;
    for (i, (turn, line)) in archive
        .sheet
        .turns
        .iter_mut()
        .filter(|t| !t.line.is_empty())
        .zip(updated.lines())
        .enumerate()
    {
        found |= i == index;
        if i == index || turn.line != line {
            turn.line = line.to_owned();
            turn.manual = true;
        }
    }
    if !found {
        return Err(crate::i18n::tr("No turn.", "Brak wypowiedzi.").into());
    }
    archive.undo = None;
    archive.save(dir)
}

pub fn capture(dir: &Path, c: &Captions, file: &str, settings: &Settings) -> Result<()> {
    let mut archive = Archive::load(dir, &c.prefix, c.offset_ms, &settings.languages.join(","))?;
    let text = c.transcript();
    let mut lines = text.lines().skip(c.prefix.lines().count());
    let mut spans = c.spans.clone();
    for &key in c.lines.keys().chain(c.filtered.keys()) {
        spans.entry(key).or_insert((key.0 + 50, 0));
    }
    for ((start, source), (end, voiced)) in spans {
        let line = if c.lines.contains_key(&(start, source)) {
            lines
                .next()
                .ok_or(crate::i18n::tr(
                    "Missing transcript line.",
                    "Brak wiersza wypowiedzi.",
                ))?
                .to_owned()
        } else {
            String::new()
        };
        archive.sheet.turns.push(Turn {
            start: c.offset_ms + start,
            end: c.offset_ms + end,
            live_checked: c.turns.get(&(start, source)).is_some_and(|row| {
                c.astra_checked.get(&row.turn_id) == Some(&(start, source, end))
            }),
            source,
            voiced,
            remote: c.assigned.clone(),
            filtered: c.filtered.get(&(start, source)).cloned(),
            line,
            manual: source == 1 && c.corrections.contains_key(&start),
            offset: c.offset_ms,
            file: file.into(),
            estimated: settings.model.starts_with("gemini"),
            ..Turn::default()
        });
    }
    archive.sheet.trailing = text.ends_with('\n');
    if settings.model.starts_with("gpt-") {
        add_gaps(dir, file, c, &mut archive.sheet)?;
    }
    for turn in archive
        .sheet
        .turns
        .iter_mut()
        .filter(|t| t.file == file && t.source == 0)
    {
        let start = turn.start.saturating_sub(c.offset_ms);
        let lead = if turn.estimated { 2000 } else { 0 };
        let end = turn.end.saturating_sub(c.offset_ms);
        turn.muted_ranges = c.mute.exclusions(start, end);
        turn.private_audio = turn.muted_ranges.iter().any(|&(a, b)| {
            (a <= start && b >= end)
                || (turn.line.is_empty() && a < end && b > start.saturating_sub(lead))
        });
    }
    if archive.sheet.render().replace("\r\n", "\n") != text.replace("\r\n", "\n") {
        return Err(crate::i18n::tr(
            "Could not align recording timestamps.",
            "Nie udało się dopasować czasów nagrania.",
        )
        .into());
    }
    archive.latest = file.into();
    archive.listener_edges.clone_from(&c.listener_edges);
    if let Some(track) = c.voice_track() {
        archive.voice_tracks.insert(c.offset_ms, track);
    }
    archive.languages = settings.languages.clone();
    archive.model = settings.model.clone();
    archive.undo = archive.before_live_corrections(c);
    if let Some(earlier) = &archive.undo {
        let rows = earlier
            .turns
            .iter()
            .zip(&archive.sheet.turns)
            .filter_map(|(old, current)| {
                let row = current.layer.as_ref()?;
                if row.resegment.is_some() || row.attribution.is_some() {
                    Some(row)
                } else {
                    old.layer.as_ref()
                }
            });
        let original = store::physical_text(&text, rows);
        store::keep_original(dir, &original)?;
    }
    archive.save(dir)
}

// Independently check the local recording for speech skipped during disconnection,
// queue overflow or shutdown. Only uncovered intervals need to be decoded.
fn add_gaps(dir: &Path, file: &str, c: &Captions, sheet: &mut Sheet) -> Result<()> {
    let end = c.offset_ms + recording::duration_ms(&dir.join(file))?;
    let mut added = Vec::new();
    for source in 0..2 {
        let mut cursor = c.offset_ms;
        let intervals = sheet
            .turns
            .iter()
            .filter(|t| t.file == file && t.source == source)
            .map(|t| (t.start, t.end))
            .chain([(end, end)]);
        for (start, stop) in intervals {
            while cursor + 1000 <= start {
                let mut gap = Turn {
                    start: cursor,
                    end: start.min(cursor + 15000),
                    source,
                    offset: c.offset_ms,
                    file: file.into(),
                    remote: c.assigned.clone(),
                    ..Turn::default()
                };
                cursor = gap.end;
                let pcm = gap.clip(dir)?;
                if let Some((first, last, voiced)) = speech_range(&pcm)
                    && voiced >= 1000
                {
                    gap.voiced = voiced;
                    gap.end = gap.start + last;
                    gap.start += first;
                    added.push(gap);
                }
            }
            cursor = cursor.max(stop);
        }
    }
    sheet.turns.extend(added);
    sheet.turns.sort_by_key(|t| t.start);
    Ok(())
}

fn has_repair_speech(clip: &recording::RepairClip) -> bool {
    let Some((_, _, voiced)) = speech_range(&clip.pcm) else {
        return false;
    };
    // Echo can make an empty turn qualify for repair. Recheck the remaining
    // speech, keeping even a short reply above twice the live speech threshold.
    !clip.echo_reduced
        || voiced >= MISSING_SPEECH_MS
        || clip
            .pcm
            .as_chunks::<1200>()
            .0
            .iter()
            .any(|frame| live::rms(frame) > 2. * 115.)
}

// Steady hum can exceed the normal speech threshold for minutes.
// Check for changing energy within the voiced frames themselves.
fn speech_range(pcm: &[i16]) -> Option<(u64, u64, u64)> {
    let mut detector = live::Detector::default();
    let mut first = None;
    let (mut last, mut voiced) = (0, 0);
    let (mut low, mut high) = (f64::MAX, 0.0_f64);
    for (i, frame) in pcm.as_chunks::<1200>().0.iter().enumerate() {
        if detector.speech(frame, false) {
            let level = live::rms(frame);
            low = low.min(level);
            high = high.max(level);
            first.get_or_insert(i as u64 * 50);
            last = i as u64 * 50 + 50;
            voiced += 50;
        }
    }
    (high >= low * 1.6).then_some((first?, last, voiced))
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    #[serde(skip)]
    ApplyReview(Box<Review>),
    Inspect,
    ImproveSpeakers,
    FinishSpeakers,
    #[serde(skip)]
    Astra {
        backend: AstraBackend,
        settings: Settings,
        checks: AudioChecks,
        fallback_repair: bool,
    },
    Channel {
        name: String,
    },
    Undo,
    Repair {
        settings: Settings,
        latest: bool,
        #[serde(skip)]
        checks: AudioChecks,
        id: Option<usize>,
    },
    Edit {
        id: usize,
        text: String,
    },
    Speakers {
        matches: Vec<(usize, String)>,
    },
    Insert {
        start: u64,
        name: String,
        text: String,
    },
}

pub(crate) mod dialogue;

impl Archive {
    pub async fn improve_speakers(
        &mut self,
        dir: &Path,
        progress: impl FnMut(usize, usize),
    ) -> Result<usize> {
        self.analyze_speakers(dir, false, progress).await
    }

    pub async fn analyze_speakers(
        &mut self,
        dir: &Path,
        latest: bool,
        progress: impl FnMut(usize, usize),
    ) -> Result<usize> {
        let mut files = std::collections::BTreeMap::new();
        for t in self
            .sheet
            .turns
            .iter()
            .filter(|t| t.source == 1 && (!latest || t.file == self.latest))
        {
            let stem = recording::stem(&t.file).unwrap_or_default();
            if stem != "audio"
                && !stem
                    .strip_prefix("audio-")
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
            {
                return Err(crate::i18n::tr(
                    "Invalid audio segment.",
                    "Nieprawidłowy fragment nagrania.",
                )
                .into());
            }
            let path = dir.join(&t.file);
            if files
                .insert(t.offset, path.clone())
                .is_some_and(|p| p != path)
            {
                return Err(crate::i18n::tr(
                    "Invalid audio segment.",
                    "Nieprawidłowy fragment nagrania.",
                )
                .into());
            }
        }
        let files = files.into_iter().collect::<Vec<_>>();
        if crate::voices::enhanced() {
            return self.split_speakers(&files, latest, progress).await;
        }
        if latest {
            return Ok(0);
        }
        let mut timeline = crate::voices::full_track(&files, progress).await?;
        // Reserve only labels that will survive the pass. Including replaced
        // labels would renumber the same clusters again on every rerun.
        let retained = self
            .sheet
            .turns
            .iter()
            .filter(|t| !t.can_attribute() || timeline.label(t.start, t.end).is_none())
            .map(|t| t.line.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        timeline.reserve_labels(&retained);
        let mut changed = 0;
        for t in self.sheet.turns.iter_mut().filter(|t| t.can_attribute()) {
            if let Some(name) = timeline.label(t.start, t.end)
                && name != t.speaker()
            {
                t.line = t.format_line(&name, t.text());
                changed += 1;
            }
        }
        Ok(changed)
    }
    pub fn edit(&mut self, action: Action) -> Result<()> {
        match action {
            Action::ApplyReview(review) => review.apply(self)?,
            Action::Undo => {
                let mut earlier = self.undo.take().ok_or(crate::i18n::tr(
                    "Nothing to undo.",
                    "Brak zmian do cofnięcia.",
                ))?;
                // Undo changes presentation, not the history of previously
                // cited readings. Carry those back by stable physical ID.
                let previous = self
                    .sheet
                    .turns
                    .iter()
                    .filter_map(|t| t.layer.as_ref())
                    .map(|r| (r.turn_id, r))
                    .collect::<std::collections::BTreeMap<_, _>>();
                for row in earlier.turns.iter_mut().filter_map(|t| t.layer.as_mut()) {
                    if let Some(old) = previous.get(&row.turn_id) {
                        row.inherit_evidence(old);
                    }
                }
                self.sheet = earlier;
            }
            Action::Channel { name } => {
                store::validate_speaker(name.trim())?;
                let pinned: std::collections::BTreeSet<_> = self
                    .sheet
                    .turns
                    .iter()
                    .filter(|t| t.manual)
                    .filter_map(|t| t.layer.as_ref()?.resegment.as_ref())
                    .flat_map(|s| s.group.iter().copied())
                    .collect();
                for t in &mut self.sheet.turns {
                    if t.layer
                        .as_ref()
                        .is_some_and(|r| pinned.contains(&r.turn_id))
                    {
                        continue;
                    }
                    if t.source == 1 && !t.manual {
                        t.remote = Some(name.trim().to_owned());
                    }
                    if t.source == 1 && t.parts().is_some() && !t.manual {
                        if let Some(row) = &mut t.layer {
                            row.lock_speaker();
                        }
                        t.line = t.format_line(name.trim(), t.text());
                    }
                }
            }
            Action::Speakers { matches } => {
                for (id, name) in matches {
                    store::validate_speaker(name.trim())?;
                    let t = self
                        .sheet
                        .turns
                        .get_mut(id)
                        .ok_or(crate::i18n::tr("No turn.", "Brak wypowiedzi."))?;
                    if !t.named_split()
                        && (t.speaker() == "Rozmówcy" || t.speaker().ends_with(" (?)"))
                    {
                        if let Some(group) = t
                            .layer
                            .as_ref()
                            .and_then(|r| r.resegment.as_ref())
                            .map(|s| s.group.clone())
                        {
                            for member in self.sheet.turns.iter_mut().filter(|m| {
                                m.layer.as_ref().is_some_and(|r| group.contains(&r.turn_id))
                            }) {
                                member.rename(name.trim());
                            }
                        } else {
                            t.rename(name.trim());
                        }
                    }
                }
            }
            Action::Edit { id, text } => {
                let t = self
                    .sheet
                    .turns
                    .get_mut(id)
                    .ok_or(crate::i18n::tr("No turn.", "Brak wypowiedzi."))?;
                let text = clean(&text)?;
                if let Some(row) = &mut t.layer {
                    row.edit_wording(text.clone());
                }
                t.line = t.format_line(t.speaker(), &text);
                t.repaired = true;
            }
            Action::Insert { start, name, text } => {
                if name != "Ja" {
                    store::validate_speaker(name.trim())?;
                }
                let source = usize::from(name != "Ja");
                // Fill the aligned gap in place so the next automatic pass
                // does not insert a second answer for this audio.
                if let Some(turn) = self.sheet.turns.iter_mut().find(|t| {
                    t.source == source && t.line.is_empty() && t.start <= start && start < t.end
                }) {
                    turn.line = turn.format_line(name.trim(), &clean(&text)?);
                    turn.manual = true;
                    turn.repaired = true;
                    return Ok(());
                }
                let mut t = Turn {
                    start,
                    end: start,
                    manual: true,
                    repaired: true,
                    source,
                    ..Turn::default()
                };
                t.line = t.format_line(name.trim(), &clean(&text)?);
                let idx = self.sheet.turns.partition_point(|t| t.start <= start);
                self.sheet.turns.insert(idx, t);
            }
            _ => return Err(crate::i18n::tr("Unknown correction.", "Nieznana korekta.").into()),
        }
        Ok(())
    }

    pub async fn repair(
        &mut self,
        dir: &Path,
        mut settings: Settings,
        automatic: Option<&AudioChecks>,
        id: Option<usize>,
        mut progress: impl FnMut(usize, usize),
        mut bill: impl FnMut(u64) -> Result<()>,
    ) -> Result<()> {
        let latest = automatic.is_some();
        if id
            .and_then(|i| self.sheet.turns.get(i))
            .is_some_and(|t| t.private_audio)
        {
            return Err(crate::i18n::tr(
                "The selected recording interval is muted.",
                "Wybrany fragment nagrania jest wyciszony.",
            )
            .into());
        }
        if latest && !(self.model.starts_with("gpt-") && crate::live::speech_model(&self.model)) {
            return Ok(());
        }
        settings.languages = self.languages.clone();
        settings.model = "gpt-transcribe".into();
        settings.polish_context = true;
        settings.context = store::read(dir)?.context;
        let targets: Vec<_> = self
            .sheet
            .turns
            .iter()
            .enumerate()
            .filter(|(i, t)| {
                !t.private_audio
                    && (!latest || !t.masked_speech())
                    && !t.astra_done
                    && t.layer.as_ref().is_none_or(|r| {
                        r.manual_edit.is_none()
                            && r.resegment.is_none()
                            && (!latest
                                || r.correction
                                    .as_ref()
                                    .is_none_or(|c| c.source != "reinterpret"))
                    })
                    && (!latest || t.file == self.latest)
                    && id.map_or_else(
                        || {
                            t.issue(&self.languages).is_some()
                                || automatic.is_some_and(|checks| t.needs_audio_check(checks))
                        },
                        |n| n == *i,
                    )
            })
            .map(|(i, _)| i)
            .collect();
        let edges = self
            .sheet
            .turns
            .windows(2)
            .enumerate()
            .filter(|(_, pair)| {
                latest
                    && id.is_none()
                    && pair[0].file == self.latest
                    && pair[0].repeated_edge(&pair[1]).is_some()
            })
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        let total = targets.len() + edges.len();
        for (n, &i) in targets.iter().enumerate() {
            progress(n + 1, total);
            let turns = &self.sheet.turns;
            let turn = &turns[i];
            let mut range = turn.clone();
            let same =
                |t: &&Turn| t.file == turn.file && (t.source == turn.source || turn.estimated);
            let before = turns[..i].iter().rev().find(same);
            let after = turns[i + 1..].iter().find(same);
            // Never prepend the previous answer to the new transcript.
            range.start = turn
                .start
                .saturating_sub(2000)
                .max(turn.offset)
                .max(before.map_or(0, |t| t.end))
                .min(turn.start);
            range.end = turn
                .end
                .saturating_add(2000)
                .min(after.map_or(u64::MAX, |t| t.start))
                .max(turn.end);
            if turn.end <= turn.start {
                continue;
            }
            let clip = range.read_clip(dir, latest)?;
            if clip.pcm.len() < 3600 || (turn.line.is_empty() && !has_repair_speech(&clip)) {
                continue;
            }
            let mut s = settings.clone();
            s.context.push_str("\nTranscribe only audible speech. Keywords guide spelling only. Return an empty transcript for silence or background playback.");
            let reference = automatic.is_some_and(|checks| {
                turn.needs_audio_check(checks)
                    && turn
                        .layer
                        .as_ref()
                        .is_some_and(|r| checks[&r.turn_id].reference)
            });
            let lead = before.filter(|prev| reference && turn.reference_context(prev));
            let following = after.filter(|next| {
                lead.is_some_and(|prev| next.end.saturating_sub(prev.start) <= 6500)
                    && turn.reference_context(next)
            });
            let add_previous = |context: &mut String, previous: &Turn| {
                let text = previous.text();
                context.push_str("\nPrevious speech: ");
                context.extend(text.chars().skip(text.chars().count().saturating_sub(350)));
            };
            if !reference {
                context::for_clip(&mut s.context, &range, turns);
            } else if lead.is_none()
                && let Some(previous) = before.filter(|t| !live::muted_line(&t.line))
            {
                add_previous(&mut s.context, previous);
            }
            if reference {
                s.polish_context = false;
                let context = turns[i + 1..]
                    .iter()
                    .take_while(|t| t.start <= turn.end.saturating_add(20_000))
                    .filter(same)
                    .filter(|t| !live::muted_line(&t.line))
                    .filter_map(|t| {
                        t.layer
                            .as_ref()
                            .filter(|r| r.manual_edit.is_none())
                            .map(|r| r.raw_text.as_str())
                    })
                    .take(8)
                    .collect::<Vec<_>>()
                    .join(" ");
                s.context.push_str("\nTranscribe the complete clip in conventional written form. Separate titles, personal names, connecting words and place names with spaces. Use the spelling supported by the surrounding discussion. Later context for spelling: ");
                s.context.extend(context.chars().take(450));
            }
            // Short isolated names can lose their first syllable. Keep the
            // adjacent speech as context and verify both ends before trimming.
            let mut contextual = automatic.and_then(|checks| {
                let row = turn.layer.as_ref()?;
                let (span, text) = checks.get(&row.turn_id)?.cached_for(turn)?;
                (turn.needs_audio_check(checks)
                    && span.start == turn.start
                    && span.end == turn.end
                    && span.source == turn.source
                    && row.span == Some(*span))
                .then(|| text.clone())
            });
            if contextual
                .as_ref()
                .is_some_and(|text| text.trim() == turn.text())
            {
                continue;
            }
            if (range.start < turn.start || range.end > turn.end)
                && contextual.as_ref().is_some_and(|text| {
                    !acceptable(turn, text, &self.languages, &settings.keywords)
                })
            {
                contextual = None;
            }
            if contextual.is_none()
                && let Some(previous) = lead
            {
                // A mismatch in the following speech still leaves the lead-in available.
                for tail in following.into_iter().map(Some).chain([None]) {
                    let mut longer = range.clone();
                    longer.start = previous.start;
                    if let Some(next) = tail {
                        longer.end = next.end;
                    }
                    let audio = longer.read_clip(dir, true)?;
                    let mut sent = 0;
                    let result = live::replay(&s, &audio.pcm, &mut sent).await;
                    if sent > 0 {
                        bill(sent)?
                    }
                    contextual = previous.after_lead_in(&result?, tail);
                    if contextual.is_some() {
                        break;
                    }
                }
            }
            let mut replacement = if let Some(text) = contextual {
                text
            } else {
                if let Some(previous) = lead {
                    add_previous(&mut s.context, previous);
                }
                let mut sent = 0;
                let result = live::replay(&s, &clip.pcm, &mut sent).await;
                if sent > 0 {
                    bill(sent)?
                }
                result?
            };
            if let Some(checks) = automatic
                && turn.needs_audio_check(checks)
                && let Some(row) = &turn.layer
                && let Some(edit) = &row.correction
            {
                let edits = if row.memory_edits.is_empty() {
                    std::slice::from_ref(edit)
                } else {
                    &row.memory_edits
                };
                checks[&row.turn_id].preserve_wording(&mut replacement, edits, &row.display_text);
            }
            if !acceptable(turn, &replacement, &self.languages, &settings.keywords) {
                continue;
            }
            let short_reference = reference && turn.end.saturating_sub(turn.start) <= 2500;
            self.sheet.turns[i].apply_repair(clean(&replacement)?);
            if short_reference
                && let Some(edit) = self.sheet.turns[i]
                    .layer
                    .as_mut()
                    .and_then(|row| row.correction.as_mut())
            {
                edit.reason = "short_reference".into();
            }
        }
        for (n, i) in edges.into_iter().enumerate() {
            progress(targets.len() + n + 1, total);
            let pair = &self.sheet.turns[i..=i + 1];
            if pair[0].repeated_edge(&pair[1]).is_none() {
                continue;
            }
            let mut range = pair[0].clone();
            range.end = pair[1].end;
            let clip = range.read_clip(dir, true)?;
            let mut s = settings.clone();
            s.context.push_str("\nTranscribe this continuous clip verbatim, preserving intentional repetitions and sentence punctuation.");
            context::for_clip(&mut s.context, &range, &self.sheet.turns);
            let mut sent = 0;
            let result = live::replay(&s, &clip.pcm, &mut sent).await;
            if sent > 0 {
                bill(sent)?
            }
            if let Some((left, right)) = pair[0].joined_wording(&pair[1], &result?) {
                let pair = &mut self.sheet.turns[i..=i + 1];
                pair[0].apply_repair(left);
                if right != pair[1].text() {
                    pair[1].apply_repair(right);
                }
            }
        }
        Ok(())
    }
    pub fn commit(&mut self, dir: &Path, before: &Self, old: &str) -> Result<()> {
        for t in &mut self.sheet.turns {
            t.astra_done = false;
        }
        let mut next = before
            .sheet
            .turns
            .iter()
            .chain(&self.sheet.turns)
            .filter_map(|t| t.layer.as_ref().map(|r| r.turn_id))
            .max()
            .unwrap_or(0);
        let mut layers = Vec::new();
        for t in self.sheet.turns.iter_mut().filter(|t| !t.line.is_empty()) {
            if t.layer.is_none() {
                next += 1;
                let mut row = store::TranscriptTurn::new(next, t.text());
                if t.manual {
                    row.manual_edit = Some(t.text().into());
                }
                t.layer = Some(row);
            }
            if let Some(row) = &mut t.layer {
                row.reconcile_dialogue(&t.line);
            }
            layers.push(t.layer.clone().unwrap());
        }
        let new = self.sheet.render();
        if self.sheet == before.sheet {
            return Ok(());
        }
        let path = store::transcript_path(dir)?;
        let current = store::document(dir)?;
        if current.transcript != old {
            return Err(crate::i18n::tr(
                "The transcript has changed. Reopen the meeting.",
                "Transkrypcja zmieniła się. Otwórz spotkanie ponownie.",
            )
            .into());
        }
        // The spelling review finishes the same automatic repair. An undo
        // should restore all of its clips, including the original name.
        let spelling_only =
            self.sheet.turns != before.sheet.turns
                && self.sheet.turns.len() == before.sheet.turns.len()
                && self
                    .sheet
                    .turns
                    .iter()
                    .zip(&before.sheet.turns)
                    .all(|(new, old)| {
                        new == old
                            || old.layer.as_ref().is_some_and(|prior| {
                                prior.short_reference()
                                    && self.undo.as_ref().is_some_and(|snapshot| {
                                        snapshot.turns.iter().filter_map(|t| t.layer.as_ref()).any(
                                            |r| r.turn_id == prior.turn_id && !r.short_reference(),
                                        )
                                    })
                                    && new.layer.as_ref().is_some_and(|row| {
                                        row.turn_id == prior.turn_id
                                            && row.manual_edit.is_none()
                                            && row.correction.as_ref().is_some_and(|edit| {
                                                edit.source == "reference_spelling"
                                                    && edit.heard == prior.display_text
                                            })
                                    })
                            })
                    });
        if !spelling_only && (self.undo.is_some() || before.undo.is_none()) {
            self.undo = Some(before.sheet.clone());
        }
        let prior_view = store::dialogue(old, &current.turns);
        let new_view = store::dialogue(&new, &layers);
        if new.replace("\r\n", "\n") == old.replace("\r\n", "\n") && prior_view == new_view {
            store::save_turns(dir, &layers)?;
            if let Err(e) = self.save(dir) {
                store::save_turns(dir, &current.turns)?;
                return Err(e);
            }
            return Ok(());
        }
        let export = dir.join("Minuta.md");
        let markdown = match fs::read_to_string(&export) {
            Ok(md) => {
                let section = store::transcript_heading(&md);
                let mut updated = md.clone();
                let (lang, lf) = if old.is_empty() {
                    let lf = if md.contains("\r\n") { "\r\n" } else { "\n" };
                    let lang = store::export_language(&md).unwrap_or_else(crate::i18n::current);
                    if !md.is_empty() && !md.ends_with('\n') {
                        updated.push_str(lf);
                    }
                    updated.push_str(&format!("{}{lf}{lf}", lang.heading()));
                    (lang, lf)
                } else {
                    let conflict = crate::i18n::tr(
                        "The transcript in Minuta.md has changed. Both versions have been preserved.",
                        "Zmieniono transkrypcję w Minuta.md. Zachowano obie wersje.",
                    );
                    let section = section.ok_or(conflict)?;
                    let lang = section.language;
                    let previous = lang.transcript(&prior_view).replace("\r\n", "\n");
                    if md[section.body..].replace("\r\n", "\n") != format!("{previous}\n") {
                        return Err(conflict.into());
                    }
                    updated.truncate(if new.is_empty() {
                        section.start
                    } else {
                        section.body
                    });
                    (lang, section.eol)
                };
                if !new.is_empty() {
                    updated.push_str(
                        &lang
                            .transcript(&new_view)
                            .replace("\r\n", "\n")
                            .replace('\n', lf),
                    );
                    updated.push_str(lf);
                }
                Some((md, updated))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.to_string()),
        };
        if current
            .turns
            .iter()
            .any(|r| r.resegment.is_some() || r.attribution.is_some())
        {
            store::keep_original(dir, &store::physical_text(old, current.turns.iter()))?;
        } else {
            store::keep_original(dir, old)?;
        }
        store::replace(&path, &new)?;
        if let Some((_, md)) = &markdown
            && let Err(e) = store::replace(&export, md)
        {
            store::replace(&path, old)?;
            return Err(e);
        }
        let saved = store::save_turns(dir, &layers);
        let changed_rows = saved.is_ok();
        if let Err(e) = saved.and_then(|_| self.save(dir)) {
            store::replace(&path, old)?;
            if let Some((old, _)) = markdown {
                store::replace(&export, old)?
            }
            // A failed atomic row replacement leaves the old rows intact.
            // Restore them only if the subsequent archive write failed.
            if changed_rows {
                store::save_turns(dir, &current.turns)?;
            }
            return Err(e);
        }
        Ok(())
    }
}
fn clean(text: &str) -> Result<String> {
    let value = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if value.is_empty() {
        Err(crate::i18n::tr("Enter the spoken text.", "Wpisz wypowiedź.").into())
    } else {
        Ok(value)
    }
}
fn acceptable(turn: &Turn, value: &str, languages: &[String], keywords: &[String]) -> bool {
    // Include a short margin for VAD clipping and short technical terms.
    let ms = if turn.voiced > 0 {
        turn.voiced
    } else {
        turn.end.saturating_sub(turn.start)
    };
    if ms > 0
        && (value.split_whitespace().count() as u64 > 3 + ms * 6 / 1000
            || value.chars().count() as u64 > 24 + ms * 42 / 1000)
    {
        return false;
    }
    let normalize = |s: &str| {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let text = format!(" {} ", normalize(value));
    let mut matched = std::collections::HashSet::new();
    for term in keywords {
        let term = normalize(term);
        if !term.is_empty() && text.contains(&format!(" {term} ")) {
            matched.insert(term);
        }
    }
    let parts = value
        .split([',', ';', '\n'])
        .filter(|p| !p.trim().is_empty())
        .collect::<Vec<_>>();
    let list = parts.len() >= 5 && parts.iter().all(|p| p.split_whitespace().count() <= 3);
    if (matched.len() >= 4 && (list || matched.len() * 2 >= text.split_whitespace().count()))
        || (list && parts.len() >= 10)
    {
        return false;
    }
    if !value.chars().any(char::is_alphanumeric)
        || unexpected(value, languages)
        || value.trim() == turn.text()
    {
        return false;
    }
    let old = turn.text().trim_start_matches("[niepotwierdzone] ");
    let words = value.split_whitespace().count();
    if turn.line.is_empty() && words < 2 {
        return false;
    }
    if turn.issue(languages) == Some("krótki wynik") && words <= old.split_whitespace().count() {
        return false;
    }
    words * 2 >= old.split_whitespace().count()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn context_stays_out_of_short_reference_repairs() {
        let mut previous = Turn {
            start: 0,
            end: 1200,
            source: 1,
            line: "[00:00] Ada · Here's our guest,".into(),
            layer: Some(store::TranscriptTurn::new(1, "Here's our guest,")),
            ..Default::default()
        };
        let current = Turn {
            start: 1200,
            end: 2800,
            source: 1,
            line: "[00:01] Ada · Docket".into(),
            ..Default::default()
        };
        assert!(current.reference_context(&previous));
        let mut next = Turn {
            start: 2800,
            end: 3750,
            source: 1,
            line: "[00:02] Ada · Thank you.".into(),
            layer: Some(store::TranscriptTurn::new(3, "Thank you.")),
            ..Default::default()
        };
        assert!(current.reference_context(&next));
        assert_eq!(
            previous
                .after_lead_in("Here's our guest, Dr. Wang. Thank you!", Some(&next))
                .as_deref(),
            Some("Dr. Wang.")
        );
        assert!(
            previous
                .after_lead_in("Here's our guest, Dr. Wang. Thank them!", Some(&next))
                .is_none()
        );
        next.apply_repair("Many thanks!".into());
        assert_eq!(
            previous
                .after_lead_in("Here's our guest, Dr. Wang. Thank you!", Some(&next))
                .as_deref(),
            Some("Dr. Wang.")
        );
        let fallback = previous
            .after_lead_in("Here's our guest, Dr. Wang. Thank them!", Some(&next))
            .or_else(|| previous.after_lead_in("Here's our guest, Dr. Wang.", None));
        assert_eq!(fallback.as_deref(), Some("Dr. Wang."));
        next.start += 1;
        assert!(!current.reference_context(&next));
        assert_eq!(
            previous
                .after_lead_in("Here’s our guest, Dr. Wang.", None)
                .as_deref(),
            Some("Dr. Wang.")
        );
        assert!(
            previous
                .after_lead_in("Here is a guest, Dr. Wang.", None)
                .is_none()
        );
        assert!(previous.after_lead_in("Here's our guest.", None).is_none());
        previous.layer.as_mut().unwrap().manual_edit = Some("Private".into());
        assert!(!current.reference_context(&previous));
    }
    #[test]
    fn adjacent_repetition_requires_continuous_audio_and_the_same_speaker() {
        let row = |id, start, text: &str| Turn {
            start,
            end: start + 1500,
            file: "audio.flac".into(),
            source: 1,
            line: format!("[00:00] Ada · {text}"),
            layer: Some(store::TranscriptTurn::new(id, text)),
            ..Default::default()
        };
        let left = row(1, 0, "We met Jo, who");
        let right = row(2, 1500, "Who sent the notes?");
        let joined = "We met Jo, who sent the notes.";
        let mut named_clip = left.clone();
        named_clip.apply_repair("We met Joe, who".into());
        named_clip
            .layer
            .as_mut()
            .unwrap()
            .correction
            .as_mut()
            .unwrap()
            .reason = "short_reference".into();
        let (prefix, _) = named_clip.joined_wording(&right, joined).unwrap();
        named_clip.apply_repair(prefix);
        assert!(named_clip.layer.unwrap().short_reference());
        for punctuated in [
            "We met Jo, who.",
            "We met Jo, who…",
            "We met Jo, who,",
            "We met Jo, who—",
            "We met Jo, „who”",
        ] {
            let a = row(1, 0, punctuated);
            let b = row(2, 1500, "Who, sent the notes?");
            assert_eq!(
                a.joined_wording(&b, joined),
                Some(("We met Jo,".into(), "who sent the notes.".into()))
            );
        }
        let mut a = row(1, 0, "We use Git Hub, who");
        a.apply_repair("We use GitHub, who".into());
        let mut b = row(2, 1500, "Who cent the notes?");
        b.apply_repair("Who sent the notes?".into());
        assert_eq!(
            a.joined_wording(&b, "We use Git Hub, who cent the notes."),
            Some(("We use GitHub,".into(), "who sent the notes.".into()))
        );
        let mut named = row(2, 1500, "jira holds the notes.");
        assert_eq!(
            row(1, 0, "We use SQL")
                .joined_wording(
                    &row(2, 1500, "SQL holds the notes."),
                    "We use sql holds the notes."
                )
                .unwrap()
                .1,
            "SQL holds the notes."
        );
        for (first, second) in [("We think it", "IT works."), ("We think IT", "it works.")] {
            assert_eq!(
                row(1, 0, first)
                    .joined_wording(&row(2, 1500, second), "We think it works.")
                    .unwrap()
                    .1,
                "it works."
            );
        }
        let mut later = row(2, 1500, "The notes mention da Hague.");
        later.apply_repair("The notes mention The Hague.".into());
        let edit = later.layer.as_mut().unwrap().correction.as_mut().unwrap();
        edit.vocabulary = true;
        edit.heard = "da Hague".into();
        edit.likely = "The Hague".into();
        assert_eq!(
            row(1, 0, "We read the")
                .joined_wording(&later, "We read the notes mention da Hague.")
                .unwrap()
                .1,
            "the notes mention The Hague."
        );
        let mut term = named.clone();
        term.apply_repair("Jira holds the notes.".into());
        term.layer
            .as_mut()
            .unwrap()
            .correction
            .as_mut()
            .unwrap()
            .vocabulary = true;
        assert_eq!(
            row(1, 0, "We use jira")
                .joined_wording(&term, "We use jira holds the notes.")
                .unwrap()
                .1,
            "Jira holds the notes."
        );
        let mut mixed = row(2, 1500, "github holds the notes.");
        let mut repeated = row(1, 0, "We use github, not GitHub");
        repeated.apply_repair("We use github".into());
        assert_eq!(
            repeated
                .joined_wording(
                    &row(2, 1500, "GitHub holds the notes."),
                    "We use github holds the notes."
                )
                .unwrap()
                .1,
            "GitHub holds the notes."
        );
        let mut trimmed = row(1, 0, "We use github um");
        trimmed.apply_repair("We use github".into());
        assert_eq!(
            trimmed
                .joined_wording(
                    &row(2, 1500, "GitHub holds the notes."),
                    "We use github holds the notes."
                )
                .unwrap()
                .1,
            "GitHub holds the notes."
        );
        mixed.apply_repair("GitHub holds the notes.".into());
        assert_eq!(
            row(1, 0, "We use github")
                .joined_wording(&mixed, "We use github holds the notes.")
                .unwrap()
                .1,
            "GitHub holds the notes."
        );
        let mut earlier = row(1, 0, "We use jira");
        for (raw, name) in [
            ("git hub", "GitHub"),
            ("jirra", "Jira"),
            ("GitHub", "GitHub"),
        ] {
            let mut first = row(1, 0, &format!("We use {raw}"));
            if raw != name {
                first.apply_repair(format!("We use {name}"));
            }
            let rest = format!("{} holds the notes.", name.to_lowercase());
            assert_eq!(
                first
                    .joined_wording(&row(2, 1500, &rest), &format!("We use {rest}"))
                    .unwrap()
                    .1,
                format!("{name} holds the notes.")
            );
        }
        earlier.apply_repair("We use Jira".into());
        assert_eq!(
            earlier
                .joined_wording(&named, "We use jira holds the notes.")
                .unwrap()
                .1,
            "Jira holds the notes."
        );
        let mut isolated = row(2, 1500, "Hu sent the notes?");
        isolated.apply_repair("Who sent the notes?".into());
        assert_eq!(
            left.joined_wording(&isolated, joined).unwrap().1,
            "who sent the notes."
        );
        named.apply_repair("Jira holds the notes.".into());
        let project = row(1, 0, "We use Jira");
        assert_eq!(
            project
                .joined_wording(&named, "We use jira holds the notes.")
                .unwrap()
                .1,
            "Jira holds the notes."
        );
        assert_ne!(Turn::edge_word("C++"), Turn::edge_word("C"));
        assert_ne!(Turn::edge_word("$5"), Turn::edge_word("5"));
        let mut edited = left.clone();
        edited.apply_repair("We met Joe, who".into());
        edited.repaired = false;
        edited
            .layer
            .as_mut()
            .unwrap()
            .correction
            .as_mut()
            .unwrap()
            .source = "memory".into();
        let mut checked = right.clone();
        checked.apply_repair("who sent the notes?".into());
        assert_eq!(
            edited.joined_wording(&checked, joined),
            Some(("We met Joe,".into(), "who sent the notes.".into()))
        );
        checked
            .layer
            .as_mut()
            .unwrap()
            .correction
            .as_mut()
            .unwrap()
            .source = "reinterpret".into();
        assert!(edited.repeated_edge(&checked).is_none());
        assert_eq!(
            left.joined_wording(&right, joined),
            Some(("We met Jo,".into(), "who sent the notes.".into()))
        );
        for ambiguous in [
            "We met Jo, who who sent the notes.",
            "We met Jo, who sent more files.",
            "We met Jo.",
        ] {
            assert!(left.joined_wording(&right, ambiguous).is_none());
        }
        for case in 0..5 {
            let mut r = right.clone();
            match case {
                0 => r.start += 1,
                1 => r.source = 0,
                2 => r.file = "audio-2.flac".into(),
                3 => r.line = r.format_line("Ben", r.text()),
                _ => r.layer.as_mut().unwrap().manual_edit = Some(r.text().into()),
            }
            assert!(left.repeated_edge(&r).is_none());
        }
    }

    #[test]
    fn shorter_reference_edits_are_checked_even_without_a_separate_model_flag() {
        let mut row = store::TranscriptTurn::new(1, "Two syllables");
        row.correction = Some(store::Correction {
            heard: row.raw_text.clone(),
            likely: "Title".into(),
            source: "memory".into(),
            confidence: 0.99,
            vocabulary: false,
            reason: "context".into(),
        });
        let mut checks = AudioChecks::new();
        check_shortened_references(&mut checks, std::slice::from_ref(&row));
        assert!(checks[&1].reference);
        let mut replay = row.raw_text.clone();
        checks[&1].preserve_wording(
            &mut replay,
            std::slice::from_ref(row.correction.as_ref().unwrap()),
            "Title",
        );
        assert_eq!(replay, row.raw_text);
        let mut fresh = "A different reading".to_string();
        checks[&1].preserve_wording(
            &mut fresh,
            std::slice::from_ref(row.correction.as_ref().unwrap()),
            "Title",
        );
        assert_eq!(fresh, "A different reading");
        row.raw_text.push_str(" in a sentence.");
        checks.clear();
        check_shortened_references(&mut checks, std::slice::from_ref(&row));
        assert!(checks.is_empty());
        row.correction.as_mut().unwrap().vocabulary = true;
        check_shortened_references(&mut checks, std::slice::from_ref(&row));
        assert!(checks[&1].reference);
        checks.clear();
        row.correction.as_mut().unwrap().likely = "TwoSyllables".into();
        check_shortened_references(&mut checks, &[row]);
        assert!(checks.is_empty());
    }

    #[test]
    fn audio_checks_require_current_quoted_unedited_speech() {
        use serde_json::json;
        let turns = [
            json!({"turn_id":7,"text":"volts"}),
            json!({"turn_id":8,"text":"volts","muted":true}),
            json!({"turn_id":9,"text":"volts","display_text":"six volts"}),
            json!({"turn_id":10,"text":"watts"}),
        ];
        let flags = [7, 7, 8, 9, 10, 11]
            .map(|id| json!({"turn_id":id,"quote":"volts","issue":"missing_value"}));
        let checks = audio_checks(&json!({"audio_checks":flags}), &turns);
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[&7].raw, "volts");
        let earlier =
            json!({"turn_id":7,"text":"volts","display_text":"Volts.","memory_edit":true});
        assert!(audio_checks(&json!({"audio_checks":flags}), &[earlier]).contains_key(&7));
        let mut t = Turn {
            line: "[00:01] Ada · volts".into(),
            layer: Some(store::TranscriptTurn::new(7, "volts")),
            end: 1000,
            ..Default::default()
        };
        assert!(t.needs_audio_check(&checks));
        let row = t.layer.as_mut().unwrap();
        row.display_text = "Volts.".into();
        row.correction = Some(store::Correction {
            vocabulary: false,
            heard: "volts".into(),
            likely: "Volts.".into(),
            reason: "context".into(),
            confidence: 1.,
            source: "memory".into(),
        });
        t.line = "[00:01] Ada · Volts.".into();
        assert!(t.needs_audio_check(&checks));
        t.layer
            .as_mut()
            .unwrap()
            .correction
            .as_mut()
            .unwrap()
            .source = "reinterpret".into();
        assert!(!t.needs_audio_check(&checks));
        t.layer = Some(store::TranscriptTurn::new(7, "volts"));
        t.line = "[00:01] Ja (muted) · volts".into();
        assert!(!t.needs_audio_check(&checks));
        t.line = "[00:01] Ada · volts".into();
        t.layer.as_mut().unwrap().manual_edit = Some("volts".into());
        assert!(!t.needs_audio_check(&checks));
        t.layer = Some(store::TranscriptTurn::new(7, "watts"));
        t.line = "[00:01] Ada · watts".into();
        assert!(!t.needs_audio_check(&checks));
    }

    #[test]
    fn audio_recheck_locates_repeated_words_by_their_neighboring_edits() {
        let mut check = AudioCheck {
            cached: None,
            reference: false,
            raw: "15 chairs and 15 tables on Friday for Ben.".into(),
            quotes: ["Friday".into()].into(),
        };
        let correction = |heard: &str, likely: &str| store::Correction {
            vocabulary: false,
            heard: heard.into(),
            likely: likely.into(),
            reason: "context".into(),
            confidence: 1.0,
            source: "memory".into(),
        };
        let edits = [
            correction("15", "50"),
            correction("chairs and 15", "chairs and 60"),
        ];
        for (flag, reading, expected) in [
            (
                "Friday",
                check.raw.clone(),
                "50 chairs and 60 tables on Friday for Ben.",
            ),
            (
                "Friday",
                check.raw.replace("Friday", "Monday"),
                "50 chairs and 60 tables on Monday for Ben.",
            ),
            (
                "15 chairs",
                check.raw.clone(),
                "15 chairs and 15 tables on Friday for Ben.",
            ),
            (
                "15 tables",
                check.raw.clone(),
                "50 chairs and 15 tables on Friday for Ben.",
            ),
            (
                "15 tables",
                check.raw.replace("15 tables", "70 tables"),
                "50 chairs and 70 tables on Friday for Ben.",
            ),
            (
                "15 chairs",
                check.raw.replace("15 chairs", "70 chairs"),
                "70 chairs and 15 tables on Friday for Ben.",
            ),
        ] {
            check.quotes = [flag.into()].into();
            let mut replacement = reading;
            check.preserve_wording(
                &mut replacement,
                &edits,
                "50 chairs and 60 tables on Friday for Ben.",
            );
            assert_eq!(replacement, expected, "{flag}");
        }
    }

    #[test]
    fn audio_repair_keeps_independent_wording_but_wins_on_the_flagged_span() {
        let check = AudioCheck {
            cached: None,
            reference: false,
            raw: "Meter reed 15 volts todai".into(),
            quotes: ["15 volts".into()].into(),
        };
        let mut edit = store::Correction {
            vocabulary: false,
            heard: "reed".into(),
            likely: "read".into(),
            reason: "context".into(),
            confidence: 0.99,
            source: "memory".into(),
        };
        let mut replacement = "Meter reed 5 volts todai".to_owned();
        let mut second = edit.clone();
        second.heard = "todai".into();
        second.likely = "today".into();
        check.preserve_wording(
            &mut replacement,
            &[edit.clone(), second],
            "Meter read 15 volts today",
        );
        assert_eq!(replacement, "Meter read 5 volts today");
        edit.heard = "15".into();
        edit.likely = "9".into();
        let mut unchanged = check.raw.clone();
        check.preserve_wording(&mut unchanged, &[edit], "Meter reed 9 volts todai");
        assert_eq!(unchanged, check.raw);
    }

    #[test]
    fn audio_checks_protect_each_flagged_span_across_batches() {
        use serde_json::json;
        let flags = |text: &str, quotes: &[&str]| {
            let items = quotes
                .iter()
                .map(|q| json!({"turn_id":1,"issue":"conflict","quote":q}))
                .collect::<Vec<_>>();
            audio_checks(
                &json!({"audio_checks":items}),
                &[json!({"turn_id":1,"text":text})],
            )
        };
        let raw = "15 volts for two AAA cells";
        let mut checks = flags(raw, &["15 volts", "AAA"]);
        merge_audio_checks(&mut checks, flags(raw, &["AAA", "two"]));
        assert_eq!(checks[&1].quotes.len(), 3);
        let mut replacement = "15 volts for two AA cells".to_owned();
        checks[&1].preserve_wording(
            &mut replacement,
            &[store::Correction {
                vocabulary: false,
                heard: "15".into(),
                likely: "1.5".into(),
                reason: "context".into(),
                confidence: 0.99,
                source: "memory".into(),
            }],
            "1.5 volts for two AAA cells",
        );
        assert_eq!(replacement, "15 volts for two AA cells");
        merge_audio_checks(&mut checks, flags("15 watts", &["watts"]));
        assert_eq!(checks[&1].quotes, ["watts".to_owned()].into());
    }

    #[test]
    fn attribution_preserves_manual_teams_and_microphone() {
        let mut t = Turn {
            line: "[00:00] Rozmówcy · Hello".into(),
            source: 1,
            ..Default::default()
        };
        assert!(t.can_attribute());
        t.manual = true;
        assert!(!t.can_attribute());
        t.manual = false;
        t.line = "[00:00] Ada · Hello".into();
        assert!(!t.can_attribute());
        t.line = "[00:00] Speaker 2 (?) · Hello".into();
        assert!(t.can_attribute());
        t.remote = Some("Speaker 2 (?)".into());
        assert!(!t.can_attribute());
        t.remote = None;
        t.source = 0;
        assert!(!t.can_attribute());
    }
    #[tokio::test]
    async fn offline_analysis_failure_keeps_transcript() {
        let mut a = Archive::default();
        a.sheet.turns.push(Turn {
            file: "../audio.wav".into(),
            source: 1,
            line: "[00:00] Rozmówcy · Hello".into(),
            ..Default::default()
        });
        let before = a.sheet.render();
        assert!(
            a.improve_speakers(tempfile::tempdir().unwrap().path(), |_, _| {})
                .await
                .is_err()
        );
        assert_eq!(a.sheet.render(), before);
    }
    #[tokio::test]
    #[ignore = "read-only stereo fixture with local pyannote"]
    async fn full_track_attribution_replay() {
        let dir = std::path::PathBuf::from(std::env::var_os("MINUTA_ATTRIBUTION_DIR").unwrap());
        let text = fs::read_to_string(dir.join("transcript.txt")).unwrap();
        let mut a = Archive::load(&dir, &text, 0, "pl,en").unwrap();
        let before = a.sheet.turns.clone();
        let changed = a
            .improve_speakers(&dir, |n, _| println!("speaker analysis {n}%"))
            .await
            .unwrap();
        let mut labels = std::collections::HashSet::new();
        let coverage = |rows: &[Turn]| {
            rows.iter()
                .filter(|t| t.source == 1 && t.speaker().ends_with(" (?)"))
                .count()
        };
        println!(
            "numbered turns before {}, after {}",
            coverage(&before),
            coverage(&a.sheet.turns)
        );
        for (old, new) in before.iter().zip(&a.sheet.turns) {
            if !old.can_attribute() {
                assert_eq!(old.line, new.line);
            }
            assert_eq!(old.text(), new.text());
            if new.source == 1 && new.speaker().ends_with(" (?)") {
                labels.insert(new.speaker());
            }
        }
        println!("changed {changed}, unique labels {}", labels.len());
        assert!(changed > 0);
    }
    #[test]
    #[ignore = "read-only M4 automatic repair"]
    fn repair_dump_replay() {
        let dir = std::path::PathBuf::from(std::env::var_os("MINUTA_COMMENTARY_DIR").unwrap());
        let text = fs::read_to_string(dir.join("transcript.txt")).unwrap();
        let dump = text
            .lines()
            .find_map(|s| s.strip_prefix("[03:06] Ja · "))
            .unwrap();
        let keys = dump
            .trim_end_matches('.')
            .split(", ")
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert_eq!(keys.len(), 32);
        for voiced in [750, 20000] {
            assert!(!acceptable(
                &Turn {
                    voiced,
                    ..Default::default()
                },
                dump,
                &[],
                &keys
            ));
        }
    }
    #[test]
    fn rejects_glossary_and_impossible_repair_rate() {
        let keys = (0..32).map(|i| format!("Tool{i}")).collect::<Vec<_>>();
        let mut t = Turn {
            voiced: 750,
            end: 4050,
            ..Default::default()
        };
        assert!(!acceptable(&t, &keys.join(", "), &[], &keys));
        assert!(!acceptable(&t, "a b c d e f g h i j", &[], &[]));
        assert!(acceptable(&t, "Tool1 działa.", &[], &keys));
        t.voiced = 20000;
        assert!(!acceptable(&t, &keys.join(", "), &[], &keys));
        assert!(!acceptable(&t, &keys[4..14].join(" "), &[], &keys));
    }
    #[test]
    fn quality_speaker_edits_keep_joined_ownership_together() {
        let mut archive = Archive::default();
        for (i, text) in ["", "alpha beta"].into_iter().enumerate() {
            let mut row = store::TranscriptTurn::new(i as u64 + 1, ["alpha", "beta"][i]);
            row.resegment = Some(store::Resegmentation {
                group: vec![1, 2],
                text: text.into(),
            });
            archive.sheet.turns.push(Turn {
                source: 1,
                start: i as u64 * 1000,
                line: format!("[00:0{i}] Speaker 1 (?) · {text}"),
                layer: Some(row),
                ..Default::default()
            });
        }
        archive
            .edit(Action::Speakers {
                matches: vec![(1, "Ada".into())],
            })
            .unwrap();
        assert!(archive.sheet.turns.iter().all(|t| t.speaker() == "Ada"));
        archive.sheet.turns[1].manual = false;
        archive
            .edit(Action::Channel { name: "Ben".into() })
            .unwrap();
        assert!(archive.sheet.turns.iter().all(|t| t.speaker() == "Ada"));
    }

    #[test]
    fn review_gaps_do_not_shift_speaker_edits() {
        let mut archive = Archive::default();
        archive.sheet.turns = vec![
            Turn {
                voiced: 1000,
                ..Default::default()
            },
            Turn {
                line: "[00:02] Rozmówcy · Hello".into(),
                source: 1,
                ..Default::default()
            },
        ];
        let view = archive.view();
        assert!(view["rows"][0]["line_index"].is_null());
        assert_eq!(view["rows"][1]["line_index"], 0);
        assert_eq!(view["rows"][1]["id"], 1);
    }
    fn fixture() -> std::path::PathBuf {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("_scratch")
            .join(format!(
                "quality-{}-{}",
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap()
            ));
        fs::create_dir(&path).unwrap();
        path
    }
    #[test]
    fn first_turn_uses_the_language_of_an_existing_note() {
        let dir = fixture();
        fs::write(dir.join("Minuta.md"), "## Moje notatki\r\n\r\nTest\r\n\r\n").unwrap();
        let mut archive = Archive::load(&dir, "", 12000, "pl").unwrap();
        let before = archive.clone();
        archive
            .edit(Action::Insert {
                start: 2000,
                name: "Ja".into(),
                text: "OK".into(),
            })
            .unwrap();
        archive.commit(&dir, &before, "").unwrap();
        let md = fs::read_to_string(dir.join("Minuta.md")).unwrap();
        assert!(md.contains("## Transkrypcja\r\n\r\n[00:02] Ja · OK"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn memory_manual_and_undo_keep_all_earlier_visible_quotes() {
        let dir = fixture();
        let original = "[00:01] Ada · Original";
        fs::write(dir.join("transcript.txt"), original).unwrap();
        let mut archive = Archive::load(&dir, original, 4500, "en").unwrap();
        for wording in ["First correction", "Second correction"] {
            let before = archive.clone();
            let mut row = archive.sheet.turns[0].layer.clone().unwrap();
            row.display_text = wording.into();
            row.correction = Some(store::Correction {
                heard: row.raw_text.clone(),
                likely: wording.into(),
                reason: "context".into(),
                source: "memory".into(),
                vocabulary: false,
                confidence: 1.,
            });
            archive.correct_words(&[row]);
            archive
                .commit(&dir, &before, &before.sheet.render())
                .unwrap();
        }
        let before = archive.clone();
        archive
            .edit(Action::Edit {
                id: 0,
                text: "User wording".into(),
            })
            .unwrap();
        archive
            .commit(&dir, &before, &before.sheet.render())
            .unwrap();
        let mut reopened = Archive::load(&dir, &archive.sheet.render(), 4500, "en").unwrap();
        let before = reopened.clone();
        reopened.edit(Action::Undo).unwrap();
        reopened
            .commit(&dir, &before, &before.sheet.render())
            .unwrap();
        let doc = store::document(&dir).unwrap();
        let row = &doc.turns[0];
        assert_eq!(row.visible(), "Second correction");
        for old in ["First correction", "Second correction", "User wording"] {
            assert!(row.supports(old), "{old}: {:?}", row.prior_evidence);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn spelling_recheck_preserves_batch_undo() {
        let dir = fixture();
        let original = "[00:01] Rozmówcy · A name\n[00:02] Rozmówcy · More speech";
        fs::write(dir.join("transcript.txt"), original).unwrap();
        let mut archive = Archive::load(&dir, original, 4500, "en").unwrap();
        let before = archive.clone();
        archive.sheet.turns[0].apply_repair("Jon".into());
        archive.sheet.turns[0]
            .layer
            .as_mut()
            .unwrap()
            .correction
            .as_mut()
            .unwrap()
            .reason = "short_reference".into();
        archive.sheet.turns[1].apply_repair("More speech.".into());
        archive.commit(&dir, &before, original).unwrap();
        let before = archive.clone();
        let mut row = archive.sheet.turns[0].layer.clone().unwrap();
        row.display_text = "John".into();
        let edit = row.correction.as_mut().unwrap();
        edit.heard = "Jon".into();
        edit.likely = "John".into();
        edit.source = "reference_spelling".into();
        for action in [
            Action::Edit {
                id: 1,
                text: "User edit".into(),
            },
            Action::Channel { name: "Jan".into() },
            Action::Insert {
                start: 0,
                name: "Ada".into(),
                text: "Opening".into(),
            },
        ] {
            let manual_dir = fixture();
            fs::write(manual_dir.join("transcript.txt"), before.sheet.render()).unwrap();
            let mut intervening = archive.clone();
            intervening.edit(action).unwrap();
            assert_ne!(intervening.sheet.render(), before.sheet.render());
            intervening
                .commit(&manual_dir, &before, &before.sheet.render())
                .unwrap();
            let manual = intervening.clone();
            intervening.correct_words(std::slice::from_ref(&row));
            intervening
                .commit(&manual_dir, &manual, &manual.sheet.render())
                .unwrap();
            intervening.edit(Action::Undo).unwrap();
            assert_eq!(intervening.sheet.render(), manual.sheet.render());
            fs::remove_dir_all(manual_dir).unwrap();
        }
        archive.correct_words(&[row]);
        archive
            .commit(&dir, &before, &before.sheet.render())
            .unwrap();
        let mut saved = Archive::load(&dir, &archive.sheet.render(), 4500, "en").unwrap();
        saved.edit(Action::Undo).unwrap();
        assert_eq!(saved.sheet.render(), original);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn legacy_review_preserves_manual_text_and_undo_across_reopen() {
        let dir = fixture();
        let text = "[00:01] Ja · Dzień dobry\n[00:02] Rozmówcy · Врата в цалом tabele";
        let md = format!("Nagłówek\r\n## Transkrypcja\n\n{text}\n");
        fs::write(dir.join("transcript.txt"), text).unwrap();
        fs::write(dir.join("Minuta.md"), &md).unwrap();
        let mut archive = Archive::load(&dir, text, 12000, "pl, en").unwrap();
        let named = text.replace("Rozmówcy", "Jan");
        let mut older = Archive::load(&dir, &named, 12000, "pl").unwrap();
        older.edit(Action::Channel { name: "Ewa".into() }).unwrap();
        assert_eq!(older.sheet.render(), named);
        let before = archive.clone();
        assert_eq!(archive.view()["issues"], 1);
        assert!(acceptable(
            &archive.sheet.turns[1],
            "Zwraca całą tabelę",
            &archive.languages,
            &[]
        ));
        assert!(!acceptable(
            &archive.sheet.turns[1],
            "Врата в цалом",
            &archive.languages,
            &[]
        ));
        assert!(!unexpected("Привіт", &["uk".into()]));
        archive
            .edit(Action::Channel { name: "Jan".into() })
            .unwrap();
        archive.commit(&dir, &before, text).unwrap();
        let new = store::document(&dir).unwrap().transcript;
        assert_eq!(new, text.replace("Rozmówcy", "Jan"));
        assert_eq!(
            fs::read_to_string(dir.join("transcript-original.txt")).unwrap(),
            text
        );
        let mut loaded = Archive::load(&dir, &new, 12000, "pl").unwrap();
        let appended = format!("{new}\n[00:13] Ja · Wznowienie");
        let longer = Archive::load(&dir, &appended, 15000, "pl").unwrap();
        assert_eq!(longer.sheet.render(), appended);
        assert!(longer.undo.is_none());
        let before = loaded.clone();
        loaded.edit(Action::Undo).unwrap();
        loaded.commit(&dir, &before, &new).unwrap();
        assert_eq!(fs::read_to_string(dir.join("Minuta.md")).unwrap(), md);
        assert_eq!(store::document(&dir).unwrap().transcript, text);
        fs::write(dir.join("Minuta.md"), md.replace("tabele", "dane")).unwrap();
        let before = loaded.clone();
        loaded
            .edit(Action::Edit {
                id: 1,
                text: "Zwraca całą tabelę".into(),
            })
            .unwrap();
        assert!(loaded.commit(&dir, &before, text).is_err());
        assert_eq!(store::document(&dir).unwrap().transcript, text);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn mixed_archive_preserves_segment_offsets_and_channels() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        for (i, name) in ["audio.wav", "audio-0002.wav", "audio-0003.wav"]
            .iter()
            .enumerate()
        {
            let path = dir.join(name);
            let mut wav = hound::WavWriter::create(&path, crate::audio::SPEC).unwrap();
            for _ in 0..24000 {
                wav.write_sample(10 + i as i16).unwrap();
                wav.write_sample(20 + i as i16).unwrap();
            }
            wav.finalize().unwrap();
            if i != 0 {
                recording::compress(&path).unwrap();
            }
        }
        assert_eq!(
            crate::next_segment(dir).unwrap(),
            dir.join("audio-0004.wav")
        );
        let sheet = Sheet::legacy(dir, "[00:00] Ja · A\n[00:01] Ewa · B\n[00:02] Ja · C", 3000);
        assert_eq!(sheet.turns.len(), 3);
        for (turn, expected) in sheet.turns.iter().zip([10, 21, 12]) {
            assert_eq!(turn.clip(dir).unwrap(), vec![expected; 24000]);
        }
    }

    #[test]
    fn automatic_mic_repair_matches_live_filter_across_segment_boundaries() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let path = dir.join("audio-0002.wav");
        let mut wav = hound::WavWriter::create(&path, crate::audio::SPEC).unwrap();
        let mut seed = 41_u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed as i32 >> 18) as i16
        };
        let output: Vec<_> = (0..48000).map(|_| noise()).collect();
        let mut mic = Vec::new();
        for (i, &sample) in output.iter().enumerate() {
            let echo = i.checked_sub(141 * 24).map_or(0, |j| output[j] / 8);
            let reply = if (36000..40800).contains(&i) {
                noise()
            } else {
                0
            };
            mic.push(echo + reply);
            wav.write_sample(echo + reply).unwrap();
            wav.write_sample(sample).unwrap();
        }
        wav.finalize().unwrap();
        let live: Vec<_> = crate::audio::replay_packets(&path)
            .into_iter()
            .filter(|p| p.source == 0)
            .flat_map(|p| p.pcm)
            .collect();
        assert!(live[30000..36000].iter().all(|&x| x == 0));
        assert_eq!(live[36000..40800], mic[36000..40800]);
        for file in ["audio-0002.wav", "audio-0002.flac"] {
            if file.ends_with(".flac") {
                recording::compress(&path).unwrap();
            }
            let mut turn = Turn {
                file: file.into(),
                offset: 10000,
                start: 11257,
                end: 11843,
                ..Turn::default()
            };
            let range = 1257 * 24..1843 * 24;
            let filtered = turn.read_clip(dir, true).unwrap();
            assert!(filtered.echo_reduced);
            assert_eq!(filtered.pcm, live[range.clone()]);
            assert_eq!(turn.clip(dir).unwrap(), mic[range.clone()]);
            turn.source = 1;
            assert_eq!(turn.read_clip(dir, true).unwrap().pcm, output[range]);
        }
    }

    #[test]
    fn weak_echo_remnants_do_not_trigger_repair_but_a_short_reply_can() {
        let mut clip = recording::RepairClip {
            pcm: [vec![0; 12000], vec![70; 2400], vec![150; 2400]].concat(),
            echo_reduced: true,
        };
        assert!(!has_repair_speech(&clip));
        clip.echo_reduced = false;
        assert!(has_repair_speech(&clip));
        clip.echo_reduced = true;
        clip.pcm.extend([500; 1200]);
        assert!(has_repair_speech(&clip));
    }

    #[test]
    fn automatic_repair_keeps_mono_samples_up_to_the_recording_end() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("audio.wav");
        let mut wav = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 1,
                ..crate::audio::SPEC
            },
        )
        .unwrap();
        for i in 0..2401i16 {
            wav.write_sample(i).unwrap();
        }
        wav.finalize().unwrap();
        assert_eq!(
            recording::repair_mic(&path, 37, 100).unwrap().pcm,
            (888..2401).collect::<Vec<i16>>()
        );
    }

    #[test]
    fn filtered_rows_stay_in_quality_only() {
        let dir = tempfile::tempdir().unwrap();
        let feed = Captions::resume(String::new(), 0);
        let mut c = feed.lock().unwrap();
        c.filtered.insert((0, 0), "모두".into());
        c.spans.insert((0, 0), (500, 300));
        let settings:Settings=serde_json::from_value(serde_json::json!({"model":"whisper","account":"work","languages":["pl","en"],"delay":"medium","keywords":[],"context":""})).unwrap();
        capture(dir.path(), &c, "audio.wav", &settings).unwrap();
        let a = Archive::load(dir.path(), "", 500, "pl").unwrap();
        assert_eq!(a.sheet.render(), "");
        assert_eq!(a.sheet.turns[0].filtered.as_deref(), Some("모두"));
        assert_eq!(a.view()["rows"][0]["issue"], "alfabet");
    }
    #[test]
    fn resumed_session_recovers_missing_turn_from_correct_side() {
        let dir = fixture();
        let file = "audio-0002.wav";
        let mut wav = hound::WavWriter::create(
            dir.join(file),
            hound::WavSpec {
                channels: 2,
                sample_rate: 24000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for i in 0..48000 {
            wav.write_sample(33i16).unwrap();
            wav.write_sample(if i < 2400 { -600i16 } else { -200i16 })
                .unwrap();
        }
        wav.finalize().unwrap();
        let feed = Captions::resume("[00:01] Ja · Test".into(), 65000);
        let mut c = feed.lock().unwrap();
        c.set_pair("Ewa").unwrap();
        c.spans.insert((150, 1), (1900, 1100));
        c.spans.insert((0, 0), (100, 0));
        c.lines.insert((0, 0), "Co dalej?".into());
        let settings:Settings=serde_json::from_value(serde_json::json!({"model":"gpt-live-transcribe","account":"work","languages":["pl","en"],"delay":"medium","keywords":[],"context":""})).unwrap();
        capture(&dir, &c, file, &settings).unwrap();
        let mut legacy = store::TranscriptTurn::legacy(&c.transcript());
        restore_spans(&dir, &c.transcript(), &mut legacy);
        let measured = legacy[1].span.unwrap();
        assert_eq!(
            (measured.start, measured.end, measured.source),
            (65000, 65100, 0)
        );
        let mut mismatched = store::TranscriptTurn::legacy("different");
        restore_spans(&dir, "different", &mut mismatched);
        assert!(mismatched[0].span.is_none());
        let mut a = Archive::load(&dir, &c.transcript(), 67000, "pl").unwrap();
        assert_eq!(a.view()["issues"], 1);
        let t = &a.sheet.turns[2];
        assert_eq!(t.start, 65150);
        assert_eq!(t.clip(&dir).unwrap(), vec![-200; 42000]);
        let mut imported = a.clone();
        imported
            .edit(Action::Insert {
                start: 65150,
                name: "Ewa".into(),
                text: "Odpowiedź z Teams".into(),
            })
            .unwrap();
        assert_eq!(imported.view()["issues"], 0);
        assert_eq!(imported.sheet.turns.len(), 3);
        assert_eq!(imported.sheet.turns[2].end, 66900);
        a.edit(Action::Edit {
            id: 2,
            text: "Odpowiedź".into(),
        })
        .unwrap();
        assert!(a.sheet.render().ends_with("[01:05] Ewa · Odpowiedź"));
        let mut missed = Sheet::default();
        assert!(speech_range(&vec![200; 24000]).is_none());
        assert!(!acceptable(
            &Turn::default(),
            "Dziękuję.",
            &a.languages,
            &[]
        ));
        add_gaps(&dir, file, &c, &mut missed).unwrap();
        assert_eq!(missed.turns.len(), 1);
        assert_eq!(missed.turns[0].source, 1);
        assert_eq!(missed.turns[0].start, 65000);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    #[ignore = "requires MINUTA_TEST_ARCHIVE"]
    fn inspect_archive() {
        let dir = std::path::PathBuf::from(std::env::var("MINUTA_TEST_ARCHIVE").unwrap());
        let doc = store::document(&dir).unwrap();
        let m = store::read(&dir).unwrap();
        let data = Archive::load(&dir, &doc.transcript, m.duration, &m.language).unwrap();
        assert_eq!(data.sheet.render(), doc.transcript);
        let view = data.view();
        println!("issues={} unknown={}", view["issues"], view["unknown"]);
        for t in data
            .sheet
            .turns
            .iter()
            .filter(|t| t.issue(&data.languages).is_some())
        {
            if t.line.is_empty() {
                println!("gap {}..{} ms", t.start, t.end)
            }
            if t.end > t.start {
                assert!(!t.clip(&dir).unwrap().is_empty());
            }
        }
    }
    #[test]
    fn metadata_only_change_and_undo_survive_reopening() {
        let dir = fixture();
        let mut a = Archive::default();
        a.sheet.turns.push(Turn {
            source: 1,
            voiced: 3000,
            ..Turn::default()
        });
        let before = a.clone();
        a.edit(Action::Channel { name: "Jan".into() }).unwrap();
        a.commit(&dir, &before, "").unwrap();
        let mut b = Archive::load(&dir, "", 0, "pl").unwrap();
        assert_eq!(b.sheet.turns[0].speaker(), "Jan");
        b.edit(Action::Undo).unwrap();
        b.commit(&dir, &a, "").unwrap();
        let restored = Archive::load(&dir, "", 0, "pl").unwrap();
        assert_eq!(restored.sheet.turns[0].speaker(), "Rozmówcy");
        assert!(restored.undo.is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn billing_keeps_corrections_across_resume() {
        let mut report = crate::costs::Report::new("gpt-live-transcribe");
        report.audio([60000, 0]);
        report.repair(60000);
        report.resume("whisper");
        report.audio([12000, 0]);
        report.repair(60000);
        report.resume("gpt-live-transcribe");
        report.audio([60000, 0]);
        assert!((report.audio_usd.unwrap() - 0.043).abs() < 0.00001);
    }
}
