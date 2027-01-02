//! Random corrections and moves. Examples alone kept missing combinations.
use super::*;

const SEQUENCES: u64 = 2_000;
const WORDS: [&str; 20] = [
    "we",
    "pay",
    "20",
    "1200",
    "dollars",
    "twenty-five",
    "GPT-4",
    "ship",
    "Friday",
    "for",
    "four",
    "a",
    "part",
    "apart",
    "will",
    "can",
    "do",
    "not",
    "now",
    "well",
];

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n
    }

    fn word(&mut self) -> String {
        WORDS[self.below(WORDS.len())].into()
    }

    /// A quote from a caption and a replacement for it.
    fn correction(&mut self, text: &str) -> (String, String) {
        let words: Vec<_> = text.split(' ').map(str::to_owned).collect();
        let from = self.below(words.len());
        let to = (from + 1 + self.below(3)).min(words.len());
        let mut new = words[from..to].to_vec();
        let at = self.below(new.len());
        match self.below(7) {
            0 if new.len() > 1 => drop(new.remove(at)),
            1 => new.insert(at, self.word()),
            2 => new.push(self.word()),
            3 => {
                let (a, b) = (self.below(new[at].len()), self.below(new[at].len()));
                new[at].replace_range(a.min(b)..a.max(b), "");
            }
            4 => new = vec![self.word()],
            5 => {
                // One word becomes several, whatever letters they share.
                let several = (0..2 + self.below(2)).map(|_| self.word());
                let several: Vec<_> = several.collect();
                new.splice(at..=at, several);
            }
            _ => new[at] = self.word(),
        }
        (words[from..to].join(" "), new.join(" "))
    }
}

fn texts(rows: &[TranscriptTurn]) -> Vec<(u64, String)> {
    let text = |r: &TranscriptTurn| (r.turn_id, r.visible().to_owned());
    rows.iter().map(text).collect()
}

fn plain(words: &[String]) -> String {
    words.concat().replace(GLUED, "")
}

#[test]
fn random_edits_never_hide_a_change() {
    let read: Read = (1..=3).map(|id| (id, 0)).collect();
    let (mut corrections, mut restored) = (0, 0);
    for seed in 1..=SEQUENCES {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut rows: Vec<_> = (0..3)
            .map(|_| {
                let words: Vec<_> = (0..1 + random.below(3)).map(|_| random.word()).collect();
                words.join(" ")
            })
            .collect();
        // One caption can end inside a word.
        if random.below(3) == 0 {
            rows[0].push_str(" twenty-");
            rows[1].insert_str(0, "five ");
        }
        let mut rows: Vec<_> = (1..)
            .zip(&rows)
            .map(|(id, s)| TranscriptTurn::new(id, s))
            .collect();
        let mut edits = Edits::default();
        let mut log = vec![format!("{:?}", texts(&rows))];
        let mut back: Vec<(usize, String, String)> = vec![];
        for _ in 0..3 + random.below(8) {
            let action = random.below(10);
            let before = texts(&rows);
            if action < 3 {
                // An emptied caption stays out of later moves.
                let full: Vec<_> = (0..3).filter(|i| !before[*i].1.is_empty()).collect();
                if full.len() < 2 {
                    continue;
                }
                let first = random.below(full.len() - 1);
                let (a, b) = (full[first], full[first + 1]);
                let space = if before[a].1.ends_with('-') { "" } else { " " };
                let joined = format!("{}{space}{}", before[a].1, before[b].1);
                let words: Vec<_> = joined.split(' ').collect();
                let (left, right) = words.split_at(1 + random.below(words.len()));
                rows[a] = TranscriptTurn::new(before[a].0, &left.join(" "));
                rows[b] = TranscriptTurn::new(before[b].0, &right.join(" "));
                let pair = |rows: &[(u64, String)]| vec![rows[a].clone(), rows[b].clone()];
                let after = pair(&texts(&rows));
                edits.extend(vec![Edit::moved(pair(&before), &after)]);
                log.push(format!("move {after:?}"));
            } else {
                let (i, heard, likely) = match back.pop() {
                    Some((i, old, new)) if action < 7 => (i, new, old),
                    _ => {
                        let i = random.below(3);
                        if before[i].1.is_empty() {
                            continue;
                        }
                        let (heard, likely) = random.correction(&before[i].1);
                        (i, heard, likely)
                    }
                };
                let (id, text) = before[i].clone();
                if heard.is_empty() || likely.is_empty() || heard == likely {
                    continue;
                }
                let mut parts = text.split(&heard);
                let (Some(left), Some(right), None) = (parts.next(), parts.next(), parts.next())
                else {
                    continue;
                };
                if left.ends_with(char::is_alphanumeric) || right.starts_with(char::is_alphanumeric)
                {
                    continue;
                }
                let after = format!("{left}{likely}{right}");
                let edit = Edit::corrected(id, text.clone(), &after, &heard, true);
                edits.extend(vec![edit.unwrap()]);
                rows[i] = TranscriptTurn::new(id, &after);
                log.push(format!("{id}: {heard} -> {likely}"));
                back.push((i, heard, likely));
                corrections += 1;
            }
            let now = edits.len();
            // A caption that a correction affects must read differently after it.
            // Otherwise it would count as restored at once.
            for id in edits.corrected(now - 1, &read) {
                let (old, _) = edits.wording(id, now - 1, &read, &rows);
                let (new, _) = edits.wording(id, now, &read, &rows);
                assert_ne!(old, new, "caption {id} hides a change: {log:#?}");
            }
            let changes = edits.changes(0, &read);
            let outdated = edits.outdated(&read, &rows);
            for id in 1..=3 {
                let (words, letters) = edits.wording(id, now, &read, &rows);
                if action < 3 {
                    // Moving words neither hides nor restores any.
                    let (old, _) = edits.wording(id, now - 1, &read, &rows);
                    assert_eq!(plain(&words), plain(&old), "caption {id} moved: {log:#?}");
                }
                if !changes.contains_key(&id) {
                    let (old, _) = edits.wording(id, 0, &read, &rows);
                    assert_eq!(
                        plain(&words),
                        plain(&old),
                        "caption {id} unmarked: {log:#?}"
                    );
                } else if !outdated.contains(&id) {
                    restored += 1;
                    assert!(!letters.is_empty(), "caption {id} lost: {log:#?}");
                }
            }
        }
    }
    assert!(corrections > SEQUENCES && restored > SEQUENCES / 10);
}
