//! Which captions, as somebody read them, a later correction changed. Words can
//! move between captions first, so each correction is traced back to the
//! caption that held them at the time. Positions count letters, not spaces or
//! sentence punctuation, which is what a moved sentence keeps.
use std::collections::{BTreeMap, BTreeSet};

/// Captions somebody read, with the number of edits made before that.
pub(in crate::desktop) type Read = BTreeMap<u64, usize>;

pub(in crate::desktop) enum Edit {
    Corrected {
        turn_id: u64,
        start: usize,
        old: usize,
        new: usize,
        /// The correction can change what a hint should say.
        material: bool,
    },
    /// Lengths of the same adjacent captions before and after.
    Moved {
        before: Vec<(u64, usize)>,
        after: Vec<(u64, usize)>,
    },
}

impl Edit {
    /// Where a letter was before this edit.
    fn undo(&self, (id, at): (u64, usize)) -> (u64, usize) {
        match self {
            Self::Corrected {
                turn_id,
                start,
                old,
                new,
                ..
            } if *turn_id == id && at >= *start => {
                if at >= start + new {
                    (id, at - new + old)
                } else {
                    (id, start + (at - start).min(old.saturating_sub(1)))
                }
            }
            Self::Moved { before, after } => {
                let Some(row) = after.iter().position(|(other, _)| *other == id) else {
                    return (id, at);
                };
                let mut offset = at + after[..row].iter().map(|(_, len)| len).sum::<usize>();
                for (other, len) in before {
                    if offset < *len {
                        return (*other, offset);
                    }
                    offset -= len;
                }
                (id, at)
            }
            Self::Corrected { .. } => (id, at),
        }
    }
}

#[derive(Default)]
pub(in crate::desktop) struct Edits(Vec<Edit>);

impl Edits {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn extend(&mut self, edits: Vec<Edit>) {
        self.0.extend(edits);
    }

    /// Captions in `read` whose words a material correction changed since.
    /// Only corrections from position `from` on are considered.
    pub fn corrected(&self, from: usize, read: &Read) -> BTreeSet<u64> {
        let mut found = BTreeSet::new();
        let Some(&first) = read.values().min() else {
            return found;
        };
        for (last, edit) in self.0.iter().enumerate().skip(from.max(first)) {
            let Edit::Corrected {
                turn_id,
                start,
                old,
                material: true,
                ..
            } = edit
            else {
                continue;
            };
            for letter in *start..start + old {
                let mut place = (*turn_id, letter);
                for seen in (first..=last).rev() {
                    if read.get(&place.0) == Some(&seen) {
                        found.insert(place.0);
                    }
                    if seen > first {
                        place = self.0[seen - 1].undo(place);
                    }
                }
            }
        }
        found
    }
}
