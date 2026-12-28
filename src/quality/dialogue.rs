use super::*;
use crate::{store::SpeakerPart, voices::WordLabels};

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
            && !self.estimated
            && self.start < self.end
            && !self.text().trim().is_empty()
            && self
                .layer
                .as_ref()
                .is_some_and(|r| r.manual_edit.is_none() && r.visible() == self.text())
    }
    fn attribute(&mut self, labels: WordLabels, offset: u64) -> bool {
        let text = self.text();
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
            let speaker = label(id, offset);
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
                rows.push((t.offset, t.start, t.end, t.text()));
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
        let offset = crate::voices::Timeline::resume(&retained).last_number();
        let result = crate::voices::align(files, &rows, &self.languages, progress).await?;
        let mut changed = 0;
        for (i, labels) in indices.into_iter().zip(result) {
            changed += usize::from(self.sheet.turns[i].attribute(labels, offset));
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let labels = vec![(1000, 1), (1300, 1), (1550, 1), (2320, 2), (3200, 1)];
        assert!(t.attribute(labels.clone(), 3));
        assert!(!t.attribute(labels, 3));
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
        edited.manual_edit = Some(text.into());
        assert!(edited.parts(&t.line).is_empty());
        t.layer = Some(edited);
        assert!(!t.assignable());
        t.layer = Some(row);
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
