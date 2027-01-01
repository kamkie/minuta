//! A citation can scroll to one caption but quote audio from another.
//! Times belong to the physical contributors, including hidden ones.
use super::{Citations, TranscriptTurn, Value, agent_tools};
use crate::desktop::meeting::caption_ms;
use serde_json::json;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::desktop) struct Interval {
    start: u64,
    end: Option<u64>,
    approximate: bool,
}

impl Interval {
    pub fn label(self) -> String {
        let time = crate::store::meeting_time(self.start, self.end);
        if self.approximate {
            format!("≈{time}")
        } else {
            time
        }
    }

    pub fn through(self, other: Self) -> Self {
        Self {
            start: self.start.min(other.start),
            end: self.end.zip(other.end).map(|(a, b)| a.max(b)),
            approximate: self.approximate || other.approximate,
        }
    }
}

// A timestamp slot needs both Markdown list syntax (or a bare prefix)
// and a separate statement. Otherwise the quote can be the fact itself.
fn following_statement<'a>(before: &str, after: &'a str) -> Option<&'a str> {
    let before = before.rsplit('\n').next().unwrap_or_default().trim();
    let prefix = before.trim_end_matches(['*', '_']).trim_end();
    let after = after
        .lines()
        .next()
        .unwrap_or_default()
        .trim_start_matches(['*', '_']);
    let statement = after.trim_start().strip_prefix(['·', '—', '–', '-'])?;
    if !after.starts_with(char::is_whitespace)
        || !statement.starts_with(char::is_whitespace)
        || !statement.chars().any(char::is_alphanumeric)
        || prefix.starts_with('#')
    {
        return None;
    }
    let ordered = prefix
        .strip_suffix(['.', ')'])
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    (matches!(prefix, "" | "-" | "+") || ordered || prefix.ends_with('·')).then_some(statement)
}

// A dash or dot may introduce a continuation rather than a restatement.
// In particular, "5" in "15" is not a second copy of the lower bound.
fn repeats(statement: &str, quote: &str) -> bool {
    let (Some(first), Some(last)) = (quote.chars().next(), quote.chars().next_back()) else {
        return false;
    };
    statement.match_indices(quote).any(|(start, _)| {
        !agent_tools::joins_excerpt(first, statement[..start].chars().rev())
            && !agent_tools::joins_excerpt(last, statement[start + quote.len()..].chars())
    })
}

// Look only within the literal text since the previous marker. A comma or
// nonbreaking space between digits is part of the amount.
fn attached_prefix_len(before: &str, quote: &str) -> usize {
    let mut right = quote.chars().next();
    for (i, c) in before.char_indices().rev() {
        if (c.is_whitespace() || ",;:!?。！？、，".contains(c))
            && !right.is_some_and(|r| {
                r.is_numeric()
                    && agent_tools::joins_excerpt(r, before[..i + c.len_utf8()].chars().rev())
            })
        {
            return before.len() - i - c.len_utf8();
        }
        right = Some(c);
    }
    before.len()
}

// A protected source can start partway through any reading. Follow its
// longest contiguous run of words across reflow and nested wikilinks.
fn protected_prefix(body: &str, reading: &str) -> (usize, bool) {
    let words = reading.split_whitespace().collect::<Vec<_>>();
    let mut matched = (0, false);
    for start in 0..words.len() {
        let mut rest = body;
        let mut link = false;
        for (i, word) in words.iter().enumerate().skip(start) {
            rest = rest.trim_start();
            if let Some(inner) = rest.strip_prefix("[[") {
                link = true;
                rest = inner.trim_start();
            }
            let Some(tail) = rest.strip_prefix(*word) else {
                break;
            };
            if !tail.is_empty() && !tail.starts_with(char::is_whitespace) && !tail.starts_with("]]")
            {
                break;
            }
            rest = tail;
            if link {
                if let Some(tail) = rest.trim_start().strip_prefix("]]") {
                    rest = tail;
                    link = false;
                } else {
                    continue;
                }
            }
            matched = matched.max((body.len() - rest.len(), i + 1 == words.len()));
        }
    }
    matched
}

