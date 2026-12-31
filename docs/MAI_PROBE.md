# MAI 2.5 after-Stop experiment

This is a partial experiment for [#119](https://github.com/kamkie/minuta/issues/119).
It runs outside Minuta. The app, its credentials, Astra, notes and defaults stay unchanged.

## Offline check

```powershell
python -I -B tests/mai_review.py
```

The tests use in-memory PCM markers and stub HTTP responses. The paired CLI test also
runs when [#114](https://github.com/kamkie/minuta/issues/114)'s `tests/bilingual.py` is
present. Both scripts accept `--replay PATH` to use that Python module from a sibling checkout.
The paired test uses scripted first-pass, Astra and MAI transcripts. Its error counts
check the scorer wiring and say nothing about recognition quality.

## Contract checked 2026-12-31

The [OpenRouter STT guide](https://openrouter.ai/docs/guides/overview/multimodal/stt)
describes JSON POST to `/api/v1/audio/transcriptions`. Send bare base64 WAV in
`input_audio.data`, `input_audio.format = "wav"`, `response_format = "verbose_json"`
and `timestamp_granularities = ["word", "segment"]`. Omit `language` for mixed speech.
The [STT catalog](https://openrouter.ai/api/v1/audio/transcriptions/models/microsoft/mai-transcribe-2.5)
lists Azure and a generic `diarize` boolean. The probe follows the
[MAI 2.5 model page](https://openrouter.ai/microsoft/mai-transcribe-2.5) and sets
`provider.options.azure.diarization.enabled = true`. The smoke run must confirm
the actual word labels, duration, precision and charges.

Send one unpadded 24 kHz mono PCM16 span per request. At 8 s the serialized JSON is
512,302 bytes. A 600 s Astra window would contain 28.8 MB of raw PCM before encoding.
OpenRouter documents a 25 MB multipart limit and a 60 s upstream processing timeout.
The probe uses a 65 s socket timeout and rejects responses received after 65 s.
The socket timeout applies per blocking operation, so total wall time can exceed it.

## Paired run

Start with a permitted synthetic bilingual exchange in **one** span of a #114 fixture.
Use a separate tune meeting for this smoke check. Prepare the first-pass AUTO result
with the #114 replay. An optional independent Astra control uses the same v1 result
format, fixture digest and complete set of prediction IDs. The probe never calls Astra.

```powershell
python -I -B tests/mai_probe.py _scratch/fixture.json _scratch/auto.json --profile personal --smoke exchange
```

This prints the destination, exact intervals and PCM hashes, duration, estimated USD
at the listed $0.10/audio hour and an `approval` digest. The preview needs no key.
For an opted-in paid run, repeat the command with `--upload-after-stop DIGEST` and
`--output _scratch/mai-smoke.json` using a fresh output path. The probe reads only
the selected process variable, `MINUTA_OPENROUTER_PERSONAL` or `MINUTA_OPENROUTER_WORK`.
Changing the profile, fixture or selected audio invalidates the digest.

For the comparison, omit `--smoke` to select the synthetic eval split and add
`--astra _scratch/astra.json`. Preview the resulting batch first. Use the same
source, channel, time and text reference across all arms. The fixture annotations
establish provenance and exclusions. Mark a private meeting at fixture level with
`private: true`, or mark individual excluded spans with `private`, `muted` or
`manual_edit` flags or tags. Any intersecting window on the channel or source
track is skipped in full. Only explicitly annotated intervals are known to the probe.

Use `--prior _scratch/mai-smoke.json` to exclude previous attempts on the same
fixture, including unresolved ones. Matching spans also exclude overlapping
ranges on the same WAV track under other meeting IDs. Alternatively supply a JSON array of covered
intervals from MAI, Astra or repair with `meeting`, `channel`, `start_ms` and
`end_ms`. The Astra comparison file is an independent experimental arm.
There is no automatic discovery of earlier runs or retry. Reconcile uncertain
charges by generation ID and provider activity before retrying a failed interval.

## Reading the result

- `scores` compares the selected spans with first-pass fallback on failures and
  empty readings. `raw_scores` compares all arms on valid MAI readings, including
  omissions and correct silence. `raw_predictions` contains those readings.
  Blank text counts as an empty reading with an empty, absent or null word
  array. Malformed arrays and nonempty text without word timings stay invalid.
  `accepted_scores` restricts every arm to spans with accepted nonempty readings.
  The complete `predictions` array works with the #114 scorer and keeps unselected rows.
- With `word_support: common`, the #114 helper compares `full`, `first_3s` and
  `first_3s_target` on intersections scorable by every arm. Check `scored` and
  `excluded` before interpreting word errors. For example, a four-second switch
  with untimed AUTO text cannot contribute a three-second score for any arm.
  Older scorers report `word_support: independent`. Their window totals are
  incomparable when coverage differs, and equal counts alone cannot establish
  that the same words were scored.
- Word times are absolute meeting milliseconds. Invalid, overlapping or out-of-cut
  words, inconsistent text and mismatched returned duration retain the first pass.
  Adjacent repeated words with distinct times survive. `local_speakers` holds
  [attempt, speaker] pairs or null alongside the words. Existing identities survive.
  `unrecognized_speakers` lists zero-based word indices with unsupported labels.
  Missing labels and unvalidated cross-request identities leave speaker accuracy unknown.
- Inspect local `attempts[].response` for reported duration, original word times,
  speaker values and provider error code and message. Invalid readings include
  a rejection reason. `dropped_fields` lists unexpected field names, and nested
  values in scalar fields retain a type marker. Non-JSON `response_excerpt` and
  the `raw`, `provider_name` and `provider_code` strings in `error.metadata` keep
  up to 1024 characters after key redaction. These local files can contain
  synthetic transcript text.
- `attempts` records HTTP outcome, elapsed time, generation ID when present and
  reported `usage.seconds` and `usage.cost`. `totals` separates accepted readings,
  changed text, known paid calls and remaining spans. Partial accounting gives
  known subtotals only. Input duration and price estimates cannot establish billing.
  `review_ms` measures the serial batch. It excludes scoring and final notes.
- Ctrl+C during a request stops the batch and leaves that charge uncertain.
  The probe flushes a pending record before each upload and its outcome afterward
  to a local journal beside the report. If the process or scorer fails, use
  `--prior _scratch/mai-smoke.json.attempts.jsonl` with a fresh output path.
  The last complete record for each attempt excludes that span even if its status
  is pending. This resumes coverage only. Keep the earlier journal for charges.
  The original control remains the undo source. Live scheduling, production Undo,
  final-note integration, wrong-speaker word rates and cost per recorded hour
  still require separate evidence before rollout.
