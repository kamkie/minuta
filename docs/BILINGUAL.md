# Local bilingual speech replay

Compare recognition, language decisions and alignment choices on the same recorded spans. The replay uses the checked-out Python workers and installed local models. It sends no speech to a provider. Keep recordings, annotations, predictions and reports in a private local directory outside Git. Predictions contain transcripts and report keys include speaker and meeting IDs.

## Run on Windows

Use PowerShell 7, Python 3.11+ and a Git checkout. Prepare the local runtimes once with [cohere.ps1](../cohere.ps1) and [speakers.ps1](../speakers.ps1), or point `--home` at their existing parent. Record `git rev-parse HEAD` and use the same checkout and runtimes for paired runs.

The sample uses Windows desktop SAPI voices for Polish, British English and American English. It needs a new directory. For recorded speech, start at the `auto` command with an existing fixture. Use a fresh result and report filename for each experiment.

```powershell
$p = Join-Path $env:LOCALAPPDATA 'MinutaReplay-01'
./tests/bilingual.ps1 -Destination $p
python -I -B tests/bilingual.py auto "$p/fixture.json" "$p/auto.json" --home ./dist
python -I -B tests/bilingual.py score "$p/fixture.json" "$p/auto.json" "$p/report.json"
(Get-Content -Raw "$p/report.json" | ConvertFrom-Json).groups.'tune/synthetic'.all | ConvertTo-Json -Depth 4
```

Run `python -I -B tests/test_bilingual.py` for the synthetic CI checks. The speakers environment also tests the installed Lingua selector with `./dist/speakers/env/Scripts/python.exe -I -B tests/test_bilingual.py`.

