use crate::teams::Entry;
use std::collections::{BTreeMap, HashSet};

fn words(text: &str) -> HashSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 1)
        .map(str::to_lowercase)
        .collect()
}

// Require evidence in the utterance. The newest visible name alone may belong to a
// different speaker when the two transcription engines have different latencies.
pub fn by_text<'a>(rows: &'a [Entry], text: &str) -> Option<&'a str> {
    if rows.is_empty() {
        return None;
    }
    let said = words(text);
    if said.len() < 2 {
        return None;
    }
    let mut scores = BTreeMap::new();
    for row in rows.iter().rev().take(6) {
        let other = words(&row.text);
        let matches = said.intersection(&other).count();
        let coverage = matches * 100 / said.len();
        if matches < 2
            || coverage < 60
            || (matches == 2 && (coverage < 100 || text.chars().count() < 10))
        {
            continue;
        }
        let score = scores.entry(row.name.as_str()).or_insert(0);
        *score = (*score).max(coverage);
    }
    let (name, score) = scores.iter().max_by_key(|(_, s)| *s)?;
    if scores.iter().any(|(n, s)| n != name && *s + 15 >= *score) {
        None
    } else {
        Some(*name)
    }
}

pub fn automatic_label(name: &str) -> bool {
    name == "Rozmówcy"
        || name
            .strip_suffix(" (?)")
            .and_then(|s| {
                s.strip_prefix("Speaker ")
                    .or_else(|| s.strip_prefix("Mówca "))
            })
            .is_some_and(|s| s.parse::<u32>().is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(name: &str, text: &str) -> Entry {
        Entry {
            name: name.into(),
            text: text.into(),
            time: "0:12".into(),
        }
    }
    #[test]
    fn aligns_remote_phrases_and_skips_overlapping_speakers() {
        let mut rows = vec![
            row("Ewa", "Włączymy deploy po lunchu"),
            row("Jan", "Czy jest plan awaryjny?"),
        ];
        assert_eq!(by_text(&rows, "Włączymy deploy po lunchu!"), Some("Ewa"));
        assert_eq!(by_text(&rows, "Czy mamy plan awaryjny?"), Some("Jan"));
        assert_eq!(by_text(&rows, "tak"), None);
        rows.push(row("Ewa", "Czy jest plan awaryjny?"));
        assert_eq!(by_text(&rows, "Czy jest plan awaryjny?"), None);
        assert_eq!(by_text(&[], "Włączymy deploy po lunchu!"), None);
    }
}
