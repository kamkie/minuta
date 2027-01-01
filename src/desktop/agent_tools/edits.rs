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

/// A character, and whether it is a letter as counted here.
type Char = (char, bool);

/// The old letters that a new one stands for. A word added between two
/// captions stands for the letters on both sides.
type Origin = Option<[usize; 2]>;

const SPACE: Char = (' ', false);
/// Marks the edge of a caption's words where no space separates the next ones.
const GLUED: char = '\u{1}';

pub(in crate::desktop) struct Edit {
    /// The captions it touched, as they were.
    before: Vec<(u64, String)>,
    change: Change,
}

enum Change {
    Corrected {
        /// The quoted letters and how many replaced them.
        span: Range<usize>,
        new: usize,
        origin: Vec<Origin>,
        /// Old letters whose change can affect what a hint should say.
        changed: BTreeSet<usize>,
    },
    /// Lengths of the same adjacent captions before and after.
    Moved {
        before: Vec<usize>,
        after: Vec<usize>,
    },
}

fn size(row: &[Char]) -> usize {
    row.iter().filter(|(_, letter)| *letter).count()
}

/// The words of a quote. Punctuation on its own belongs to the word before it.
fn words(row: &[Char]) -> Vec<Vec<Char>> {
    let mut words: Vec<Vec<Char>> = vec![];
    for word in row.split(|(c, _)| c.is_whitespace()) {
        match words.last_mut() {
            _ if word.is_empty() => {}
            Some(last) if size(word) == 0 || size(last) == 0 => {
                last.push(SPACE);
                last.extend(word);
            }
            _ => words.push(word.to_vec()),
        }
    }
    words
}

