# Replay language decisions from a score cache

Use [the detector replay](DETECTORS.md) to collect one candidate's unrestricted scores on a [fixed fixture](BILINGUAL.md). Policy replay reads that cache locally. It verifies the fixture and window identities, then replays results by completion time on each meeting clock. The policy sees scores, times, recording identity and eligibility. Reference words, annotated switches, reply flags and speaker names are used only for scoring. The desktop preview and OpenAI language preference stay unchanged.

```powershell
$fixture = '_scratch/lid/fixture.json'
python -I -B tests/policy_tests.py
python -I -B tests/language_policy.py $fixture _scratch/lid/tiny.json _scratch/lid/tiny-pilot --sweep
python -I -B tests/language_policy.py $fixture _scratch/lid/tiny.json _scratch/lid/paired --compare-with _scratch/lid/ecapa.json --strong 0.65
```

Use a new output directory each time. `comparison.json` reports four policies for the cache's split. Each named JSON file also contains the full #114 breakdown by meeting, language, speaker, duration, direction and tags.

`--compare-with` adds `paired.json` for two caches with matching fixture, split and window schedule. It compares final-window classifier outputs before smoothing, by fixture kind. For each label set, divide `paired_correct` by `paired_decided` for accuracy and `paired_decided` by `completed_together` for coverage on common completed audio, including late scores. The `paired_timed` counts instead use only windows both detectors finished on time. Divide each arm's `timed_decided` by `clear` to see deadline-limited coverage across the entire group. The direct filter retains only global PL/EN winners at the strong threshold. Missing vectors, including expired work skipped before inference, supply no paired evidence.

| File | Decision |
|---|---|
| `pair.json` | Always choose the larger PL/EN score on scored audio, including weak evidence. Ties go to PL. |
| `raw.json` | Accept strong independent evidence in any known language. Otherwise require a PL or EN winner, enough combined mass and a clear margin. |
| `meeting.json` | On close PL/EN calls, use a two-thirds majority of up to twelve strong final PL/EN spans at least one second long. Require at least three votes. |
| `exchange.json` | Prefer the latest strong, non-overlapping exchange over the meeting vote on close calls. It can cross channels and speakers. A strong current span immediately takes precedence. |

Each meeting starts empty. Short turns can anchor the exchange. A clear third language can stand alone and clears the exchange without voting. Weak PL/EN mass, an uncertain third language or a winning `other` class yields no decision. Neither inferred calls nor previews vote or refresh the clock. Conflicting strong windows within one span abstain on finalization. A repeated observation is counted once. If a carried fragment is represented again under a new ID, set the same optional `audio_id` on both spans. The key is scoped to the meeting and channel. Use a fresh identity for new audio.

## Tune, freeze and evaluate

When a sliding window ends with a close PL/EN call, a single strong language from an earlier timely window of the same span takes precedence over both context sources only if the most recent clear window still agrees. A contrary raw reading followed by a close final yields a conflict. The final decision carries the final window's receipt time and can anchor the following reply once. An unavailable final window still abstains.

A later winner outside PL/EN, including `other`, also contradicts an earlier strong reading when it reaches the strong threshold or meets both the mass floor and the margin over the runner-up. Low PL/EN mass alone leaves the earlier evidence intact. A contrary raw final or a conflict clears the recent exchange without changing meeting votes. An agreeing raw final leaves the original expiry time intact.

`--sweep` adds `sweep.json` for the tuning split with eight combinations of strong-score floor, combined PL/EN mass and absolute PL/EN margin. The initial command uses illustrative defaults of 0.75, 0.5 and 0.2 with a 5000 ms exchange lifetime. Compare first-reply success at similar coverage, PL-only false switches per hour and switch latency. Inspect both directions and separate spontaneous replies from crops and synthetic clips. Record counts, exposure, skipped audio and failures before selecting settings. A zero denominator supplies no evidence.

For the synthetic pilot's downstream stress test, reproduce the selected tuning point from its whole-span cache:

```powershell
python -I -B tests/language_policy.py $fixture _scratch/lid/tiny.json _scratch/lid/tiny-stress --strong 0.65 --mass 0.35 --margin 0.10 --exchange-ms 5000
```

`direct.json` retains only unconflicted strong final PL/EN winners from the full, unmasked distribution. The threshold applies before any language restriction. A close final resolved by evidence from earlier windows (`reason: span`) can supply observational exchange context but has `strong: false` and abstains in this export. The paired classifier report grades each final window in isolation, before the policy's conflict checks. Mixed and ambiguous audio can still receive a confident prediction. The replay skips annotated silence, so it cannot establish automatic silence rejection.

Freeze the chosen parameters and recording split before running the detector with `--split eval`. For example, to repeat the initial settings:

```powershell
python -I -B tests/language_policy.py $fixture _scratch/lid/tiny-eval.json _scratch/lid/tiny-held-out --strong 0.75 --mass 0.5 --margin 0.2 --exchange-ms 5000
```

* `predictions` and `groups` use the final window, with one result per selected ID. Stale, dropped, excluded or missing evidence yields an explicit null. `first_predictions` and `first_groups` preserve the first non-null decision independently, including mistakes later corrected. A later result cannot backdate a switch. Both measurements use the actual completion timestamp including queueing. Scores arriving over 500 ms after window end stay out of timed decisions and history. The scorer also checks the next annotated change.
* For [Cohere](COHERE_REFERENCE.md) and [WhisperX](WHISPERX_REFERENCE.md) supply the named file, for example `--labels _scratch/lid/tiny-stress/direct.json`. Use the same fixture and select the corresponding split when reading the reports. Each v1 result records the fixture and cache digests. Only unconflicted direct evidence has `strong: true`. Context-only decisions remain observational and cannot trigger a retry or override alignment. A non-null `detected_ms` is the absolute meeting time when the score became usable. Live consumers apply their own earlier deadlines, including span end plus measured AUTO latency for the selective retry.
* `reply_success` counts abstentions as misses on clear first replies. Read `delay_ms` alongside `on_time`, `late`, `untimed` and `missed`. A correct label first arriving after the next marked switch contributes a late delay. A missed switch has no correct label. Check unmarked transitions and report `false_per_hour` with `exposure_ms`. No transcription or alignment runs during this comparison.
