use super::*;
use store::{TranscriptTurn, TurnSpan};

// Keep the target audio separate. Nearby text can continue a sentence across
// a pause, even when the previous decoder inserted a full stop.
fn append<'a>(
    prompt: &mut String,
    target: TurnSpan,
    neighbors: impl Iterator<Item = (TurnSpan, &'a str, &'a str)>,
) {
    let mut before = std::collections::VecDeque::new();
    let mut after = Vec::new();
    for (span, line, words) in neighbors {
        if span.source != target.source || words.trim().is_empty() || live::muted_line(line) {
            continue;
        }
        let speaker = line
            .split_once("] ")
            .and_then(|(_, s)| s.split_once(" · "))
            .map_or("", |(name, _)| name);
        if span.end <= target.start && target.start - span.end <= 20_000 {
            if before.len() == 3 {
                before.pop_front();
            }
            let skip = words.chars().count().saturating_sub(180);
            before.push_back((speaker, words.chars().skip(skip).collect::<String>()));
        } else if span.start >= target.end && span.start - target.end <= 20_000 {
            after.push((speaker, words.chars().take(180).collect::<String>()));
            if after.len() == 3 {
                break;
            }
        }
    }
    if before.is_empty() && after.is_empty() {
        return;
    }
    prompt.push_str("\nUse the surrounding transcript as sentence context. Resolve similar sounds, word boundaries and language switches by reading the phrase through its continuation, including across pauses or tentative punctuation. Transcribe the audio clip itself in the languages spoken.\n");
    prompt.push_str(&serde_json::json!({"before":before,"after":after}).to_string());
}

pub fn for_row(
    prompt: &mut String,
    row: &TranscriptTurn,
    rows: &[TranscriptTurn],
    lines: &[String],
    offset: u64,
) {
    let Some(target) = row.span else { return };
    append(
        prompt,
        target,
        rows.iter().zip(lines).filter_map(|(r, line)| {
            let span = r.span?;
            (r.turn_id != row.turn_id && span.start >= offset)
                .then(|| (span, line.as_str(), r.visible()))
        }),
    );
}

pub(super) fn for_clip(prompt: &mut String, target: &Turn, rows: &[Turn]) {
    let span = |t: &Turn| TurnSpan {
        start: t.start,
        end: t.end,
        source: t.source,
    };
    append(
        prompt,
        span(target),
        rows.iter()
            .filter(|t| t.file == target.file && t.offset == target.offset)
            .map(|t| (span(t), t.line.as_str(), t.text())),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_context_includes_the_continuation_across_a_pause() {
        let rows: Vec<_> = (0..10)
            .map(|i| {
                let mut r = TranscriptTurn::new(i, &format!("line {i}"));
                if i == 6 {
                    r.manual_edit = Some("corrected name".into());
                }
                r.span = Some(TurnSpan {
                    start: i * 2000,
                    end: i * 2000 + 1600,
                    source: usize::from(i != 7),
                });
                r
            })
            .collect();
        let mut lines: Vec<_> = rows
            .iter()
            .map(|r| format!("[00:00] Ada · {}", r.visible()))
            .collect();
        lines[2] = "[00:04] Ja (muted) · line 2".into();
        let mut prompt = String::new();
        for_row(&mut prompt, &rows[4], &rows, &lines, 4000);
        assert!(
            prompt.contains("line 3") && prompt.contains("line 5") && prompt.contains("line 8")
        );
        assert!(prompt.contains("corrected name"));
        for n in [0, 1, 2, 4, 6, 7, 9] {
            assert!(!prompt.contains(&format!("line {n}")))
        }
    }

    #[tokio::test]
    #[ignore = "Uses a personal transcription API call for the December 29 Polish commentary"]
    async fn contextual_audio_replay() {
        let dir = std::path::PathBuf::from(std::env::var_os("MINUTA_COMMENTARY").unwrap());
        let doc = store::document(&dir).unwrap();
        let index = doc.turns.iter().position(|r| r.turn_id == 46).unwrap();
        let row = &doc.turns[index];
        let mut settings:Settings=serde_json::from_value(serde_json::json!({"model":"gpt-transcribe","account":"personal","languages":["pl","en"],"context":"","keywords":[],"delay":"low"})).unwrap();
        settings.polish_context = true;
        settings
            .context
            .push_str("\nTranscribe this single utterance in the languages spoken.");
        let pcm = Archive::selected_audio(&dir, index, row, None, &mut settings.context).unwrap();
        assert!(settings.context.contains(doc.turns[index + 1].visible()));
        assert!(!settings.context.contains(row.visible()));
        let mut ms = 0;
        let text = live::replay(&settings, &pcm, &mut ms).await.unwrap();
        println!("Re-read {ms} ms: {text}");
        assert!(!text.trim().is_empty());
        assert!(!text.contains(doc.turns[index + 1].visible()));
        let mut charged = false;
        let preview = review_reading(
            dir.parent().unwrap(),
            "gpt-6.1-terra",
            &settings,
            row,
            &text,
            |_, _| {
                charged = true;
                Ok(())
            },
        )
        .await
        .unwrap();
        println!("Contextual preview: {preview}");
        assert!(charged);
        assert!(!preview.contains(doc.turns[index + 1].visible()));
    }
}
