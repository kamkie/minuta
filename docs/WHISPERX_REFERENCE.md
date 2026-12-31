# Frozen-word language comparison · #118

Use the local runtime from `speakers.ps1` and a [bilingual fixture](BILINGUAL.md). A new output directory receives `live.json` and `offline.json`. Both files contain the frozen transcript and belong with the private fixture.

```powershell
$python = 'dist/speakers/env/Scripts/python.exe'
& $python -I -B tests/reference_whisperx.py _scratch/pilot/fixture.json _scratch/known-wx --runtime dist/speakers --frozen _scratch/known/auto.json --probe-bypassed
& $python -I -B tests/reference_whisperx.py _scratch/pilot/fixture.json _scratch/predicted-wx --runtime dist/speakers --frozen _scratch/known/auto.json --labels _scratch/policy.json --live-delay-ms 100
```

Omit `--frozen` to hold reference text fixed. Supply the same #114 AUTO caption file for each follow-up to include recognition errors. Both paths use the production Lingua selector, local WhisperX loader, resampler and labeling functions. Live sees previous and current text. Offline can also use the following system caption. No path extends the audio, decodes speech or writes to a meeting.

The candidate uses reference language or #116 decisions with `strong: true`. Missing, conflicting, stale and unsupported choices fall back to the selector. An explicit `--languages pl` or `--languages en` fixes the alignment language. Live accepts timestamped evidence through span end plus `--live-delay-ms` (default zero). Set this to a measured job delay for the recording. Offline assumes all decisions are available. Untimed evidence is a quality probe. Identical choices share a result. The first call can include loading, so wall and CPU time per call are diagnostics.

## Eligibility under fixed activity

Supply `activity` as an array of absolute `[start_ms, end_ms, speaker]` intervals, including concurrent intervals for overlap. Supply `word_speakers` parallel to the reference `words` for multi-speaker captions. An optional `offline_activity` uses the same format if offline detection differed. Keep each caption and its audio intact. This is a controlled test of language choice with supplied activity. It assumes complete, stable activity and ordinary unedited captions. It does not run Sortformer, live scheduling, embedding reconciliation or the saved-meeting UI.

* Live word alignment needs a system caption with at least two words and two speakers each with at least 320 ms of exclusive activity. Speaker embeddings are a separate operation. A one-word reply bypasses live word alignment.
* Offline marks a speaker active when an 80 ms frame’s center falls within their interval, including its start and excluding its end. On each meeting, channel and recording track it drops runs shorter than four frames and bridges gaps of up to three frames between retained runs before slicing each caption. Adjacent captions can share a boundary frame. At a clean handoff, that frame belongs to the speaker at its center. This approximates the filter after detector smoothing. Unannotated neighbours and detector errors can change real eligibility. Live counts exclusive milliseconds before projecting word votes onto frames.
* Offline tries competing speakers unless the sustained solo rule applies. A clip up to 2.5 seconds with two sustained live speakers but fewer than two offline voices can try the saved live frames. It must return two voices to keep the prior split.
* Missing activity is unknown. A single speaker's identity alone cannot establish mixed activity. `--probe-bypassed` measures otherwise skipped or unknown system rows separately as **forced**. Microphone rows, empty text, the `manual` tag and `manual_speaker` overrides bypass even the probe.

## Reading the reports

Within each split and kind compare the paired `control` and `candidate` counts separately for eligible and forced rows. Inspect first replies, overlap and interruption tags and both languages. A changed selector on a bypassed row has no measured production effect.

* Coverage divides timed exact words by all frozen words in that sample. The entire returned sequence must match, including punctuation. Substituted starts for untimed words earn no credit. Unordered or out-of-clip times invalidate the row.
* Onset and end mean absolute errors use only timed words with a one-to-one normalized match to the annotation sequence. Median and nearest-rank p95 pool absolute errors on those two boundaries. Report the compared count and check annotation precision before interpreting changes.
* Eligible rows with matching reference words and `word_speakers` count even when a reply is entirely inside another speaker’s turn. A wrong label counts as wrong. An unassigned word, missing labels after exact alignment or a rejected prior split counts as unknown. Forced probes need activity and at least two possible speakers across the activity and reference owners, including overlapping speakers.
* The `activity` counts describe exclusive frame votes and missing annotations. A row marked `single_voice` can still have multiple reference owners. A zero attribution denominator gives no evidence about speaker accuracy.
* Unavailable labels, rejected prior splits, failed packs and mismatches appear separately in status and fallback counts. Raw exact timings can still be measured when offline attribution abstains. The experiment retains the original frozen text and manual speaker in every case. The model-free tests exercise these paths with `python -I -B tests/reference_tests.py`.

Hold the current selector until eligible, held-out replies demonstrate a timing or attribution benefit without text loss. A forced-only improvement would require a separate evaluation of changing the eligibility rules.
