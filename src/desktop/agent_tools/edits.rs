//! Which captions, as somebody read them, a later correction changed. Words can
//! move between captions first, so each correction is traced back to the
//! caption that held them at the time. Positions count letters, not spaces or
//! sentence punctuation, which is what a moved sentence keeps.
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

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
    /// What one correction did to the words of a caption, given as letters.
    /// Words it only quotes stay where they are. `heard` is the quoted span.
    /// The last change comes first, so the others keep their positions.
    pub fn corrected(
        turn_id: u64,
        before: &[String],
        after: &[String],
        heard: &Range<usize>,
        material: bool,
    ) -> Vec<Self> {
        let length = |words: &[String]| words.iter().map(String::len).sum::<usize>();
        let spans = if before.len() == after.len() {
            let changed = (0..before.len()).rev().filter(|&i| before[i] != after[i]);
            changed.map(|i| (i..i + 1, i..i + 1)).collect()
        } else {
            let same = |(a, b): &(&String, &String)| a == b;
            let first = before.iter().zip(after).take_while(same).count();
            let rest = before[first..]
                .iter()
                .rev()
                .zip(after[first..].iter().rev());
            let last = before.len() - rest.take_while(same).count();
            let (mut from, mut to) = (first, last);
            if from == to {
                // New words say something about the quoted words next to them.
                let at = length(&before[..from]);
                from -= usize::from(at > heard.start);
                to += usize::from(at < heard.end);
            }
            vec![(from..to, from..after.len() + to - before.len())]
        };
        let edit = |(old, new): (Range<usize>, Range<usize>)| {
            let mut start = length(&before[..old.start]);
            let (a, b) = (before[old.clone()].concat(), after[new].concat());
            let (mut a, mut b) = (a.as_str(), b.as_str());
            // Unspaced text can join two captions in one word. Letters shared
            // by several different words prove nothing about the meaning.
            if !material || old.len() == 1 {
                while let (Some(x), Some(y)) = (a.chars().next(), b.chars().next())
                    && x == y
                    && a.len() > x.len_utf8()
                {
                    start += x.len_utf8();
                    (a, b) = (&a[x.len_utf8()..], &b[x.len_utf8()..]);
                }
                while let (Some(x), Some(y)) = (a.chars().next_back(), b.chars().next_back())
                    && x == y
                    && a.len() > x.len_utf8()
                {
                    (a, b) = (&a[..a.len() - x.len_utf8()], &b[..b.len() - x.len_utf8()]);
                }
            }
            Self::Corrected {
                turn_id,
                start,
                old: a.len(),
                new: b.len(),
                material,
            }
        };
        spans.into_iter().map(edit).collect()
    }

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