// A wikilink may be part of the private wording, even if its label changed.
// A subsequent turn marker starts independent evidence.
fn private_fragment(body: &str) -> &str {
    let layer = [crate::store::NOTE_MARKER, crate::store::DETAIL_MARKER]
        .iter()
        .filter_map(|marker| body.find(marker))
        .min()
        .unwrap_or(body.len());
    let end = body[..layer]
        .match_indices("[[t")
        .find(|(i, _)| {
            body[i + 3..]
                .trim_start_matches([' ', '\t'])
                .starts_with(|c: char| c.is_ascii_digit() || c == ':')
        })
        .map_or(layer, |(i, _)| i);
    &body[..end]
}

fn private_closer(body: &str) -> Option<usize> {
    let mut depth = 0;
    let mut rest = body;
    let mut ticks = 0;
    while let Some(at) = rest.find(['[', ']', '`']) {
        rest = &rest[at..];
        if rest.starts_with('`') {
            let tail = rest.trim_start_matches('`');
            let width = rest.len() - tail.len();
            if ticks == 0 {
                ticks = width;
            } else if ticks == width {
                ticks = 0;
            }
            rest = tail;
        } else if ticks != 0 {
            rest = &rest[1..];
        } else if let Some(tail) = rest.strip_prefix("[[") {
            depth += 1;
            rest = tail;
        } else if let Some(tail) = rest.strip_prefix("]]") {
            if depth == 0 {
                return Some(body.len() - tail.len());
            }
            depth -= 1;
            rest = tail;
        } else {
            rest = &rest[1..];
        }
    }
    None
}

// Keep unverified words private up to the next independent Markdown block.
fn markdown_boundary(body: &str) -> usize {
    for (i, _) in body.match_indices('\n') {
        let line = body[i + 1..].trim_start_matches([' ', '\t']);
        if line.starts_with(['\n', '\r', '#', '>'])
            || line.starts_with("```")
            || line.starts_with("~~~")
            || line
                .strip_prefix(['-', '+', '*'])
                .is_some_and(|s| s.starts_with(char::is_whitespace))
            || line.starts_with(|c: char| c.is_ascii_digit())
                && line
                    .trim_start_matches(|c: char| c.is_ascii_digit())
                    .strip_prefix(['.', ')'])
                    .is_some_and(|s| s.starts_with(char::is_whitespace))
        {
            return body[..i].trim_end_matches('\r').len();
        }
    }
    body.trim_end_matches(['\n', '\r']).len()
}

fn after_private<'a>(body: &'a str, row: &TranscriptTurn) -> (&'a str, bool) {
    let fragment = private_fragment(body);
    let (matched, complete) = [row.visible(), &row.raw_text, &row.display_text]
        .into_iter()
        .chain(row.prior_evidence.iter().map(String::as_str))
        .map(|reading| protected_prefix(fragment, reading))
        .max()
        .unwrap_or_default();
    let remaining = &fragment[matched..];
    // Across blocks only the verified wording can lead to a closer.
    // A literal bracket pair in a later paragraph belongs to that paragraph.
    let block = markdown_boundary(fragment);
    if matched > block {
        if let Some(tail) = remaining.trim_start_matches([' ', '\t']).strip_prefix("]]") {
            return (&body[fragment.len() - tail.len()..], false);
        }
    } else if let Some(end) = private_closer(&fragment[matched..block]) {
        return (&body[matched + end..], false);
    }
    let cut = if complete {
        matched
    } else {
        matched + markdown_boundary(remaining)
    };
    (body[cut..].trim_start_matches([' ', '\t']), true)
}