The [Cohere worker](../src/cohere.py) loads Transcribe 2 Q8_0 and Smart Turn 3.2, selects Vulkan when available and uses four threads per session. Each fixed span goes through its binary pipe as 24 kHz samples with turn assessment off. The worker resamples to 16 kHz, pads short inputs to one second and asks for word timing only at exactly eight seconds. AUTO supplies no language label. The result records the revision, script, DLL and weight hashes, runtime versions, selected backend, startup time and per-request elapsed time. These times describe sequential decoding on preselected spans. For live packet scheduling, preview, carry and Stop measurements use the [capture and boundary replays](REPLAYS.md#speech-and-devices).

On nonempty system captions the replay probes [language_selector](../src/nemotron.py) on AUTO text. The live probe uses the preceding caption from either channel and the current caption. The offline probe uses neighboring system captions in the same meeting. Change the default language list with `--languages pl` or `--languages en`. For “What happened?” followed by “Sure.” with Polish system captions on each side, Lingua 2.1.1 chooses English live and Polish offline. The one-word reply bypasses live splitting.

`live_alignment` estimates eligibility from annotated activity. A candidate needs at least two words on the system channel and two speakers with at least 320 ms each speaking alone. Overlapping intervals for the same speaker count once. Unknown activity remains explicit. The probe leaves the words intact and runs neither diarization nor WhisperX inference.

## Freeze a fixture

Save UTF-8 JSON with version 1 and a list of spans. A short example uses a stereo file whose first sample is at meeting time 7000 ms.

```json
{
  "version": 1,
  "spans": [
    {"id":"q", "meeting":"m1", "split":"eval", "kind":"natural", "speaker":"A",
     "wav":"pair.wav", "channel":"mic", "track":0, "origin_ms":7000,
     "start_ms":7000, "end_ms":8000, "language":"en", "switch_from":"pl",
     "text":"What happened?", "tags":["boundary"]},
    {"id":"a", "meeting":"m1", "split":"eval", "kind":"natural", "speaker":"B",
     "wav":"pair.wav", "channel":"system", "track":1, "origin_ms":7000,
     "start_ms":8000, "end_ms":8500, "language":"en", "first_reply":true,
     "text":"Sure.", "words":[["Sure.",8020,8440]]}
  ]
}
```

- Each ID is unique. Times are integer milliseconds on the meeting clock, start inclusive and end exclusive. Use 1–8000 ms windows and mono or stereo 24 kHz PCM16 WAV. Paths resolve from the fixture. The zero-based track and file origin default to zero. Channels can overlap. Within a channel use disjoint spans, including directly touching same-speaker spans on one track to test extra context. Preserve both sides of eight-second cuts.
- Use global speaker pseudonyms. Assign each speaker, source meeting and resolved WAV path to one split, `tune` or `eval`, across the entire fixture. Freeze decisions before reading held-out scores. Keep each meeting in one group. Use `natural` for spontaneous speech, `cropped` for excerpts and `synthetic` for generated speech.
- Each crop requires the original meeting ID, for example `"source":{"meeting":"m1"}`. Add it to older crops identified by tags alone. Give overlapping crops distinct replay meeting IDs and retain the original speaker, split and source time. Include complete 500, 1000, 2000, 3000 and 5000 ms crops. Correlated crops share a source and supply no extra independent speakers.
- Use lowercase two- or three-letter language codes, `mixed`, `ambiguous`, `silence` or JSON null for unknown. Mark each real change with `switch_from` and mark the first answering span with `first_reply`, even when the question already changed language. Include both directions, different speakers, interruptions, overlap, Polish technical speech, a third-language aside, silence and a long Polish-only meeting. Use `tags` for additional breakdowns. A complete meeting requires all its spans. Gaps contribute no evidence.
- Supply `text`, timed `words` or both when known. Empty text represents a known empty transcript. For mixed-speaker system captions include `activity` as absolute `[start_ms,end_ms,speaker]` triples and `word_speakers` parallel to the words. Use the same speaker IDs throughout. Include only meeting audio intended for replay.

## Compare a variant

Import [tests/bilingual.py](../tests/bilingual.py) from a sibling experiment. `load_fixture(path)` returns rows sorted by meeting, start, channel and ID with absolute WAV paths. `pcm24(row)` and `pcm16(row)` return little-endian mono PCM16 bytes at 24 and 16 kHz respectively, without padding. The latter uses the worker’s three-to-two sample conversion. Preserve the reference separately from the input to each detector.

```python
spans = bilingual.load_fixture(path)
result = dict(version=1, fixture_sha256=bilingual.fixture_sha256(spans),
              variant="example", settings=settings, predictions=predictions)
bilingual.write_json(output_path, result)
```

Run the same `score` command with this result. The digest covers all span annotations except the WAV pathname and the exact selected audio bytes. A different digest, unknown ID or duplicate prediction fails scoring. Extra fields can carry local model scores, decisions, timing or alternative text. Include model versions, weights, threads and policy settings. Consume each finalized ID once. Keep repeated previews, obsolete results and retries out of the predictions list.

```json
{"id":"a","language":"en","detected_ms":8490,"text":"Sure.","words":[["Sure.",8020,8440]]}
```

Only `id` is required. Omit `language` when unavailable and use null for an explicit abstention. Supply `detected_ms` on the meeting clock when measured. Omit unavailable text or word timing. The AUTO probe keeps `live_selector` and `offline_selector` separate from detector decisions.

For paired comparisons, verify the same fixture digest on each result and pass its prediction list to `common_support`. The return value maps each arm name to the same groups as `score`.

```python
paired = bilingual.common_support(spans, {"auto": auto["predictions"], "retry": retry["predictions"]})
for name, groups in paired.items():
    print(name, groups["tune/synthetic"]["all"]["first_3s_target"])
```

The helper compares only intersections scorable by every arm, independently for `full`, `first_3s` and `first_3s_target`. A five-second row with untimed text can contribute to `full` while its clipped words are excluded even for an arm with an empty prediction. `excluded` and `excluded_words` count otherwise usable intersections and reference words lost because another arm lacked evidence. Language metrics and original row counts stay unchanged.

Compare delays using `paired_detection_delays_ms` in the order of `paired_switch_ids`. These include switches timed in every arm, even if a hit was late. Each arm's `excluded_delays` counts its measured delays dropped because another arm lacked timing. The original `detection_delays_ms` lists can cover different switches even when their lengths match.

## Read a report

Each split and source group has an `all` total, whole meetings, speakers, channels, languages, switch directions, tags and duration buckets with inclusive upper limits in ms. `longer` covers spans above 5 s. Empty buckets keep their denominators. A null rate indicates missing evidence or a zero denominator.

- Check `unmarked_transitions` for changes between successive clear reference languages without a switch marker. `contradictory_switches` counts markers whose `switch_from` differs from the preceding clear reference in that meeting. Overlap and brief asides can explain either warning. Only annotated changes contribute to `switches`.
- `clear` counts spans with a language code. `labeled` includes explicit abstentions on clear spans. `coverage` is decided / clear. `correct` counts matches. `reply_success` is reply_correct / first_replies across all clear first replies, so abstentions and missing decisions cannot improve it. `unavailable`, `abstentions` and `missing_prediction` cover all spans. When the variant supplies no language field anywhere, language outcomes remain null.
- `immediate` counts correct labels on the switch span. `missed` counts changes with no correct target-language label on any target span starting from the switch onset until the next strictly later marked onset. Both channels participate at the same start time. Each hit contributes once to `untimed` (no timestamp among the earliest matching spans), `on_time` (earliest measured arrival by the next change, or no subsequent change) or `late`. `detection_delays_ms` includes late hits and measures from switch onset. Its length equals `on_time` plus `late`.
- `switch_records` maps each onset span ID to its `status` and `delay_ms`. Missed and untimed switches have null delay. When the arm supplies no language field, both values are null.
- `false_switches` counts entries into a wrong language on clear spans, including a third language at a marked switch. The first wrong choice counts once. Repeating it across speakers or abstentions adds no new event. On a switch with no previous decision, `switch_from` supplies the previous language. `false_per_hour` divides by the union of clear intervals per meeting, counting concurrent channels once. Use `pl_only` for meetings containing only Polish and optional silence. Compare at similar coverage.
- `full` sums per-span word edit distances over all scored references. `wer` divides total errors by total reference words. Tokens use NFC, case folding, whitespace boundaries and alphanumeric characters. Empty predictions incur deletions. Missing references and unavailable predictions have separate counts. For AUTO, read the `first_reply` group's `full` scores for exact transcripts (`exact` / `scored`) and dropped replies (`omissions`).
- `first_3s` scores the first 3000 ms of each marked change across both channels by word onset. It includes later changes within the window, so overlapping windows contribute once per switch. For a direction-specific comparison, `first_3s_target` selects rows in the target language and ends at the earlier of 3000 ms or the next strictly later marked onset. Simultaneous switches share this cutoff.
- A partially intersected nonempty row needs timing on both sides. Check `scored` / `rows`, `partial_unscored` / `partial` and `unscored_words` before comparing variants. The latter counts only known reference words with no usable prediction. Avoid drawing conclusions from different subsets.
