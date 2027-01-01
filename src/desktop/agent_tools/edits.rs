//! Which captions, as somebody read them, a later correction changed. Words can
//! move between captions first, so each correction is traced back to the
//! caption that held them at the time. Positions count letters, not spaces or
//! sentence punctuation, which is what a moved sentence keeps.
use super::transcript::scan;
use crate::store::TranscriptTurn;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};
use unicode_normalization::UnicodeNormalization;

/// Captions somebody read, with the number of edits made before that.
pub(in crate::desktop) type Read = BTreeMap<u64, usize>;

pub(in crate::desktop) enum Edit {
    Corrected {
        turn_id: u64,
        /// The quoted letters and how many replaced them.
        span: Range<usize>,
        new: usize,
        /// The old letter that each new one stands for.
        origin: Vec<usize>,
        /// Old letters whose change can affect what a hint should say.
        changed: Vec<usize>,
    },
    /// Lengths of the same adjacent captions before and after.
    Moved {
        before: Vec<(u64, usize)>,
        after: Vec<(u64, usize)>,
    },
}

/// Letters in a part of a caption.
pub(super) fn size(row: &[(char, bool)]) -> usize {
    row.iter().filter(|(_, letter)| *letter).count()
}

/// The letters of each word, in their original case.
fn words(row: &[(char, bool)]) -> Vec<Vec<char>> {
    row.split(|(c, _)| c.is_whitespace())
        .map(|word| word.iter().filter(|(_, l)| *l).map(|(c, _)| *c).collect())
        .filter(|word: &Vec<_>| !word.is_empty())
        .collect()
}

fn same(a: &[char], b: &[char]) -> bool {
    let fold = |s: &[char]| -> Vec<char> { s.iter().flat_map(|c| c.to_lowercase()).collect() };
    fold(a) == fold(b)
}

/// An old item and the new one in its place. Either can be missing.
type Step = (Option<usize>, Option<usize>);

