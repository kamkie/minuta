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

#[cfg(test)]
mod tests;

/// Captions somebody read, with the number of edits made before that.
pub(in crate::desktop) type Read = BTreeMap<u64, usize>;

/// A character, and whether it is a letter as counted here.
type Char = (char, bool);

/// Letters of one caption. What was added stands for the letters beside it, and
/// for whatever was removed there earlier. That can be all it stands for.
#[derive(Clone)]
struct Place {
    letters: Range<usize>,
    added: bool,
}

impl Place {
    fn at(at: usize) -> Self {
        Self {
            letters: at..at + 1,
            added: false,
        }
    }
}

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
        /// The old letters that each new one stands for.
        origin: Vec<Option<Place>>,
        /// Letters in the whole caption before.
        len: usize,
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

/// Added letters stand for the nearest old ones, or else for those outside.
fn fill(origin: &mut [Option<Place>], before: Option<usize>, after: Option<usize>) {
    let known = origin.to_vec();
    for (k, place) in origin.iter_mut().enumerate() {
        if place.is_none() {
            let left = known[..k].iter().rev().flatten().next();
            let right = known[k + 1..].iter().flatten().next();
            let left = left.map(|p| p.letters.end - 1).or(before);
            let right = right.map(|p| p.letters.start).or(after);
            *place = left.or(right).zip(right.or(left)).map(|(a, b)| Place {
                letters: a..b + 1,
                added: true,
            });
        }
    }
}

