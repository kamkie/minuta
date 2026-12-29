//! On-demand review works on a snapshot. Only an explicit apply edits the archive.
use super::*;
use crate::{App, costs, i18n::tr};

#[derive(Clone)]
pub struct Review {
    before: Sheet,
    latest: String,
    changes: Vec<(usize, Turn)>,
    pub coverage: Result<usize>,
}
impl Review {
    fn new(before: Sheet, after: Archive, coverage: Result<usize>) -> Result<Self> {
        let changes = after
            .sheet
            .turns
            .into_iter()
            .enumerate()
            .filter(|(i, t)| before.turns[*i].line != t.line)
            .collect::<Vec<_>>();
        if changes.is_empty() {
            coverage.as_ref().map_err(Clone::clone)?;
        }
        Ok(Self {
            before,
            latest: after.latest,
            changes,
            coverage,
        })
    }
    #[cfg(test)]
    pub(crate) fn fixture(mut archive: Archive) -> Self {
        let before = archive.sheet.clone();
        archive.sheet.turns[0].apply_repair("Revised".into());
        Self::new(before, archive, Ok(0)).unwrap()
    }
    pub fn changes(&self) -> impl ExactSizeIterator<Item = (&str, &str)> {
        self.changes
            .iter()
            .map(|(i, t)| (self.before.turns[*i].line.as_str(), t.line.as_str()))
    }
    pub(super) fn apply(self, archive: &mut Archive) -> Result<()> {
        if self.before != archive.sheet || self.latest != archive.latest {
            return Err(tr(
                "Transcript changed. Review again to compare the latest text.",
                "Transkrypcja zmieniła się. Sprawdź najnowszy tekst ponownie.",
            )
            .into());
        }
        for (i, t) in self.changes {
            archive.sheet.turns[i] = t;
        }
        Ok(())
    }
}

pub async fn prepare_review(
    app: &App,
    id: &str,
    settings: Settings,
    login: String,
) -> Result<Review> {
    let dir = store::folder(&app.root, id)?;
    let meeting = store::read(&dir)?;
    if meeting.private_meeting || settings.private_meeting {
        return Err(tr("Private meeting", "Spotkanie prywatne").into());
    }
    let doc = store::document(&dir)?;
    let mut archive = Archive::load(&dir, &doc.transcript, meeting.duration, &meeting.language)?;
    let before = archive.sheet.clone();
    costs::Report::load_for_update(&dir)?;
    let coverage = archive
        .transcribe_astra(
            &dir,
            &settings,
            AstraPass::Review(login),
            |_, _| {},
            |charge| {
                crate::update_bill(app, &dir, id, |report| {
                    report.astra(charge, true);
                    Ok(())
                })
            },
            &mut false,
        )
        .await;
    Review::new(before, archive, coverage)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Archive {
        let row = Turn {
            line: "[00:00] Ja · Original".into(),
            layer: Some(store::TranscriptTurn::new(1, "Original")),
            end: 1000,
            ..Default::default()
        };
        Archive {
            sheet: Sheet {
                turns: vec![row],
                ..Default::default()
            },
            latest: "audio.flac".into(),
            ..Default::default()
        }
    }
    fn change(before: &Archive) -> Review {
        let mut after = before.clone();
        after.sheet.turns[0].apply_repair("Revised".into());
        Review::new(before.sheet.clone(), after, Ok(0)).unwrap()
    }
    #[test]
    fn interrupted_review_preserves_completed_changes() {
        let mut a = sample();
        let before = a.sheet.clone();
        let error = Err("interrupted".to_owned());
        assert!(Review::new(before.clone(), a.clone(), error.clone()).is_err());
        a.sheet.turns[0].apply_repair("Revised".into());
        let partial = Review::new(before, a, error.clone()).unwrap();
        assert_eq!(partial.changes().len(), 1);
        assert_eq!(partial.coverage, error);
    }
    #[test]
    fn preview_is_read_only_until_applied_and_rejects_stale_text() {
        let mut a = sample();
        let preview = change(&a);
        assert_eq!(
            preview.changes().next(),
            Some(("[00:00] Ja · Original", "[00:00] Ja · Revised"))
        );
        assert_eq!(a.sheet.turns[0].text(), "Original");
        let mut edited = a.clone();
        edited.sheet.turns[0].manual = true;
        assert!(change(&a).apply(&mut edited).is_err());
        let mut resumed = a.clone();
        resumed.latest = "audio-2.flac".into();
        assert!(change(&a).apply(&mut resumed).is_err());
        let prior = a.clone();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let text = a.sheet.render();
        store::recover_transcript(dir, &text).unwrap();
        a.edit(Action::ApplyReview(Box::new(preview))).unwrap();
        a.commit(dir, &prior, &text).unwrap();
        let mut reopened = Archive::load(dir, &a.sheet.render(), 1000, "en").unwrap();
        assert_eq!(reopened.view()["rows"][0]["original"], "Original");
        reopened.edit(Action::Undo).unwrap();
        assert_eq!(reopened.sheet.render(), text);
    }
}