/// The fewest replaced, removed and added items that turn `old` into `new`.
fn align<T>(old: &[T], new: &[T], same: impl Fn(&T, &T) -> bool) -> Vec<Step> {
    let (n, m) = (old.len(), new.len());
    let mut cost = vec![vec![0; m + 1]; n + 1];
    for i in (0..=n).rev() {
        for j in (0..=m).rev() {
            cost[i][j] = if i == n || j == m {
                n - i + m - j
            } else {
                let swap = cost[i + 1][j + 1] + usize::from(!same(&old[i], &new[j]));
                swap.min(cost[i + 1][j] + 1).min(cost[i][j + 1] + 1)
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut steps = vec![];
    while i < n || j < m {
        let pair = i < n
            && j < m
            && cost[i][j] == cost[i + 1][j + 1] + usize::from(!same(&old[i], &new[j]));
        let (a, b) = if pair {
            (1, 1)
        } else if i < n && cost[i][j] == cost[i + 1][j] + 1 {
            (1, 0)
        } else {
            (0, 1)
        };
        steps.push(((a == 1).then_some(i), (b == 1).then_some(j)));
        (i, j) = (i + a, j + b);
    }
    steps
}

/// Where the letters of `new` come from in `old`, whose first letter is at
/// `at`, and the range of old letters that differ. Spaces separate words.
/// `near` stands in for a word that has no counterpart.
fn respell(old: &[char], new: &[char], mut at: usize, near: usize) -> (Vec<usize>, Range<usize>) {
    let mut origin: Vec<usize> = vec![];
    let mut word: Vec<Option<usize>> = vec![];
    let mut differs = usize::MAX..0;
    // An added letter belongs with the letters beside it in its word.
    let mut finish = |word: &mut Vec<Option<usize>>| {
        let first = word.iter().flatten().next().or(origin.last()).copied();
        let mut last = first.unwrap_or(near);
        for place in word.drain(..) {
            last = place.unwrap_or(last);
            origin.push(last);
        }
    };
    for (a, b) in align(old, new, |a, b| same(&[*a], &[*b])) {
        let (a, b) = (a.map(|i| old[i]), b.map(|i| new[i]));
        let from = at;
        let place = a.filter(|c| *c != ' ').map(|_| from);
        at += usize::from(place.is_some());
        if a != b {
            differs = differs.start.min(from)..differs.end.max(at);
        }
        match b {
            Some(' ') => finish(&mut word),
            Some(_) => word.push(place),
            None => {}
        }
    }
    finish(&mut word);
    (origin, differs)
}

impl Edit {
    /// How replacing the only `heard` in a caption changed it. Words that the
    /// quote only repeats stay where they are.
    pub fn corrected(
        turn_id: u64,
        before: &str,
        after: &str,
        heard: &str,
        material: bool,
    ) -> Option<Self> {
        let (head, tail) = before.split_once(heard)?;
        let (head, tail) = (head.nfd().count(), tail.nfd().count());
        let (was, now) = (scan(before), scan(after));
        let quote = was.get(head..was.len().checked_sub(tail)?)?;
        let old = words(quote);
        let new = words(now.get(head..now.len().checked_sub(tail)?)?);
        let start = size(&was[..head]);
        // Where each quoted word starts, and where the last one ends.
        let mut starts = vec![start];
        for word in &old {
            starts.push(starts[starts.len() - 1] + word.len());
        }
        let kept = |step: &Step| matches!(step, (Some(i), Some(j)) if same(&old[*i], &new[*j]));
        let mut origin = vec![];
        let mut changed = vec![];
        let (mut i, mut j) = (0, 0);
        for part in align(&old, &new, |a, b| same(a, b)).chunk_by(|a, b| kept(a) == kept(b)) {
            let (from, first) = (i, j);
            i += part.iter().filter(|step| step.0.is_some()).count();
            j += part.iter().filter(|step| step.1.is_some()).count();
            let place = starts[from]..starts[i];
            if kept(&part[0]) {
                origin.extend(place);
                // Case can carry meaning, as in MB and Mb.
                for k in (from..i).filter(|k| old[*k] != new[first + k - from]) {
                    changed.extend(starts[k]..starts[k + 1]);
                }
                continue;
            }
            let near = origin.last().copied().unwrap_or(start);
            let (a, b) = (old[from..i].join(&' '), new[first..j].join(&' '));
            let (letters, differs) = respell(&a, &b, place.start, near);
            origin.extend(letters);
            changed.extend(match i - from {
                // New words say something about the quoted words beside them.
                0 => starts[from.saturating_sub(1)]..starts[(i + 1).min(old.len())],
                // Unspaced text can join two captions in one word.
                1 if !differs.is_empty() => differs,
                // Letters that different words share prove nothing.
                _ => place,
            });
        }
        if !material {
            changed.clear();
        } else if changed.is_empty() {
            // Only spaces or punctuation differ.
            changed.extend(start..starts[old.len()]);
        }
        Some(Self::Corrected {
            turn_id,
            span: start..start + size(quote),
            new: (size(&now) + size(quote)).saturating_sub(size(&was)),
            origin,
            changed,
        })
    }

    fn turns(&self) -> Vec<u64> {
        match self {
            Self::Corrected { turn_id, .. } => vec![*turn_id],
            Self::Moved { after, .. } => after.iter().map(|(id, _)| *id).collect(),
        }
    }

    /// Where a letter was before this edit.
    fn undo(&self, (id, at): (u64, usize)) -> (u64, usize) {
        match self {
            Self::Corrected {
                turn_id,
                span,
                new,
                origin,
                ..
            } if *turn_id == id && at >= span.start => {
                if at >= span.start + new {
                    (id, at - new + span.len())
                } else {
                    let place = origin.get(at - span.start).or(origin.last());
                    (id, place.copied().unwrap_or(span.start))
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

    /// Captions that held a letter when they were read. It is at `place`
    /// after the first `seen` edits.
    fn readers(&self, mut place: (u64, usize), seen: usize, read: &Read) -> BTreeSet<u64> {
        let first = read.values().min().copied().unwrap_or(seen);
        let mut found = BTreeSet::new();
        for seen in (first..=seen).rev() {
            if read.get(&place.0) == Some(&seen) {
                found.insert(place.0);
            }
            if seen > first {
                place = self.0[seen - 1].undo(place);
            }
        }
        found
    }

    /// Captions in `read` whose words each correction from `from` on changed.
    fn changes(&self, from: usize, read: &Read) -> Vec<BTreeSet<u64>> {
        let edits = self.0.iter().enumerate().skip(from);
        edits
            .filter_map(|(seen, edit)| match edit {
                Edit::Corrected {
                    turn_id, changed, ..
                } => Some(
                    changed
                        .iter()
                        .flat_map(|at| self.readers((*turn_id, *at), seen, read))
                        .collect(),
                ),
                Edit::Moved { .. } => None,
            })
            .collect()
    }

    /// Captions in `read` whose words a correction from `from` on changed.
    pub fn corrected(&self, from: usize, read: &Read) -> BTreeSet<u64> {
        self.changes(from, read).into_iter().flatten().collect()
    }

    /// The same, without corrections that were taken back. `sent` has the
    /// wording that was read.
    pub fn outdated(
        &self,
        read: &Read,
        sent: &BTreeMap<u64, String>,
        rows: &[TranscriptTurn],
    ) -> BTreeSet<u64> {
        let changes = self.changes(0, read);
        let found: BTreeSet<_> = changes.iter().flatten().copied().collect();
        if found.is_empty() {
            return found;
        }
        let now = self.current(read, rows);
        let restored = |id: &u64| {
            let (Some(now), Some(sent)) = (now.get(id), sent.get(id)) else {
                return false;
            };
            let sent: String = sent.nfd().collect();
            now.split_whitespace().eq(sent.split_whitespace())
        };
        // A word added between two captions concerns both.
        let open = changes.iter().filter(|ids| !ids.iter().all(restored));
        open.flatten().copied().collect()
    }

    /// What the words of the edited captions say now, wherever they are.
    fn current(&self, read: &Read, rows: &[TranscriptTurn]) -> BTreeMap<u64, String> {
        let mut found = BTreeMap::<u64, String>::new();
        let edited: BTreeSet<_> = self.0.iter().flat_map(Edit::turns).collect();
        for row in rows.iter().filter(|r| edited.contains(&r.turn_id)) {
            let text = scan(row.visible());
            let readers: Vec<_> = (0..size(&text))
                .map(|at| self.readers((row.turn_id, at), self.len(), read))
                .collect();
            for id in readers.iter().flatten().collect::<BTreeSet<_>>() {
                found.entry(*id).or_default().push(' ');
            }
            // Spaces and punctuation stay with the letter before them.
            let mut letters = 0_usize;
            for (c, letter) in text {
                letters += usize::from(letter);
                for id in readers.get(letters.saturating_sub(1)).into_iter().flatten() {
                    found.entry(*id).or_default().push(c);
                }
            }
        }
        found
    }
}
