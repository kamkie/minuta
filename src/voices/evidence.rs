//! Short-lived comparisons of complete computer turns. Feature vectors stay in
//! the worker/session and are never part of VoiceTrack or an exported meeting.
pub(super) struct Sample {
    pub start: u64,
    pub end: u64,
    pub voice: usize,
    pub reference: bool,
    pub cluster: Option<u8>,
    pub vector: Vec<f32>,
}

impl Sample {
    fn score(&self, other: &Self) -> f32 {
        self.vector
            .iter()
            .zip(&other.vector)
            .map(|(x, y)| x * y)
            .sum()
    }

    // Two separate turns must support the same voice with a clear advantage
    // over the nearest competing voice. Do not vote using the target itself.
    pub fn consensus(&self, samples: &[Self]) -> Option<usize> {
        let mut scores = [[0f32; 2]; 9];
        let mut strongest = [0f32; 9];
        for sample in samples {
            if !(1..=8).contains(&sample.voice)
                || sample.start.abs_diff(self.start) > 90_000
                || sample.end.saturating_sub(sample.start) < 1200
                || (sample.end > self.start && self.end > sample.start)
            {
                continue;
            }
            let score = self.score(sample);
            strongest[sample.voice] = strongest[sample.voice].max(score);
            if !sample.reference {
                continue;
            }
            let best = &mut scores[sample.voice];
            if score > best[0] {
                best[1] = best[0];
                best[0] = score;
            } else if score > best[1] {
                best[1] = score;
            }
        }
        let (winner, top) = scores
            .iter()
            .enumerate()
            .max_by(|a, b| a.1[1].total_cmp(&b.1[1]))?;
        (top[1] >= 0.54
            && strongest
                .iter()
                .enumerate()
                .all(|(id, v)| id == winner || top[1] - v >= 0.12))
        .then_some(winner)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum VoiceMatch {
    Distinct,
    Owner,
    Unclear,
}

// Compare the mean embeddings across the whole segment. A late live ID
// can otherwise win every local vote against a speaker last heard minutes ago.
pub(super) fn distinct_voices(
    samples: &[Sample],
    primary: [u8; 9],
) -> impl Fn(usize, u8, usize, Option<usize>) -> VoiceMatch {
    // Prefer clean references. A short reply with a partial word boundary
    // can still establish a center for its own cluster in their absence.
    let mut centers = std::collections::BTreeMap::<(u8, usize), Vec<f32>>::new();
    let mut clean = std::collections::BTreeSet::new();
    for s in samples {
        let Some(c @ 1..=8) = s.cluster else { continue };
        if primary[s.voice] != 0 && primary[s.voice] != c {
            continue;
        }
        let key = (c, s.voice);
        if !s.reference && clean.contains(&key) {
            continue;
        }
        let center = centers
            .entry(key)
            .or_insert_with(|| vec![0.; s.vector.len()]);
        if s.reference && clean.insert(key) {
            center.fill(0.);
        }
        for (sum, x) in center.iter_mut().zip(&s.vector) {
            *sum += x;
        }
    }
    centers.retain(|_, v| {
        let length = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        if length <= 1e-8 {
            return false;
        }
        for x in v {
            *x /= length;
        }
        true
    });
    move |id, cluster, live, owner| {
        let Some(a) = centers.get(&(cluster, id)) else {
            return VoiceMatch::Unclear;
        };
        let mut strongest = 0f32;
        let mut owner_score = 0f32;
        let mut missing = false;
        for (other, &main_cluster) in primary.iter().enumerate().skip(1) {
            if other == id {
                continue;
            }
            if let Some(b) = centers.get(&(cluster, other)) {
                let score = a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
                strongest = strongest.max(score);
                if Some(other) == owner {
                    owner_score = score;
                }
            } else if Some(other) == owner || (other == live && main_cluster == cluster) {
                missing = true;
            }
        }
        if !missing && strongest < 0.5 {
            VoiceMatch::Distinct
        } else if owner == Some(id) || (owner_score >= 0.5 && strongest - owner_score < 0.12) {
            VoiceMatch::Owner
        } else {
            VoiceMatch::Unclear
        }
    }
}

// A local exchange may collapse into one offline cluster. Preserve a brief
// live speaker when another reply independently matches it much better than
// the surrounding speaker. Use original vectors for every comparison.
pub(super) fn exchange(samples: &[Sample], index: usize) -> Option<(usize, usize)> {
    let target = &samples[index];
    let cluster = target.cluster.filter(|&c| c != 0)?;
    let nearby = || {
        samples
            .iter()
            .filter(|s| s.cluster == Some(cluster) && s.start.abs_diff(target.start) <= 15_000)
    };
    let mut best = None;
    for (i, seed) in samples.iter().enumerate().filter(|(_, s)| {
        s.cluster == Some(cluster)
            && s.start.abs_diff(target.start) <= 15_000
            && s.end - s.start <= 2000
            && s.voice != target.voice
            && (s.end <= target.start || target.end <= s.start)
    }) {
        if nearby().filter(|s| s.voice == seed.voice).count() != 1 {
            continue;
        }
        let score = target.score(seed);
        if score < 0.52 {
            continue;
        }
        let others = samples
            .iter()
            .filter(|s| s.start.abs_diff(target.start) <= 15_000)
            .filter(|s| s.start != target.start && s.start != seed.start)
            .collect::<Vec<_>>();
        if others
            .iter()
            .filter(|s| s.cluster == Some(cluster) && s.voice == target.voice)
            .count()
            < 2
            || others
                .iter()
                .any(|s| s.voice != seed.voice && target.score(s).max(seed.score(s)) > score - 0.10)
        {
            continue;
        }
        if best.is_some() {
            return None;
        }
        best = Some((seed.voice, i));
    }
    best
}

// A very short answer can score below the single-pair threshold. Count it
// once when its two nearest neighbors are the same independently matched pair.
pub(super) fn supports_pair(samples: &[Sample], i: usize, a: usize, b: usize) -> bool {
    let s = &samples[i];
    if s.cluster != samples[a].cluster
        || s.cluster != samples[b].cluster
        || s.end - s.start > 2000
        || [a, b].iter().any(|&j| {
            let other = &samples[j];
            s.start.abs_diff(other.start) > 15_000 || (s.start < other.end && s.end > other.start)
        })
    {
        return false;
    }
    let weaker = s.score(&samples[a]).min(s.score(&samples[b]));
    weaker >= 0.39
        && samples.iter().enumerate().all(|(j, other)| {
            j == i
                || j == a
                || j == b
                || s.start.abs_diff(other.start) > 15_000
                || s.score(other) <= weaker - 0.10
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(start: u64, voice: usize, x: f32) -> Sample {
        Sample {
            start,
            end: start + 1300,
            voice,
            reference: true,
            cluster: Some(1),
            vector: vec![x, (1. - x * x).sqrt()],
        }
    }

    #[test]
    fn voice_evidence_needs_two_distinct_clear_matches() {
        let target = sample(1000, 1, 1.);
        let mut refs = vec![
            sample(1200, 2, 1.),
            sample(3000, 2, 0.65),
            sample(92000, 2, 1.),
        ];
        assert_eq!(target.consensus(&refs), None);
        refs.push(sample(9000, 2, 0.7));
        assert_eq!(target.consensus(&refs), Some(2));
        refs.push(sample(14000, 3, 0.6));
        assert_eq!(target.consensus(&refs), None);
        refs.last_mut().unwrap().reference = false;
        assert_eq!(target.consensus(&refs), None);
    }
    #[test]
    fn voice_evidence_short_seed_needs_a_distinct_center() {
        let mut turns = vec![
            sample(0, 4, 0.),
            sample(2000, 5, 1.),
            sample(4000, 4, 0.),
            sample(6000, 4, 1.),
        ];
        turns[1].reference = false;
        let mut primary = [0; 9];
        primary[4] = 1;
        primary[3] = 1;
        for id in [0, 1] {
            primary[5] = id;
            let distinct = distinct_voices(&turns, primary);
            assert_eq!(distinct(5, 1, 4, Some(4)), VoiceMatch::Distinct);
            assert_eq!(distinct(5, 1, 4, Some(3)), VoiceMatch::Unclear);
        }
        turns[1].vector = vec![0., 1.];
        assert_eq!(
            distinct_voices(&turns, primary)(5, 1, 4, Some(4)),
            VoiceMatch::Owner
        );
    }

    #[test]
    fn voice_evidence_drift_between_nonowners_does_not_confirm_the_owner() {
        let turns = [sample(0, 1, 0.), sample(3000, 2, 1.), sample(180000, 3, 1.)];
        let primary = [0, 1, 1, 1, 0, 0, 0, 0, 0];
        for rows in [&turns[..], &turns[1..]] {
            let compare = distinct_voices(rows, primary);
            assert_eq!(compare(2, 1, 2, Some(1)), VoiceMatch::Unclear);
            assert_eq!(compare(2, 1, 2, Some(3)), VoiceMatch::Owner);
        }
    }

    #[test]
    fn voice_evidence_stronger_nonowner_blocks_a_borderline_owner_match() {
        let turns = [
            sample(0, 1, 0.52),
            sample(3000, 2, 1.),
            sample(180000, 3, 0.95),
        ];
        let compare = distinct_voices(&turns, [0, 1, 1, 1, 0, 0, 0, 0, 0]);
        assert_eq!(compare(2, 1, 2, Some(1)), VoiceMatch::Unclear);
        assert_eq!(compare(2, 1, 2, Some(3)), VoiceMatch::Owner);
    }

    #[test]
    fn voice_evidence_exchange_needs_same_cluster_surroundings() {
        let mut turns = vec![
            sample(0, 4, 0.),
            sample(2000, 5, 1.),
            sample(4000, 4, 0.),
            sample(6000, 4, 1.),
        ];
        turns[0].cluster = Some(0);
        turns[2].cluster = None;
        assert_eq!(exchange(&turns, 3), None);
        turns[0].cluster = Some(1);
        turns[2].cluster = Some(1);
        turns.push(sample(8000, 5, 1.));
        for outside in [None, Some(0), Some(2)] {
            turns[4] = sample(8000, 5, 1.);
            turns[4].cluster = outside;
            assert_eq!(exchange(&turns, 3), Some((5, 1)));
            assert!(!supports_pair(&turns, 4, 1, 3));
            turns[4] = sample(8000, 7, 0.95);
            turns[4].cluster = outside;
            assert_eq!(exchange(&turns, 3), None);
        }
        turns[4] = sample(8000, 4, 0.85);
        assert!(supports_pair(&turns, 4, 1, 3));
        turns.push(sample(9000, 7, 0.85));
        turns[5].cluster = Some(2);
        assert!(!supports_pair(&turns, 4, 1, 3));
    }

    #[test]
    fn voice_evidence_preserves_a_distinct_reply_only_in_a_local_exchange() {
        let mut turns = vec![
            sample(0, 4, 0.),
            sample(2000, 5, 1.),
            sample(4000, 4, 0.),
            sample(6000, 4, 1.),
        ];
        assert_eq!(exchange(&turns, 3), Some((5, 1)));
        turns.push(sample(8000, 4, 0.98));
        assert!(supports_pair(&turns, 4, 1, 3));
        turns.pop();
        turns.push(sample(8000, 4, 0.95));
        assert_eq!(exchange(&turns, 3), None);
    }
}
