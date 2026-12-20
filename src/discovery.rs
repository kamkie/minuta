use serde_json::{Value, json};
const MAX_CANDIDATES: usize = 128;

#[derive(Clone, serde::Serialize)]
pub struct Candidate {
    pub kind: String,
    pub value: String,
    pub count: u32,
    pub confident: bool,
}

#[derive(Default)]
pub struct Discovery {
    entries: Vec<Candidate>,
}

fn valid_code(code: &str) -> bool {
    (2..=3).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_lowercase())
}

impl Discovery {
    // Only the recognizer's metadata is available before board analysis.
    pub fn provider_language(&mut self, tag: &str) {
        let code = match tag.split('-').next().unwrap_or_default() {
            "cmn" => "zh",
            "nb" => "no",
            code => code,
        };
        if valid_code(code) {
            self.record(code.to_owned());
            self.entries.sort_by_key(|c| std::cmp::Reverse(c.count));
            self.entries.truncate(MAX_CANDIDATES);
        }
    }

    fn record(&mut self, value: String) {
        let count = self
            .entries
            .iter()
            .position(|c| c.value == value)
            .map_or(1, |i| self.entries.remove(i).count.saturating_add(1));
        self.entries.insert(
            0,
            Candidate {
                kind: "language".into(),
                value,
                count,
                confident: count >= 2,
            },
        );
    }

    pub fn candidates(&self) -> Vec<Candidate> {
        self.entries.clone()
    }
}

pub fn dictionary_term(value: &str) -> bool {
    (1..=3).contains(&value.split_whitespace().count())
        && value.chars().count() <= 64
        && !value.chars().any(char::is_control)
}

#[derive(serde::Deserialize)]
struct DiscoveryItem {
    turn_id: u64,
    quote: String,
    kind: String,
    value: String,
}

// Count independent model observations once per turn, including batch replays.
pub fn merge(memory: &mut Value, turns: &[Value], data: &Value) {
    for item in data["discoveries"]
        .as_array()
        .into_iter()
        .flatten()
        .take(MAX_CANDIDATES)
    {
        let Ok(item) = serde_json::from_value::<DiscoveryItem>(item.clone()) else {
            continue;
        };
        let value = item.value.trim();
        let kind = item.kind.as_str();
        if !(match kind {
            "language" => valid_code(value),
            "term" => dictionary_term(value),
            _ => false,
        }) || item.quote.trim().is_empty()
            || item.quote.chars().count() > 600
            || !turns.iter().any(|t| {
                t["turn_id"] == item.turn_id
                    && t["text"].as_str().is_some_and(|s| s.contains(&item.quote))
            })
        {
            continue;
        }
        if !memory["discoveries"].is_array() {
            memory["discoveries"] = json!([]);
        }
        let entries = memory["discoveries"].as_array_mut().unwrap();
        if let Some(old) = entries.iter_mut().find(|e| {
            e["kind"] == kind
                && e["value"]
                    .as_str()
                    .is_some_and(|s| s.to_lowercase() == value.to_lowercase())
        }) {
            if old["turn_id"] != item.turn_id {
                old["confident"] = json!(true);
            }
        } else {
            entries.insert(
                0,
                json!({"kind":kind,"value":value,"turn_id":item.turn_id,"confident":false}),
            );
            entries.truncate(MAX_CANDIDATES);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn language_tags_come_from_recognizer_metadata() {
        let mut d = Discovery::default();
        d.provider_language("de-DE");
        d.provider_language("de");
        d.provider_language("bad tag");
        assert_eq!(d.candidates().len(), 1);
        assert!(d.candidates()[0].confident);
    }
    #[test]
    fn model_discovery_counts_distinct_quoted_turns() {
        let mut memory = json!({});
        for (id, confident) in [(1, false), (1, false), (2, true)] {
            let turns = [json!({"turn_id":id,"text":"GitLab"})];
            let data = json!({"discoveries":[{"kind":"term","turn_id":id,"quote":"GitLab","value":"GitLab"},
            {"kind":"language","turn_id":id,"quote":"not spoken","value":"de"}]});
            merge(&mut memory, &turns, &data);
            assert_eq!(memory["discoveries"].as_array().unwrap().len(), 1);
            assert_eq!(memory["discoveries"][0]["confident"], confident);
        }
    }
    #[test]
    fn correction_dictionary_terms() {
        for value in [
            "pyannote",
            "Nvidia",
            "Terra",
            "Argo CD",
            "prompt od hintów",
            "Česká spořitelna",
            "東京",
        ] {
            assert!(dictionary_term(value));
        }
        for value in ["", "a b c d", "X\nY", &"z".repeat(65)] {
            assert!(!dictionary_term(value));
        }
    }
}
