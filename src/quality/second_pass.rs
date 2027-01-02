//! Opt-in Stop pilot. Work on a copy of the saved audio index, after both
//! producers and live corrections finish. Only Archive::commit publishes it.
use super::*;
use crate::{cohere, diagnostics, speakers, voices};
use std::{ops::Range, time::Duration};

const MIN_MS: u64 = 20_000;
const MAX_MS: u64 = 30_000;
const LIMIT: usize = 4;

pub(crate) fn enabled(settings: &Settings, opt_in: Option<&str>) -> bool {
    settings.model == cohere::ID
        && settings.voices
        && !settings.private_meeting
        && opt_in == Some("1")
}

fn eligible(t: &Turn, c: &Captions, file: &str) -> bool {
    let Some(row) = &t.layer else { return false };
    if t.file != file
        || t.offset != c.offset_ms
        || t.start < t.offset
        || t.start >= t.end
        || !t.can_attribute()
        || t.private_audio
        || t.filtered.is_some()
        || t.estimated
        || t.live_checked
        || t.repaired
        || row.private_audio
        || row.speaker_locked
        || row.manual_edit.is_some()
        || row.correction.is_some()
        || row.visible() != row.raw_text
        || row.visible() != t.text()
        || !speakers::automatic_label(t.speaker())
        || row.span
            != Some(store::TurnSpan {
                start: t.start,
                end: t.end,
                source: 1,
            })
    {
        return false;
    }
    let (a, b) = (t.start - t.offset, t.end - t.offset);
    c.can_revise_voice(a)
        && c.remote_name(a).is_none()
        && c.voices.complete_through(b)
        && !c.mute.exclusions(a, b).iter().any(|&(x, y)| x < b && y > a)
}

// Ranges address the combined archive, but only computer captions determine
// continuity. Interleaved microphone rows stay in place and break joins.
fn windows(archive: &Archive, c: &Captions) -> Vec<Range<usize>> {
    let turns = &archive.sheet.turns;
    let mut result = Vec::new();
    let remote: Vec<_> = turns
        .iter()
        .enumerate()
        .filter_map(|(i, t)| (t.source == 1).then_some(i))
        .collect();
    let mut i = 0;
    while i < remote.len() && result.len() < LIMIT {
        let start = remote[i];
        if !eligible(&turns[start], c, &archive.latest) {
            i += 1;
            continue;
        }
        let mut last = start;
        i += 1;
        while let Some(&next) = remote.get(i)
            && turns[next].start == turns[last].end
            && turns[next].end.saturating_sub(turns[start].start) <= MAX_MS
            && eligible(&turns[next], c, &archive.latest)
        {
            last = next;
            i += 1;
        }
        if (MIN_MS..=MAX_MS).contains(&(turns[last].end - turns[start].start)) {
            result.push(start..last + 1);
        }
    }
    result
}

// Count exclusive 80 ms frames by midpoint, separately in every gap,
// including the leading and trailing edges. Overlap (-1) is not evidence.
fn uncovered(words: &[cohere::Word], frames: &[i8], shift: u64, duration: u64) -> bool {
    let mut from = shift;
    for (a, b) in words
        .iter()
        .map(|w| (w.1, w.2))
        .chain([(duration, duration)])
    {
        let to = shift + a;
        let mut speech = 0;
        for i in from / 80..to.div_ceil(80) {
            if (from..to).contains(&(i * 80 + 40)) && frames[i as usize] > 0 {
                speech += 80;
                if speech >= 1000 {
                    return true;
                }
            }
        }
        from = shift + b;
    }
    false
}

fn sentence_end(text: &str) -> bool {
    text.trim_end_matches(['"', '”', '»', ')', ']'])
        .ends_with(['.', '?', '!', '…'])
}

// Preserve the physical IDs, raw quotes and recording spans behind each
// presentation. A word straddling a cut belongs to the side with its midpoint.
fn apply(turns: &mut [Turn], words: &[cohere::Word], labels: &[(u64, u8)], c: &Captions) -> bool {
    let origin = turns[0].start;
    let mut at = 0;
    let mut ranges = Vec::new();
    for (index, t) in turns.iter().enumerate().filter(|(_, t)| t.source == 1) {
        let start = at;
        while at < words.len() && origin + (words[at].1 + words[at].2) / 2 < t.end {
            at += 1;
        }
        if at == start {
            return false;
        }
        ranges.push((index, start..at));
    }
    let mut joinable = vec![false; turns.len()];
    for (index, range) in ranges {
        let t = &mut turns[index];
        let original = speakers::number(t.speaker());
        let text = words[range.clone()]
            .iter()
            .map(|w| w.0.trim())
            .collect::<Vec<_>>()
            .join(" ");
        if t.text() != text {
            t.apply_repair(text.clone());
        }
        let mut parts = Vec::new();
        let mut start = range.start;
        for i in range.clone() {
            if i + 1 == range.end || sentence_end(words[i].0.trim()) {
                let mut sentence = words[start..=i]
                    .iter()
                    .map(|w| w.0.trim())
                    .collect::<Vec<_>>()
                    .join(" ");
                if i + 1 != range.end {
                    sentence.push(' ');
                }
                let votes = labels[start..=i]
                    .iter()
                    .map(|&(ms, id)| ((origin + ms).max(t.start), id))
                    .collect();
                parts.extend(dialogue::speaker_parts(
                    &sentence,
                    votes,
                    c.voices.voice_offset(),
                ));
                start = i + 1;
            }
        }
        let row = t.layer.as_mut().unwrap();
        for (i, part) in parts.iter_mut().enumerate() {
            if let Some(name) = c.part_name(row.turn_id, i, part) {
                part.speaker.clone_from(name);
                row.speaker_locked = true;
            }
        }
        let speaker = if parts.len() == 1 {
            parts.pop().unwrap().speaker
        } else {
            "Rozmówcy".into()
        };
        joinable[index] =
            !row.mixed_voices && original.is_some() && original == speakers::number(&speaker);
        row.dialogue = parts;
        t.line = t.format_line(&speaker, &text);
    }
    // Join forced cuts only for an unambiguous single speaker. The existing
    // overlay maps words back to their contributing spans and supports Undo.
    let mut i = 0;
    while i < turns.len() {
        let first = i;
        i += 1;
        while i < turns.len()
            && joinable[first]
            && joinable[i]
            && turns[i].speaker() == turns[first].speaker()
            && !sentence_end(turns[i - 1].text())
        {
            i += 1;
        }
        if i > first + 1 {
            let group: Vec<_> = turns[first..i]
                .iter()
                .map(|t| t.layer.as_ref().unwrap().turn_id)
                .collect();
            let mut text = turns[first..i]
                .iter()
                .map(Turn::text)
                .collect::<Vec<_>>()
                .join(" ");
            for t in &mut turns[first..i] {
                t.line = t.format_line(t.speaker(), &text);
                t.layer.as_mut().unwrap().resegment = Some(store::Resegmentation {
                    group: group.clone(),
                    text: std::mem::take(&mut text),
                });
            }
        }
    }
    true
}