/// Where the letters of `new` come from in `old`, whose first letter is at
/// `at`, and the old letters that a difference touches.
fn respell(old: &[Char], new: &[Char], mut at: usize) -> (Vec<Option<Place>>, BTreeSet<usize>) {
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
            word.push(letter(a).then(|| Place::at(at)));
        } else if b == Some(SPACE) {
            fill(&mut word, None, None);
            origin.append(&mut word);
        }
        at += usize::from(letter(a));
    }
    fill(&mut word, None, None);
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
        let (start, len) = (size(&was[..head]), size(&was));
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
                    origin.extend(
                        (starts[from + k]..starts[from + k + 1]).map(|at| Some(Place::at(at))),
                    );
                    changed.extend(respell(&old[from + k], &new[first + k], starts[from + k]).1);
                }
                continue;
            }
            let (a, b) = (old[from..i].join(&SPACE), new[first..j].join(&SPACE));
            if material && j - first > i - from && !same(&a, &b) {
                // Any of the new words can be the added one. It says something
                // about both sides, like a "not" between two captions.
                let place = Place {
                    letters: starts[from].saturating_sub(1)..(starts[i] + 1).min(len),
                    added: true,
                };
                changed.extend(place.letters.clone());
                origin.resize(origin.len() + size(&b), Some(place));
            } else if !material || i - from < 2 || same(&a, &b) {
                let (letters, differs) = respell(&a, &b, starts[from]);
                origin.extend(letters);
                changed.extend(differs);
            } else if i - from == j - first {
                for k in 0..i - from {
                    let (letters, differs) =
                        respell(&old[from + k], &new[first + k], starts[from + k]);
                    origin.extend(letters);
                    changed.extend(differs);
                }
            } else {
                // Nobody knows which of these words replaced which.
                let place = Place {
                    letters: starts[from]..starts[i],
                    added: false,
                };
                changed.extend(place.letters.clone());
                origin.resize(origin.len() + size(&b), Some(place));
            }
        }
        let after = (span.end < len).then_some(span.end);
        fill(&mut origin, start.checked_sub(1), after);
        if !material {
            changed.clear();
        } else if changed.is_empty() {
            changed.extend(span.clone());
        }
        let new = (size(&now) + size(quote)).saturating_sub(len);
        Some(Self {
            before: vec![(turn_id, before)],
            change: Change::Corrected {
                span,
                new,
                origin,
                len,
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

    /// Where these letters of a caption were before this edit.
    fn undo(&self, id: u64, place: Place, out: &mut Vec<(u64, Place)>) {
        let Some(row) = self.before.iter().position(|(other, _)| *other == id) else {
            out.push((id, place));
            return;
        };
        let Place { letters, added } = place;
        match &self.change {
            Change::Corrected {
                span,
                new,
                origin,
                len,
                ..
            } => {
                let back = |at: usize| {
                    if at < span.start {
                        Place::at(at)
                    } else if at >= span.start + new {
                        Place::at(at - new + span.len())
                    } else {
                        let place = origin.get(at - span.start).or(origin.last());
                        let place = place.cloned().flatten();
                        place.unwrap_or_else(|| Place::at(span.start))
                    }
                };
                let (mut start, mut end, mut added) = (*len, 0, added);
                if !letters.is_empty() {
                    let (first, last) = (back(letters.start), back(letters.end - 1));
                    (start, end) = (first.letters.start, last.letters.end);
                    added |= first.added || last.added;
                }
                if added {
                    // Include what was removed up to the next remaining letters.
                    let left = letters
                        .start
                        .checked_sub(1)
                        .map_or(0, |at| back(at).letters.end);
                    let last = letters.end == len + new - span.len();
                    let right = if last {
                        *len
                    } else {
                        back(letters.end).letters.start
                    };
                    (start, end) = (start.min(left).min(right), end.max(right).max(left));
                }
                let letters = start..end;
                out.push((id, Place { letters, added }));
            }
            Change::Moved { before, after } => {
                let base = after[..row].iter().sum::<usize>();
                let (start, end) = (base + letters.start, base + letters.end);
                let mut base = 0;
                for ((id, _), len) in self.before.iter().zip(before) {
                    let (from, to) = (start.max(base), end.min(base + len));
                    if from < to || added && from == to {
                        let letters = from - base..to - base;
                        out.push((*id, Place { letters, added }));
                    }
                    base += len;
                }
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

    /// Captions that held a letter when they were read. It is letter `at` of
    /// caption `id` after the first `seen` edits.
    fn readers(&self, (id, at): (u64, usize), seen: usize, read: &Read) -> BTreeSet<u64> {
        let first = read.values().min().copied().unwrap_or(seen);
        let (mut places, mut earlier) = (vec![(id, Place::at(at))], vec![]);
        let mut found = BTreeSet::new();
        for seen in (first..=seen).rev() {
            let held = places.iter().filter(|(_, p)| !p.letters.is_empty());
            let ids = held.map(|(id, _)| *id);
            found.extend(ids.filter(|id| read.get(id) == Some(&seen)));
            if seen > first {
                for (id, place) in places.drain(..) {
                    self.0[seen - 1].undo(id, place, &mut earlier);
                }
                // Words that move back and forth must not add up.
                earlier.sort_unstable_by_key(|(id, p)| (*id, p.letters.start));
                earlier.dedup_by(|(b, next), (a, place)| {
                    let joined = a == b && next.letters.start <= place.letters.end;
                    if joined {
                        place.letters.end = place.letters.end.max(next.letters.end);
                        place.added |= next.added;
                    }
                    joined
                });
                std::mem::swap(&mut places, &mut earlier);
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
            let (now, held) = self.wording(*id, self.len(), read, rows);
            !(read[id]..=*first).any(|seen| {
                let (words, letters) = self.wording(*id, seen, read, rows);
                // An added word can move to a caption next to these.
                let places = letters.iter().map(|(id, _)| *id).collect();
                let group = self.group(places, read[id]);
                let mut group = rows.iter().filter(|r| group.contains(&r.turn_id));
                // Later corrections must still find the words that are back.
                words == now
                    || letters.is_subset(&held)
                        && group.all(|r| self.text(r, seen) == self.text(r, self.len()))
            })
        });
        found.into_keys().collect()
    }

    /// These captions and all that shared words with them after the first
    /// `seen` edits.
    fn group(&self, mut ids: BTreeSet<u64>, seen: usize) -> BTreeSet<u64> {
        loop {
            let known = ids.len();
            for edit in &self.0[seen..] {
                if edit.before.iter().any(|(id, _)| ids.contains(id)) {
                    ids.extend(edit.before.iter().map(|(id, _)| *id));
                }
            }
            if ids.len() == known {
                return ids;
            }
        }
    }

    /// A caption after the first `seen` edits.
    fn text<'a>(&'a self, row: &'a TranscriptTurn, seen: usize) -> &'a str {
        let later = self.0[seen..].iter().flat_map(|edit| &edit.before);
        let mut later = later.filter(|(id, _)| *id == row.turn_id);
        later.next().map_or(row.visible(), |(_, text)| text)
    }

    /// What the words of a caption in `read` say after the first `seen` edits,
    /// and which letters of which captions that is.
    fn wording(
        &self,
        id: u64,
        seen: usize,
        read: &Read,
        rows: &[TranscriptTurn],
    ) -> (Vec<String>, BTreeSet<(u64, usize)>) {
        let first = read.values().min().copied().unwrap_or_default();
        let edits = self.0[first..].iter().flat_map(|edit| &edit.before);
        let edited: BTreeSet<_> = edits.map(|(id, _)| *id).collect();
        let (mut words, mut places) = (String::new(), BTreeSet::new());
        for row in rows.iter().filter(|r| edited.contains(&r.turn_id)) {
            let text = scan(self.text(row, seen));
            let mine: Vec<_> = (0..size(&text))
                .map(|at| self.readers((row.turn_id, at), seen, read).contains(&id))
                .collect();
            if !mine.contains(&true) {
                continue;
            }
            let held = mine.iter().enumerate().filter(|(_, mine)| **mine);
            places.extend(held.map(|(at, _)| (row.turn_id, at)));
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
