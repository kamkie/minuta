use super::*;
use crate::{store::SpeakerPart, voices::WordLabels};
use std::collections::BTreeMap;

// The offline worker sees one continuous stream. A missing live match in
// multiple segments still refers to a single offline voice.
fn fill_labels(
    names: &mut BTreeMap<u8, String>,
    labels: &WordLabels,
    new_labels: &mut BTreeMap<u8, String>,
    offset: u64,
) {
    for &(_, id) in labels {
        if id != 0 {
            names.entry(id).or_insert_with(|| {
                let next = offset + new_labels.len() as u64;
                new_labels
                    .entry(id)
                    .or_insert_with(|| label(1, next))
                    .clone()
            });
        }
    }
}

fn label(id: u8, offset: u64) -> String {
    if id == 0 {
        "Rozmówcy".into()
    } else {
        format!(
            "{} {} (?)",
            crate::i18n::tr("Speaker", "Mówca"),
            offset + u64::from(id)
        )
    }
}

impl Turn {
    fn assignable(&self) -> bool {
        self.can_attribute()
            && self.start < self.end
            && !self.text().trim().is_empty()
            && self
                .layer
                .as_ref()
                .is_some_and(|r| r.visible() == self.text())
    }

    fn alignment_text(&self) -> &str {
        // Approximate spans can still support one label. Re-align a previously
        // split turn after a local edit, keeping the edited words verbatim.
        if self.estimated
            || self
                .layer
                .as_ref()
                .is_some_and(|r| r.manual_edit.is_some() && r.parts(&self.line).is_empty())
        {
            ""
        } else {
            self.text()
        }
    }
    fn keep_split(&self, fallback: bool) -> bool {
        fallback
            && self
                .layer
                .as_ref()
                .is_some_and(|r| !r.parts(&self.line).is_empty())
    }

    fn attribute(
        &mut self,
        labels: WordLabels,
        offset: u64,
        names: Option<&std::collections::BTreeMap<u8, String>>,
    ) -> bool {
        let text = self.text();
        let mut parts = parts_with(text, labels, |id| {
            names
                .and_then(|m| m.get(&id))
                .cloned()
                .unwrap_or_else(|| label(id, offset))
        });
        let name = if parts.len() == 1 {
            parts.pop().unwrap().speaker
        } else {
            label(0, offset)
        };
        let line = self.format_line(&name, text);
        let row = self.layer.as_mut().unwrap();
        let changed = self.line != line || row.dialogue != parts;
        row.dialogue = parts;
        self.line = line;
        changed
    }
}

pub(crate) fn speaker_parts(text: &str, labels: WordLabels, offset: u64) -> Vec<SpeakerPart> {
    parts_with(text, labels, |id| label(id, offset))
}

fn parts_with(text: &str, labels: WordLabels, name: impl Fn(u8) -> String) -> Vec<SpeakerPart> {
    let mut parts: Vec<SpeakerPart> = Vec::new();
    // Keep the exact punctuation and intervening whitespace of the saved text.
    let mut space = true;
    let mut starts = text
        .char_indices()
        .filter_map(|(i, c)| {
            let start = space && !c.is_whitespace();
            space = c.is_whitespace();
            start.then_some(i)
        })
        .skip(1);
    let mut from = 0;
    let count = labels.len();
    for (i, (start, id)) in labels.into_iter().enumerate() {
        let end = if i + 1 == count {
            text.len()
        } else {
            starts.next().unwrap()
        };
        let speaker = name(id);
        if let Some(part) = parts.last_mut().filter(|p| p.speaker == speaker) {
            part.text.push_str(&text[from..end]);
        } else {
            parts.push(SpeakerPart {
                start,
                speaker,
                text: text[from..end].to_owned(),
            });
        }
        from = end;
    }
    parts
}

