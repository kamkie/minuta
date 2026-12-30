use super::*;
use crate::{
    speakers,
    store::{SpeakerPart, validate_speaker},
};

// Keep numbers internally. A changed Teams match or an explicit assignment can
// then relabel old parts without editing their text or losing the original ID.
#[derive(Default)]
pub(super) struct Identities {
    manual: BTreeMap<u64, String>,
    known: BTreeMap<u64, String>,
    parts: BTreeMap<(u64, usize), (u64, String)>,
}

impl Captions {
    pub fn voice_track(&self) -> Option<crate::voices::VoiceTrack> {
        // Even a meeting without named or split turns needs its live numbering
        // when the second pass assigns its own cluster IDs.
        crate::voices::VoiceTrack::capture(&self.voices, &self.identities.known)
    }

    pub(crate) fn can_revise_voice(&self, start: u64) -> bool {
        // A voice binding names the voice wherever it occurs. Only direct
        // evidence or edits on this particular turn pin its attribution.
        if self.corrections.contains_key(&start) {
            return false;
        }
        self.turns.get(&(start, 1)).is_none_or(|row| {
            row.manual_edit.is_none()
                && row.attribution.is_none()
                && row.dialogue.iter().enumerate().all(|(i, part)| {
                    speakers::automatic_label(&part.speaker)
                        && !self.identities.parts.contains_key(&(row.turn_id, i))
                })
        })
    }

    pub(crate) fn apply_split(
        &mut self,
        dir: &std::path::Path,
        start: u64,
        end: u64,
        id: u64,
        text: &str,
        parts: Vec<SpeakerPart>,
    ) -> bool {
        if parts.len() < 2
            || self.corrections.contains_key(&start)
            || self.assigned.is_some()
            || self.spans.get(&(start, 1)).map(|s| s.0) != Some(end)
        {
            return false;
        }
        let Some(row) = self.turns.get_mut(&(start, 1)) else {
            return false;
        };
        if row.turn_id != id
            || row.visible() != text
            || row.manual_edit.is_some()
            || row.resegment.is_some()
            || row.attribution.is_some()
            || !row.dialogue.is_empty()
        {
            return false;
        }
        row.dialogue = parts;
        self.learn_parts();
        self.voices.revision += 1;
        self.checkpoint(dir);
        true
    }

    pub(super) fn split(&self, ms: u64) -> bool {
        self.turns
            .get(&(ms, 1))
            .is_some_and(|r| !r.dialogue.is_empty())
    }

