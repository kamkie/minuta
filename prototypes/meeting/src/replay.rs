//! A deterministic meeting, independent of devices, files and provider accounts.
pub const TITLE: &str = "Checkout design review";
pub const START: usize = 278;
pub const HINTS: [(&str, &str, &str); 3] = [
    (
        "Suggest",
        "Let’s track discount field discovery and checkout completion on mobile, then compare both with the pilot.",
        "Maya asked for rollout criteria. The pilot reached 78% completion.",
    ),
    (
        "Ask",
        "Can we agree on a success threshold before Friday’s sessions?",
        "Five pilot customers are available on Friday.",
    ),
    (
        "Clarify",
        "Which mobile devices should we include in the test?",
        "Noah flagged a discoverability issue on mobile.",
    ),
];
pub const NOTES: [(&str, &str); 3] = [
    ("Decision", "Show the discount field by default on mobile."),
    (
        "Next steps",
        "- **Me** · Share the prototype by Thursday.\n- **Noah** · Invite five customers for Friday morning.",
    ),
    (
        "Open question",
        "Which metrics will determine whether to roll out the change?",
    ),
];

pub const TURNS: [(usize, &str, &str); 7] = [
    (
        188,
        "Maya",
        "How did the new checkout perform in the pilot?",
    ),
    (
        196,
        "Me",
        "Completion went from 71% to 78%. We also cut the form down to four fields.",
    ),
    (
        214,
        "Noah",
        "Support saw fewer questions, but people still miss the discount field on mobile.",
    ),
    (
        232,
        "Maya",
        "Let’s make the field visible by default. Can we test that this week?",
    ),
    (
        242,
        "Me",
        "Yes. I’ll share the mobile prototype on Thursday.",
    ),
    (
        255,
        "Noah",
        "I can invite five pilot customers for Friday morning.",
    ),
    (
        269,
        "Maya",
        "Great. What should we measure before we roll it out?",
    ),
];
const LIVE: [(&str, &str); 6] = [
    (
        "Maya",
        "I’d also like to see how quickly people find the discount field.",
    ),
    (
        "Noah",
        "We can time that task and count how many people ask for help.",
    ),
    ("Me", "I’ll include those measures in the test plan."),
    (
        "Maya",
        "Can we separate first-time visitors from returning customers?",
    ),
    (
        "Noah",
        "Yes, I’ll label the sessions when I send the invitations.",
    ),
    (
        "Me",
        "Let’s compare the results with the mobile group from the pilot.",
    ),
];

pub fn time(seconds: usize) -> String {
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

pub fn turn(index: usize) -> (usize, &'static str, &'static str) {
    if index < TURNS.len() {
        return TURNS[index];
    }
    let i = index - TURNS.len();
    let (name, text) = LIVE[i % LIVE.len()];
    (START + i * 6, name, text)
}

pub fn frame(tick: usize) -> (usize, &'static str, String) {
    let count = TURNS.len() + tick / 40;
    let (_, speaker, line) = turn(count);
    let words = line.split_whitespace();
    let reveal = 1 + (words.clone().count() - 1) * (tick % 40) / 36;
    (
        count,
        speaker,
        format!("{}…", words.take(reveal).collect::<Vec<_>>().join(" ")),
    )
}

pub fn level(tick: usize) -> f32 {
    let x = tick as f32;
    0.06 + 0.82 * (x * 0.133 + 0.7).sin().powi(4) * (0.34 + 0.64 * (x * 1.7).cos().abs())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commits_preview_and_starts_the_next_speaker() {
        let (count, name, preview) = frame(39);
        assert_eq!(preview, format!("{}…", turn(count).2));
        assert_eq!(turn(count).1, name);
        assert_eq!(frame(40), (count + 1, "Noah", "We…".into()));
        assert_eq!(turn(count + 1).0, START + 6);
    }
    #[test]
    fn long_replay_keeps_times_and_levels_in_range() {
        assert_eq!(time(turn(TURNS.len() + 600).0), "64:38");
        assert!((0..24000).all(|tick| (0.0..=1.0).contains(&level(tick))));
    }
}