impl Archive {
    pub(super) async fn split_speakers(
        &mut self,
        files: &[(u64, std::path::PathBuf)],
        latest: bool,
        progress: impl FnMut(usize, usize),
    ) -> Result<usize> {
        let mut retained = String::new();
        let mut indices = Vec::new();
        let mut rows = Vec::new();
        for (i, t) in self.sheet.turns.iter().enumerate() {
            if t.assignable() && (!latest || self.latest == t.file) {
                indices.push(i);
                rows.push((t.offset, t.start, t.end, t.alignment_text()));
            } else {
                retained.push_str(&t.line);
                retained.push('\n');
                if let Some(r) = &t.layer
                    && let Some(s) = r.dialogue_text(&t.line, "\n")
                {
                    retained.push_str(&s);
                    retained.push('\n');
                }
            }
        }
        if rows.is_empty() {
            return Ok(0);
        }
        let offset = crate::voices::Timeline::resume(&retained)
            .last_number()
            .max(
                self.voice_tracks
                    .values()
                    .map(|t| t.last_number())
                    .max()
                    .unwrap_or_default(),
            );
        let result =
            crate::voices::align(files, &rows, &self.languages, &self.voice_tracks, progress)
                .await?;
        let mut changed = 0;
        let mut new_labels = std::collections::BTreeMap::new();
        for (position, (i, labels)) in indices.into_iter().zip(result.turns).enumerate() {
            let turn = &mut self.sheet.turns[i];
            if turn.keep_split(result.fallback.contains(&position)) {
                continue;
            }
            let mut names = result
                .overrides
                .get(&position)
                .or_else(|| result.names.get(&turn.offset))
                .cloned()
                .unwrap_or_default();
            if !result.names.is_empty() {
                fill_labels(&mut names, &labels, &mut new_labels, offset);
            }
            changed += usize::from(turn.attribute(labels, offset, Some(&names)));
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmatched_cluster_keeps_its_number_across_segments() {
        let mut shared = BTreeMap::new();
        let mut first = BTreeMap::new();
        let mut second = BTreeMap::from([(1, "Ada".into())]);
        fill_labels(&mut first, &vec![(0, 2)], &mut shared, 3);
        fill_labels(
            &mut second,
            &vec![(2000, 1), (2500, 2), (3000, 0)],
            &mut shared,
            3,
        );
        assert_eq!(first[&2], second[&2]);
        assert_eq!(second[&1], "Ada");
        assert_eq!(shared.len(), 1);
    }

    #[tokio::test]
    #[ignore = "Local Polish commentary archive in MINUTA_COMMENTARY"]
    async fn commentary_speaker_replay() {
        let dir = std::path::PathBuf::from(std::env::var_os("MINUTA_COMMENTARY").unwrap());
        let doc = store::document(&dir).unwrap();
        let meeting = store::read(&dir).unwrap();
        let ms = crate::recording::duration_ms(&dir.join("audio.flac")).unwrap();
        let mut archive = Archive::load(&dir, &doc.transcript, ms, &meeting.language).unwrap();
        let before = archive.clone();
        archive
            .analyze_speakers(&dir, false, |_, _| {})
            .await
            .unwrap();
        let mut names = std::collections::BTreeMap::new();
        for (original, t) in before.sheet.turns.iter().zip(&archive.sheet.turns) {
            assert_eq!(original.text(), t.text());
            let Some(r) = t.layer.as_ref() else { continue };
            if r.turn_id == 4 {
                assert_eq!(
                    r.dialogue
                        .iter()
                        .map(|p| crate::speakers::number(&p.speaker))
                        .collect::<Vec<_>>(),
                    [Some(2), Some(3)]
                );
            }
            println!(
                "{} {} -> {} {:?}",
                r.turn_id,
                original.speaker(),
                t.speaker(),
                r.dialogue
                    .iter()
                    .map(|p| (&p.speaker, &p.text))
                    .collect::<Vec<_>>()
            );
            names.insert(r.turn_id, crate::speakers::number(t.speaker()));
        }
        assert_eq!(names[&7], Some(2));
        assert_eq!(names[&8], Some(1));
        assert_eq!(names[&30], Some(2));
        assert_eq!(names[&33], Some(5));
        assert_eq!(names[&35], Some(5));
        assert_eq!(names[&37], Some(5));
        for id in [32, 34, 36, 38] {
            assert_eq!(names[&id], Some(4));
        }
        assert_eq!(names[&50], None);
    }
    #[test]
    fn speaker_parts_drop_ambiguous_word_edits_at_turn_boundaries() {
        for (first, second, edit) in [
            ("Right. ", "yes I agree", "Right. yeah yes I agree"),
            ("tak ", "tak nie", "tak nie"),
            ("Tak. ", "Dobrze.", "Tak. Świetnie! Dobrze."),
        ] {
            let mut row = store::TranscriptTurn::new(1, &format!("{first}{second}"));
            row.dialogue = [first, second]
                .into_iter()
                .enumerate()
                .map(|(i, words)| SpeakerPart {
                    speaker: label(i as u8 + 1, 0),
                    text: words.to_owned(),
                    start: i as u64 * 1000,
                })
                .collect();
            row.manual_edit = Some(edit.into());
            row.reconcile_dialogue(&format!("[00:00] Rozmówcy · {edit}"));
            assert!(row.dialogue.is_empty());
            assert_eq!(row.visible(), edit);
        }
    }

    #[test]
    fn speaker_parts_preserve_unicode_turn_identity_and_manual_priority() {
        let text = "Czy to działa?  Tak.\tŚwietnie!";
        let mut row = store::TranscriptTurn::new(19, text);
        row.raw_text = "Czy to działa? Tak. Świetni!".into();
        let mut t = Turn {
            start: 1000,
            end: 4100,
            source: 1,
            line: format!("[00:01] Rozmówcy · {text}"),
            layer: Some(row.clone()),
            ..Default::default()
        };
        assert!(t.assignable());
        assert!(!t.keep_split(true));
        let labels = vec![(1000, 1), (1300, 1), (1550, 1), (2320, 2), (3200, 1)];
        assert!(t.attribute(labels.clone(), 3, None));
        assert!(t.keep_split(true));
        assert!(!t.keep_split(false));
        assert!(!t.attribute(labels, 3, None));
        let r = t.layer.as_ref().unwrap();
        assert_eq!(r.turn_id, row.turn_id);
        assert_eq!(r.raw_text, row.raw_text);
        assert_eq!(r.visible(), text);
        let parts = r.parts(&t.line);
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[1].text, "Tak.\t");
        assert!(parts[1].speaker.ends_with(" 5 (?)"));
        let rendered = store::dialogue(&format!("{}\r\n", t.line), std::slice::from_ref(r));
        assert_eq!(rendered.matches("\r\n").count(), 3);
        assert!(rendered.contains("[00:02] "));
        assert!(
            r.parts("[00:01] Ada · Czy to działa?  Tak.\tŚwietnie!")
                .is_empty()
        );
        let mut edited = r.clone();
        let mut protected = t.clone();
        let named = protected.layer.as_mut().unwrap();
        named.dialogue[1].speaker = "Ada".into();
        assert_eq!(named.parts(&t.line)[1].speaker, "Ada");
        assert!(!protected.assignable());
        let mut archive = Archive::default();
        archive.sheet.turns.push(protected.clone());
        assert_eq!(archive.view()["rows"][0]["unknown"], false);
        archive
            .edit(Action::Speakers {
                matches: vec![(0, "Someone".into())],
            })
            .unwrap();
        assert!(archive.sheet.turns[0] == protected);
        let corrected = text.replace("Tak", "Oczywiście");
        let changed_line = t.line.replace(text, &corrected);
        edited.manual_edit = Some(corrected.clone());
        edited.reconcile_dialogue(&changed_line);
        assert_eq!(edited.parts(&changed_line)[1].text, "Oczywiście.\t");
        assert_eq!(edited.dialogue[1].start, 2320);
        assert_eq!(edited.dialogue[1].speaker, parts[1].speaker);
        edited.manual_edit = Some("Inne zdanie.".into());
        edited.reconcile_dialogue(&t.line.replace(text, "Inne zdanie."));
        assert!(edited.dialogue.is_empty());
        edited.manual_edit = Some(text.into());
        t.layer = Some(edited);
        assert!(t.assignable());
        assert_eq!(t.alignment_text(), "");
        assert!(t.attribute(vec![(1000, 2)], 0, None));
        assert!(t.speaker().ends_with(" 2 (?)"));
        assert_eq!(t.text(), text);
        t.layer = Some(row);
        t.estimated = true;
        assert!(t.assignable());
        assert_eq!(t.alignment_text(), "");
        t.estimated = false;
        assert_eq!(t.alignment_text(), text);
        t.remote = Some("Ada".into());
        assert!(!t.assignable());
        t.remote = None;
        t.manual = true;
        assert!(!t.assignable());
        t.manual = false;
        t.source = 0;
        assert!(!t.assignable());
    }
}