    pub(super) fn learn_parts(&mut self) -> bool {
        let mut changed = false;
        if self.panel.is_empty() {
            return false;
        }
        // Only compare recent text with the visible Teams panel. Never use the
        // whole mixed turn's best text match as evidence for one of its voices.
        for (&(ms, source), row) in self
            .turns
            .range((self.panel_ms.saturating_sub(60_000), 0)..)
        {
            if source != 1 || self.corrections.contains_key(&ms) {
                continue;
            }
            for (i, p) in row.dialogue.iter().enumerate() {
                if let Some(number) = speakers::number(&p.speaker)
                    && let Some(name) = self.teams_draft(&p.text)
                    && validate_speaker(name).is_ok()
                    && !speakers::automatic_label(name)
                {
                    let evidence = (number, name.to_owned());
                    let key = (row.turn_id, i);
                    if self.identities.parts.get(&key) != Some(&evidence) {
                        self.identities.parts.insert(key, evidence);
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    pub(super) fn refresh_identities(&mut self) {
        // A short Teams match can identify its own line without being strong
        // enough to rename a voice everywhere. Count distinct excerpts once.
        let mut votes = BTreeMap::<(u64, &str), BTreeSet<&str>>::new();
        let local: BTreeSet<_> = self
            .matches
            .iter()
            .filter(|&(&(_, src), _)| src == 0)
            .map(|(_, n)| n.as_str())
            .collect();
        for (&(ms, src), name) in &self.matches {
            if src == 1
                && !self.corrections.contains_key(&ms)
                && !local.contains(name.as_str())
                && validate_speaker(name).is_ok()
                && !speakers::automatic_label(name)
                && let Some(id) = self.turn_voice_number(ms)
                && let Some(row) = self.turns.get(&(ms, src))
            {
                votes
                    .entry((id, name))
                    .or_default()
                    .insert(row.raw_text.trim());
            }
        }
        for (&(ms, source), row) in &self.turns {
            if source != 1 || self.corrections.contains_key(&ms) {
                continue;
            }
            for (i, part) in row.dialogue.iter().enumerate() {
                if let Some((id, name)) = self.identities.parts.get(&(row.turn_id, i))
                    && speakers::number(&part.speaker) == Some(*id)
                    && !local.contains(name.as_str())
                {
                    votes
                        .entry((*id, name))
                        .or_default()
                        .insert(part.text.trim());
                }
            }
        }
        let mut names = self.identities.manual.clone();
        let mut by_number = BTreeMap::<u64, usize>::new();
        let mut by_name = BTreeMap::<&str, usize>::new();
        for (&(id, name), examples) in &votes {
            *by_number.entry(id).or_default() += examples.len();
            *by_name.entry(name).or_default() += examples.len();
        }
        for (&(id, name), examples) in &votes {
            let n = examples.len();
            if (n >= 2
                || examples
                    .iter()
                    .any(|s| s.split_whitespace().collect::<BTreeSet<_>>().len() >= 6))
                && n * 4 >= by_number[&id] * 3
                && n * 4 >= by_name[name] * 3
                && !names.values().any(|n| n == name)
            {
                names.entry(id).or_insert_with(|| name.into());
            }
        }
        if self.identities.known != names {
            self.identities.known = names;
            self.voices.revision += 1;
        }
    }

    pub(super) fn resolve_part(&self, turn: u64, index: usize, part: &mut SpeakerPart) {
        let Some(id) = speakers::number(&part.speaker) else {
            return;
        };
        let evidence = self
            .identities
            .parts
            .get(&(turn, index))
            .filter(|(voice, name)| {
                *voice == id
                    && !self
                        .matches
                        .iter()
                        .any(|(&(_, src), n)| src == 0 && n == name)
            })
            .map(|(_, name)| name);
        if let Some(name) = self
            .identities
            .manual
            .get(&id)
            .or(evidence)
            .or_else(|| self.identities.known.get(&id))
        {
            part.speaker.clone_from(name);
        }
    }

    pub(super) fn manual_voice(&self, label: &str) -> Option<&str> {
        self.identities
            .manual
            .get(&speakers::number(label)?)
            .map(String::as_str)
    }

    pub(super) fn known_voice(&self, label: &str) -> Option<&str> {
        self.identities
            .known
            .get(&speakers::number(label)?)
            .map(String::as_str)
    }

    // Both name resolution and Teams evidence follow the corrected voice.
    fn turn_voice_number(&self, ms: u64) -> Option<u64> {
        if let Some(edit) = self
            .turns
            .get(&(ms, 1))
            .and_then(|r| r.attribution.as_ref())
        {
            return speakers::number(&edit.speaker);
        }
        let &(end, _) = self.spans.get(&(ms, 1))?;
        self.voices.number(ms, end)
    }

    pub(super) fn manual_turn_voice(&self, ms: u64) -> Option<&String> {
        self.identities.manual.get(&self.turn_voice_number(ms)?)
    }

    pub(super) fn bound_name(&self, ms: u64) -> Option<&String> {
        self.identities.known.get(&self.turn_voice_number(ms)?)
    }

    pub fn voice_choices(&self) -> Vec<(u64, Option<&String>)> {
        if self.assigned.is_some() {
            return vec![];
        }
        self.voices
            .numbers()
            .map(|n| (n, self.identities.known.get(&n)))
            .collect()
    }

    pub fn name_voice(&mut self, dir: &std::path::Path, number: u64, name: &str) -> Result<()> {
        validate_speaker(name)?;
        if self.assigned.is_some()
            || !self.voices.numbers().any(|n| n == number)
            || speakers::number(name).is_some()
        {
            return Err(crate::i18n::tr(
                "Choose a voice and enter a name.",
                "Wybierz głos i podaj imię.",
            )
            .into());
        }
        if name == "Rozmówcy" {
            self.identities.manual.remove(&number);
        } else {
            self.identities.manual.insert(number, name.into());
        }
        self.revision += 1;
        self.checkpoint(dir);
        self.flush(dir)
    }
}