impl Citations<'_> {
    // Find the physical row(s) that supplied the words, independently of
    // which row is currently visible. Turn IDs need not be chronological.
    fn contributors(&self, id: u64, quote: &str) -> Option<Vec<usize>> {
        let &i = self.positions.get(&id)?;
        let source = &self.rows[i];
        let prior = source
            .prior_groups
            .iter()
            .filter_map(|(&k, ids)| source.prior_evidence.get(k)?.contains(quote).then_some(ids));
        let current = source.resegment.as_ref().map(|s| &s.group);
        if current.is_none() && prior.clone().next().is_none() {
            return Some(vec![i]);
        }
        let target = self.resolve(id, quote)?;
        let direct = source.display_text.contains(quote) || source.raw_text.contains(quote);
        if direct && (source.hidden() || !source.visible().contains(quote)) {
            return Some(vec![i]);
        }
        let mut result: Option<Vec<usize>> = None;
        for ids in current.into_iter().chain(prior) {
            let group = ids
                .iter()
                .map(|id| self.positions.get(id).copied())
                .collect::<Option<Vec<_>>>()?;
            if !group.windows(2).all(|pair| pair[0] < pair[1]) {
                return None;
            }
            // A later join can extend an earlier one on either side. Its
            // current visible words no longer describe just the old group.
            if let Some(active) = current
                && let Some(found) = &result
                && ids.iter().all(|member| active.contains(member))
            {
                if !found.iter().all(|j| group.contains(j)) {
                    return None;
                }
                continue;
            }
            if !group.contains(&target) {
                return None;
            }
            let rows = group.iter().map(|&j| &self.rows[j]).collect::<Vec<_>>();
            let range = agent_tools::quote_sources(&rows, &self.rows[target], quote)?;
            let indices = &group[range];
            if direct && indices != [i] || result.as_deref().is_some_and(|old| old != indices) {
                return None;
            }
            result = Some(indices.to_vec());
        }
        result
    }

    pub fn interval(&self, id: u64, quote: &str, lines: &[impl AsRef<str>]) -> Option<Interval> {
        let Some(indices) = self.contributors(id, quote) else {
            return self.approximate(self.resolve(id, quote)?, lines);
        };
        let first = *indices.first()?;
        // SpeakerPart.start can be estimated from text length. The archive
        // has no per-part timing provenance, so cite the measured parent.
        let start = caption_ms(&self.rows[first], lines.get(first)?.as_ref())?;
        let mut end = Some(start);
        for &i in &indices {
            let row = &self.rows[i];
            let line = lines.get(i)?.as_ref();
            if row.private_audio || crate::live::muted_line(line) {
                return None;
            }
            end = end.and_then(|last| {
                let span = row.span.filter(|s| s.start >= start && s.start < s.end)?;
                Some(last.max(span.end))
            });
        }
        Some(Interval {
            start,
            end,
            approximate: false,
        })
    }

    fn approximate(&self, index: usize, lines: &[impl AsRef<str>]) -> Option<Interval> {
        let row = self.rows.get(index)?;
        let line = lines.get(index)?.as_ref();
        if row.hidden() || row.private_audio || crate::live::muted_line(line) {
            return None;
        }
        Some(Interval {
            start: caption_ms(row, line)?,
            end: None,
            approximate: true,
        })
    }

    pub fn proof_interval(&self, proof: &Value, lines: &[impl AsRef<str>]) -> Option<Interval> {
        let quote = proof["quote"].as_str().or_else(|| proof["text"].as_str())?;
        self.interval(proof["turn_id"].as_u64()?, quote, lines)
    }

    pub fn question_interval(
        &self,
        proofs: &[Value],
        lines: &[impl AsRef<str>],
    ) -> Option<Interval> {
        let mut incomplete = false;
        let mut range = proofs
            .iter()
            .filter_map(|proof| {
                let time = self.proof_interval(proof, lines);
                incomplete |= time.is_none();
                time
            })
            .reduce(Interval::through)?;
        range.approximate |= incomplete;
        Some(range)
    }

    pub fn meeting_spans(&self, row: &TranscriptTurn) -> Option<Value> {
        let indices = self.contributors(row.turn_id, row.visible())?;
        let spans = indices
            .into_iter()
            .map(|i| {
                let row = &self.rows[i];
                let span = row.span.filter(|s| !row.private_audio && s.start < s.end)?;
                Some(json!([row.turn_id, span.start, span.end]))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Value::Array(spans))
    }

    // Generated notes can be complete Markdown documents or individual
    // fields. User-authored notes and archived Markdown bypass this step.
    pub fn details(&self, text: &str, transcript: &str) -> String {
        self.render_generated(text, transcript, true, &mut Vec::new())
    }

    pub fn render_generated(
        &self,
        text: &str,
        transcript: &str,
        details: bool,
        unresolved: &mut Vec<Value>,
    ) -> String {
        if !text.contains("[[t") {
            return text.to_owned();
        }
        let lines = transcript.lines().collect::<Vec<_>>();
        let mut out = String::new();
        let mut rest = text;
        while let Some((before, token)) = rest.split_once("[[t") {
            out.push_str(before);
            let raw = token;
            let token = token.trim_start_matches([' ', '\t']);
            let digits = token.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 && !token.starts_with(':') {
                out.push_str("[[t");
                rest = raw;
                continue;
            }
            let (number, after_id) = token.split_at(digits);
            let id = number.parse::<u64>().ok();
            let body = after_id.strip_prefix(':').unwrap_or(after_id);
            // Handle private sources before recovering malformed prose. Neither
            // the note nor the next Agent receipt should repeat their excerpt.
            if let Some(&i) = id.and_then(|id| self.positions.get(&id))
                && (self.rows[i].private_audio
                    || lines
                        .get(i)
                        .is_some_and(|line| crate::live::muted_line(line)))
            {
                let (tail, malformed) = after_private(body, &self.rows[i]);
                let mut receipt = json!({"turn_id":id,"quote":""});
                if malformed {
                    receipt["malformed"] = json!(true);
                }
                unresolved.push(receipt);
                rest = tail;
                continue;
            }
            // A broken opener cannot consume another reference or the prose
            // between them. Drop just the opener and resume scanning.
            let Some((quote, tail)) = body
                .split_once("]]")
                .filter(|(quote, _)| !quote.contains(['\n', '\r']) && !quote.contains("[[t"))
            else {
                unresolved.push(json!({"turn_id":id,"quote":"","malformed":true}));
                rest = body;
                continue;
            };
            let quote = quote.trim();
            let Some(id) = id else {
                unresolved.push(json!({"turn_id":null,"quote":quote,"malformed":true}));
                out.push_str(quote);
                rest = tail;
                continue;
            };
            let interval = self.positions.get(&id).and_then(|&i| {
                let row = &self.rows[i];
                if after_id.starts_with(':')
                    && !quote.is_empty()
                    && (row.supports(quote) || row.visible().contains(quote))
                {
                    self.interval(id, quote, &lines)
                } else {
                    self.approximate(i, &lines)
                }
            });
            if interval.is_none_or(|time| time.approximate) {
                unresolved.push(json!({"turn_id":id,"quote":quote}));
            }
            // Only literal text between this marker and the next can complete
            // its token or repeat its contents. Earlier citations are final.
            let after = tail.split_once("[[t").map_or(tail, |(s, _)| s);
            if matches!(before, "" | "," | ";")
                && !out.is_empty()
                && !out.ends_with(char::is_whitespace)
            {
                out.push(' ');
            }
            let statement = if details && interval.is_some() {
                following_statement(&out, after)
            } else {
                None
            };
            let inline = !quote.is_empty() && !statement.is_some_and(|s| repeats(s, quote));
            // If the quote continues into a unit, decimal or compound word,
            // put the time before the whole token, including any currency sign.
            let continued = quote
                .chars()
                .next_back()
                .is_some_and(|last| agent_tools::continues_excerpt(last, after));
            let leading_time = inline && (statement.is_some() || continued);
            if leading_time && let Some(time) = interval {
                let at = out.len() - attached_prefix_len(before, quote);
                out.insert_str(at, &format!("{} · ", time.label()));
            }
            if inline {
                for c in quote.chars() {
                    if matches!(c, '\\' | '*' | '_' | '[' | ']' | '`' | '<' | '>') {
                        out.push('\\');
                    }
                    out.push(c);
                }
            }
            if !leading_time && let Some(interval) = interval {
                if inline {
                    out.push_str(" (");
                }
                out.push_str(&interval.label());
                if inline {
                    out.push(')');
                }
            }
            rest = tail;
        }
        out.push_str(rest);
        out
    }
}
