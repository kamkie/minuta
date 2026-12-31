# A second pass on short turns · #117

Run this local comparison on a [v1 bilingual fixture](BILINGUAL.md) with the runtime from `cohere.ps1`. The output directory must be new. It contains transcripts and belongs with the private fixture.

```powershell
$python = 'dist/cohere/env/Scripts/python.exe'
& $python -I -B tests/reference_cohere.py _scratch/pilot/fixture.json _scratch/known --runtime dist/cohere
& $python -I -B tests/reference_cohere.py _scratch/pilot/fixture.json _scratch/predicted --runtime dist/cohere --labels _scratch/policy.json
```

The first run measures potential benefit with reference language. The second takes independent decisions from #116, keyed by fixture digest and span ID. Each prediction needs `language`, `strong: true` and optionally an absolute `detected_ms`. The experiment retries clearly labeled Polish and English speech. Third-language asides and missing, late, conflicting or unsupported labels leave AUTO intact. A wrong strong Polish or English label is tested as supplied. The protected spans and safe context boundaries still come from annotations, so this measures decoder sensitivity under those conditions.

The replay assumes AUTO starts at span end. A decision received by the end of that measured decode can be used without waiting. In explicit-arm summaries, `evidence` covers only short, unprotected retry candidates, including abstentions. `control_evidence` covers long controls and protected spans. Both counters distinguish arrivals during the span, after the span, stale decisions, abstentions and untimed inputs. Untimed labels test quality only. Host load can move this simulated deadline. Add `--offline-labels` to test quality with every strong decision available, regardless of arrival time.

The explicit arms record `strong_language` before applying the deadline and annotation mask. The `protected_strong_decision` count includes strong, unconflicted decisions on protected material, even long controls or stale decisions. The narrower `masked_retry` count includes only short spans that would have triggered a supported retry without the mask. Read these alongside the outcomes when estimating how much protection the annotations provide.

Add `--wrong-language-control` for a separate `wrong_language.json` stress test that deliberately swaps Polish and English labels on eligible speech. Include an annotated 300 ms reply and a silence control. Silence stays on AUTO even when a supplied policy predicts a language. Exclude the deliberately wrong labels from policy quality estimates.

## Three paired files

* `auto.json` contains the first decode of each span with the released integer resampling, padding, four threads and timestamp setting. The model warms on silence. This measures raw final recognition before cut selection or correction.
* `context.json` adds one touching span, preferring preceding audio, on the same meeting, file, track, channel, speaker and language. The combined clip must fit eight seconds. An annotated switch at the join disqualifies it. Word times select only complete target words. Missing or crossing times, a failed call or an empty result preserve AUTO. Future audio incurs the recorded lookahead.
* `explicit.json` retries the original samples once with a supported language. Neither alternative feeds back into the detector. Both keep spans of at least three seconds as controls and protect mixed, ambiguous, silent, unknown, manual, conflicting, interrupted and overlapping material. Use tags `manual`, `conflict`, `interruption` and `overlap` for these controls.

AUTO requests word timing on eight-second clips. The replay validates absolute word times and keeps them on every arm retaining the same text. Invalid times remain diagnostic `raw_words`. A changed context caption can supply its own complete target words. Check `timing_source` for the origin. Shorter untimed captions can still leave partial windows unscored.

The `failures` counts distinguish `model_error`, `incomplete_timing`, `invalid_timing` and `crosses_splice`. The `empty` status includes punctuation-only retries. These outcomes preserve AUTO. Unreadable or truncated input aborts the run.

Inspect `paired` by split and kind, then first replies, Polish-only meetings, individual meetings and fixture tags. `retried_outcomes` excludes bypasses and failures. A changed tie has equal edit distance but different text. Missing and extra tokens are multiset differences, including substitutions. Review the changed IDs against audio for translation, transliteration, cut losses and spurious repeats. Automatic counts cannot resolve those judgments.

Use `common_support` to compare word errors on intersections scorable by every listed variant. Each arm also retains standalone `scores`. Report scored words, unavailable rows, unscored words and additional exclusions (`excluded`, `excluded_words`). Check both the full three-second window (`first_3s`) and target-language speech through the next switch or three seconds, whichever comes first (`first_3s_target`). A partly included caption with no word timing is uncertain. Keep cropped, synthetic and natural results separate.

AUTO times are base costs. The other files give **incremental** warm process CPU and elapsed milliseconds including input preparation. `serial_estimate` schedules those costs at span ends on a FIFO decoder, adding any lookahead before enqueueing a retry. It estimates delays to later finals and extra drain at the last span. Actual previews, Smart Turn, Stop and other workloads require a live timing run.

Keep AUTO as the default. Synthetic runs can check the mechanism. A decision needs held-out natural conversations, including changes to clean speech and the cost of the same policy with predicted labels.