fn same(a: &[Char], b: &[Char]) -> bool {
    let fold = |s: &[Char]| -> Vec<char> {
        let letters = s.iter().filter(|(_, letter)| *letter);
        letters.flat_map(|(c, _)| c.to_lowercase()).collect()
    };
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

/// Added letters stand for the nearest old ones on both sides.
fn fill(origin: &mut [Origin]) {
    let known = origin.to_vec();
    for (k, place) in origin.iter_mut().enumerate() {
        if place.is_none() {
            let left = known[..k].iter().rev().flatten().next().map(|p| p[1]);
            let right = known[k + 1..].iter().flatten().next().map(|p| p[0]);
            *place = left
                .or(right)
                .zip(right.or(left))
                .map(|(left, right)| [left, right]);
        }
    }
}

/// Where the letters of `new` come from in `old`, whose first letter is at
/// `at`, and the old letters that a difference touches.
fn respell(old: &[Char], new: &[Char], mut at: usize) -> (Vec<Origin>, BTreeSet<usize>) {
    let range = at..at + size(old);
    let (mut origin, mut word) = (vec![], vec![]);
    let mut changed = BTreeSet::new();
    for (a, b) in align(old, new, |a, b| {
        a.1 == b.1 && a.0.to_lowercase().eq(b.0.to_lowercase())
    }) {
        let (a, b) = (a.map(|i| old[i]), b.map(|i| new[i]));
        let letter = |c: Option<Char>| c.is_some_and(|c| c.1);
        if a == b {
        } else if letter(a) {
            changed.insert(at);
        } else if letter(b) || b == Some(SPACE) || a == Some(SPACE) {
            // Something new says something about the letters beside it.
            changed.extend([at.saturating_sub(1), at]);
        } else {
            // Punctuation belongs to the letter before it.
            changed.insert(at.saturating_sub(1).max(range.start));
        }
        if letter(b) {
            word.push(letter(a).then_some([at, at]));
        } else if b == Some(SPACE) {
            fill(&mut word);
            origin.append(&mut word);
        }
        at += usize::from(letter(a));
    }
    fill(&mut word);
    origin.append(&mut word);
    changed.retain(|at| range.contains(at));
    (origin, changed)
}

impl Edit {
    /// How replacing the only `heard` in a caption changed it. Words that the
    /// quote only repeats stay where they are.
    pub fn corrected(
        turn_id: u64,
        before: String,
        after: &str,
        heard: &str,
        material: bool,
    ) -> Option<Self> {
        let (head, tail) = before.split_once(heard)?;
        let (head, tail) = (head.nfd().count(), tail.nfd().count());
        let (was, now) = (scan(&before), scan(after));
        let quote = was.get(head..was.len().checked_sub(tail)?)?;
        let old = words(quote);
        let new = words(now.get(head..now.len().checked_sub(tail)?)?);
        let start = size(&was[..head]);
        let span = start..start + size(quote);
        // Where each quoted word starts, and where the last one ends.
        let mut starts = vec![start];
        for word in &old {
            starts.push(starts[starts.len() - 1] + size(word));
        }
        let kept = |step: &Step| matches!(step, (Some(i), Some(j)) if same(&old[*i], &new[*j]));
        let mut origin = vec![];
        let mut changed = BTreeSet::new();
        let (mut i, mut j) = (0, 0);
        for part in align(&old, &new, |a, b| same(a, b)).chunk_by(|a, b| kept(a) == kept(b)) {
            let (from, first) = (i, j);
            i += part.iter().filter(|step| step.0.is_some()).count();
            j += part.iter().filter(|step| step.1.is_some()).count();
            if kept(&part[0]) {
                // Case and punctuation can carry meaning too.
                for k in 0..i - from {
                    origin.extend((starts[from + k]..starts[from + k + 1]).map(|at| Some([at; 2])));
                    changed.extend(respell(&old[from + k], &new[first + k], starts[from + k]).1);
                }
                continue;
            }
            let (a, b) = (old[from..i].join(&SPACE), new[first..j].join(&SPACE));
            let (letters, differs) = respell(&a, &b, starts[from]);
            origin.extend(letters);
            match i - from {
                // New words say something about the quoted words beside them.
                0 => changed.extend([starts[from].saturating_sub(1), starts[from]]),
                // Unspaced text can join two captions in one word.
                1 => changed.extend(differs),
                // Letters that different words share prove nothing.
                _ => changed.extend(starts[from]..starts[i]),
            }
        }
        fill(&mut origin);
        changed.retain(|at| material && span.contains(at));
        if material && changed.is_empty() {
            changed.extend(span.clone());
        }
        let new = (size(&now) + size(quote)).saturating_sub(size(&was));
        Some(Self {
            before: vec![(turn_id, before)],
            change: Change::Corrected {
                span,
                new,
                origin,
                changed,
            },
        })
    }

    /// Words moved between adjacent captions, given with their old and new text.
    pub fn moved(before: Vec<(u64, String)>, after: &[(u64, String)]) -> Self {
        let sizes = |rows: &[(u64, String)]| rows.iter().map(|(_, s)| size(&scan(s))).collect();
        Self {
            change: Change::Moved {
                before: sizes(&before),
                after: sizes(after),
            },
            before,
        }
    }

    /// The reader made this edit and takes it into account.
    pub fn acknowledge(&mut self) {
        if let Change::Corrected { changed, .. } = &mut self.change {
            changed.clear();
        }
    }

    /// Where a letter was before this edit.
    fn undo(&self, (id, at): (u64, usize)) -> [(u64, usize); 2] {
        let Some(row) = self.before.iter().position(|(other, _)| *other == id) else {
            return [(id, at); 2];
        };
        match &self.change {
            Change::Corrected {
                span, new, origin, ..
            } => {
                let places = if at < span.start {
                    [at; 2]
                } else if at >= span.start + new {
                    [at - new + span.len(); 2]
                } else {
                    let place = origin.get(at - span.start).or(origin.last());
                    place.copied().flatten().unwrap_or([span.start; 2])
                };
                places.map(|at| (id, at))
            }
            Change::Moved { before, after } => {
                let mut offset = at + after[..row].iter().sum::<usize>();
                for ((other, _), len) in self.before.iter().zip(before) {
                    if offset < *len {
                        return [(*other, offset); 2];
                    }
                    offset -= len;
                }
                [(id, at); 2]
            }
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
    fn readers(&self, place: (u64, usize), seen: usize, read: &Read) -> BTreeSet<u64> {
        let first = read.values().min().copied().unwrap_or(seen);
        let mut places = vec![place];
        let mut found = BTreeSet::new();
        for seen in (first..=seen).rev() {
            let ids = places.iter().map(|(id, _)| *id);
            found.extend(ids.filter(|id| read.get(id) == Some(&seen)));
            if seen > first {
                let edit = &self.0[seen - 1];
                places = places.into_iter().flat_map(|p| edit.undo(p)).collect();
                places.sort_unstable();
                places.dedup();
            }
        }
        found
    }

    /// Captions in `read` whose words a correction from `from` on changed,
    /// with the number of edits before the first such correction.
    fn changes(&self, from: usize, read: &Read) -> BTreeMap<u64, usize> {
        let mut found = BTreeMap::new();
        for (seen, edit) in self.0.iter().enumerate().skip(from) {
            if let Change::Corrected { changed, .. } = &edit.change {
                for at in changed {
                    for id in self.readers((edit.before[0].0, *at), seen, read) {
                        found.entry(id).or_insert(seen);
                    }
                }
            }
        }
        found
    }

    /// Captions in `read` whose words a correction from `from` on changed.
    pub fn corrected(&self, from: usize, read: &Read) -> BTreeSet<u64> {
        self.changes(from, read).into_keys().collect()
    }

    /// The same, without those that read as they did at some point before the
    /// first correction of their words, because it was taken back.
    pub fn outdated(&self, read: &Read, rows: &[TranscriptTurn]) -> BTreeSet<u64> {
        let mut found = self.changes(0, read);
        found.retain(|id, first| {
            let (now, _) = self.wording(*id, self.len(), read, rows);
            !(read[id]..=*first).any(|seen| {
                let (words, places) = self.wording(*id, seen, read, rows);
                let kept =
                    |row: &&TranscriptTurn| self.text(row, seen) == self.text(row, self.len());
                words == now || places.iter().all(kept)
            })
        });
        found.into_keys().collect()
    }

    /// A caption after the first `seen` edits.
    fn text<'a>(&'a self, row: &'a TranscriptTurn, seen: usize) -> &'a str {
        let later = self.0[seen..].iter().flat_map(|edit| &edit.before);
        let mut later = later.filter(|(id, _)| *id == row.turn_id);
        later.next().map_or(row.visible(), |(_, text)| text)
    }

    /// What the words of a caption in `read` say after the first `seen` edits,
    /// and the captions that hold them.
    fn wording<'a>(
        &self,
        id: u64,
        seen: usize,
        read: &Read,
        rows: &'a [TranscriptTurn],
    ) -> (Vec<String>, Vec<&'a TranscriptTurn>) {
        let first = read.values().min().copied().unwrap_or_default();
        let edits = self.0[first..].iter().flat_map(|edit| &edit.before);
        let edited: BTreeSet<_> = edits.map(|(id, _)| *id).collect();
        let (mut words, mut places) = (String::new(), vec![]);
        for row in rows.iter().filter(|r| edited.contains(&r.turn_id)) {
            let text = scan(self.text(row, seen));
            let mine: Vec<_> = (0..size(&text))
                .map(|at| self.readers((row.turn_id, at), seen, read).contains(&id))
                .collect();
            if !mine.contains(&true) {
                continue;
            }
            places.push(row);
            words.push(' ');
            // Spaces and punctuation stay with the letter before them.
            let (mut letters, mut apart) = (0, true);
            for (c, letter) in text {
                let last = mine[usize::saturating_sub(letters, 1)];
                if letter {
                    if last != mine[letters] {
                        words.push(if apart { ' ' } else { GLUED });
                    }
                    if mine[letters] {
                        words.push(c);
                    }
                    letters += 1;
                    apart = false;
                } else {
                    apart |= c.is_whitespace();
                    if last {
                        words.push(c);
                    }
                }
            }
        }
        let words = words.split_whitespace().map(str::to_owned).collect();
        (words, places)
    }
}