async fn window_labels(
    c: &Captions,
    turns: &[Turn],
    frames: &[i8],
    words: &[cohere::Word],
    votes: &mut voices::TimedVotes,
) -> Result<voices::WordLabels> {
    let start = turns[0].start - c.offset_ms;
    let end = turns.last().unwrap().end - c.offset_ms;
    // Dominance over the entire window hides short replies. Even when all
    // captions agree, ask for word votes if there is overlap or a second voice.
    if let Some(id) = c.voices.number(start, end)
        && turns
            .iter()
            .filter(|t| t.source == 1)
            .all(|t| c.voices.number(t.start - c.offset_ms, t.end - c.offset_ms) == Some(id))
        && frames
            .iter()
            .all(|&v| v == 0 || (v > 0 && v as u64 + c.voices.voice_offset() == id))
    {
        return Ok(words
            .iter()
            .map(|w| (w.1, (id - c.voices.voice_offset()) as u8))
            .collect());
    }
    votes
        .labels(start, end - start, frames, words)
        .await
        .map_err(|e| e.to_string())
}

async fn stage<F: Future<Output = Result<Vec<cohere::Word>>> + Send>(
    dir: &Path,
    c: &Captions,
    archive: &mut Archive,
    mut decode: impl FnMut(Vec<i16>) -> F,
) -> Result<()> {
    let mut votes = voices::TimedVotes::default();
    for range in windows(archive, c) {
        let turns = &mut archive.sheet.turns[range];
        let start = turns[0].start - c.offset_ms;
        let end = turns.last().unwrap().end - c.offset_ms;
        let duration = end - start;
        let path = dir.join(&archive.latest);
        let pcm =
            tokio::task::spawn_blocking(move || recording::computer_clip(&path, start, duration))
                .await
                .map_err(|e| e.to_string())??;
        let words = decode(pcm).await?;
        if words.is_empty()
            || words
                .iter()
                .any(|(s, a, b)| s.split_whitespace().count() != 1 || a >= b || *b > duration)
            || words.windows(2).any(|p| p[0].2 > p[1].1)
        {
            diagnostics::speech(dir, "cohere_second_pass_invalid", 1, start, false);
            continue;
        }
        let frames = c.voices.frames(start, end);
        if !frames.iter().any(|&v| v > 0) || uncovered(&words, &frames, start % 80, duration) {
            diagnostics::speech(dir, "cohere_second_pass_gap", 1, start, false);
            continue;
        }
        let labels = window_labels(c, turns, &frames, &words, &mut votes).await?;
        if !apply(turns, &words, &labels, c) {
            diagnostics::speech(dir, "cohere_second_pass_empty_row", 1, start, false);
        }
    }
    Ok(())
}

async fn reconcile<F: Future<Output = Result<Vec<cohere::Word>>> + Send>(
    dir: &Path,
    c: &Captions,
    before: &Archive,
    budget: Duration,
    decode: impl FnMut(Vec<i16>) -> F,
) -> Result<&'static str> {
    let old = c.transcript();
    let mut archive = before.clone();
    let result = tokio::time::timeout(budget, stage(dir, c, &mut archive, decode)).await;
    // apply() is synchronous. Cancellation can only leave whole windows staged.
    if let Ok(result) = result {
        result?;
    } else if archive.sheet == before.sheet {
        return Ok("cohere_second_pass_timeout");
    } else {
        diagnostics::speech(dir, "cohere_second_pass_timeout", 1, c.offset_ms, false);
    }
    if archive.sheet == before.sheet {
        return Ok("cohere_second_pass_kept");
    }
    let current = store::document(dir)?;
    if current.transcript != old || current.turns != c.turns() {
        return Ok("cohere_second_pass_conflict");
    }
    archive.commit_as(dir, before, &old, Commit::SecondPass)?;
    Ok("cohere_second_pass_applied")
}

pub(crate) async fn run(
    dir: &Path,
    c: &Captions,
    before: &Archive,
    engine: &cohere::Engine,
) -> bool {
    let status = reconcile(dir, c, before, Duration::from_secs(15), |pcm| async move {
        engine.second_pass(&pcm).await
    })
    .await
    .unwrap_or("cohere_second_pass_failed");
    diagnostics::speech(dir, status, 1, c.offset_ms, false);
    status == "cohere_second_pass_applied"
}

#[cfg(test)]
mod tests;
