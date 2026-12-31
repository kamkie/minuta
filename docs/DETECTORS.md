# Local language detector replay

Run from the repository root on Windows x64 with Python 3.13. This experiment runs separately from Minuta. It reads a [bilingual fixture](../tests/bilingual.py) and writes a new local JSON file. Use pseudonymous IDs. Keep audio, transcripts, score caches and per-meeting diagnostics under ignored `_scratch`. The replay needs no network or credentials.

## Prepare a candidate

Both workers use the Python environment from [cohere.ps1](../cohere.ps1) with NumPy 2.4.3. Stage only the chosen candidate under `$assets`. [The worker](../tests/detector_native.py) checks SHA-256 before loading. The JSON records runtime and weight digests, Python, CPU, thread count, platform and actual label order. Both models run on CPU with two threads by default.

* **tiny** uses the uncompressed [Tinylid weights](https://huggingface.co/TelegramMessenger/TinyASR/blob/0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239/models/tinylid.bin.gz) as `tinyasr/bin/tinylid.bin` and [TinyASR 0.1.0 at c2e03f2](https://github.com/dkaraush/tinyasr/tree/c2e03f26442ab2e4b9e14c3919a85eede2f86d84) as `tinyasr/bin/tinyasr.dll`. Build from that source with `cargo rustc --release --lib --features c-api --crate-type cdylib` (reference rustc 1.100.1, x86_64-pc-windows-msvc). For a different local build, pass its independently recorded lowercase SHA-256 via `--tiny-dll-sha256`. Fast mode scores 79 classes including `other` (PL index 54, EN 16).
* **ecapa** uses [SpeechBrain VoxLingua107 F16 at e59f0f3](https://huggingface.co/handy-computer/lang-id-voxlingua107-ecapa-gguf/tree/e59f0f3847e77723b7d58447ef9456fa0c7e9436) as `ecapa/lang-id-voxlingua107-ecapa-F16.gguf` with transcribe.cpp 0.6.0 from the Cohere installation. It scores 107 classes (PL index 73, EN 20).

## Collect scores

```powershell
$assets = '_scratch/lid/assets'
$fixture = '_scratch/lid/fixture.json'
python -I -B tests/detector_tests.py
python -I -B tests/detectors.py $fixture _scratch/lid/off.json
python -I -B tests/detectors.py $fixture _scratch/lid/tiny.json --backend tiny --assets $assets
python -I -B tests/detectors.py $fixture _scratch/lid/ecapa.json --backend ecapa --assets $assets
```

The default split is `tune`. Use `--split eval` with frozen settings for held-out measurements. The fixture digest covers the entire fixture so comparisons can use the shared scorer. Only the selected split goes to inference and to the embedded reports. Use `--home PATH` for an installation other than `dist`.

Each detector gets the same mono 16 kHz PCM16 converted by the replay before Cohere padding. Clips under ECAPA's 500 ms minimum, annotated silence, zero samples, muted commands and private dictation are skipped. The last two are marked by boolean fields or tags `muted`, `command`, `private_dictation`. A private meeting can still run locally. Neither detector trims or applies its own VAD. Use speech boundaries from the fixture.

* Default scoring runs once per finalized span. `--sliding` uses trailing windows up to 2 s every 500 ms plus the exact end, confined to each span. One row per window retains the original scores in label order, mass outside PL/EN and three argmax choices. The reduced sets use unchanged probabilities without folding related languages. The embedded comparison uses the final window only. Unsupported labels such as `other` become abstentions in v1 predictions.
* The meeting clock advances to window end plus actual inference and pipe time, including earlier serial work on either channel. A score over 500 ms late is marked stale and excluded from timed decisions. The cache keeps every completed probability vector. Paced runs skip work already 500 ms old at dispatch. Offline runs still score those windows for paired accuracy, without assigning a `ready_ms` or advancing the simulated worker clock. A two-second pipe watchdog ends a stuck detector. A missing asset, invalid label set or failed worker records a failure, leaves remaining eligible windows unavailable and exits nonzero after writing the file. Check status counts before comparing coverage.
* `settings` separates cold startup, CPU and peak detector process working set (bytes). `summary` gives first inference, warm nearest-rank percentiles by duration bucket, and detector CPU milliseconds after startup per minute of fixture audio. Each channel contributes once, including short and silent spans, regardless of window overlap. The Python driver and caption processes are outside that CPU measurement.

Use the offline replay for paired accuracy. Its coverage and switch delays are serial-queue estimates. After a stall it can process windows that the bounded worker would drop, so later windows may appear late, especially in sliding mode. Use `--load` for paced coverage with one active and one pending request.

## Measure contention

Install [speaker detection](../speakers.ps1) as well. Choose one continuous meeting with both channels, system audio and enough turns over one second for previews. Allow thirteen times its elapsed duration plus worker startups. Choose a fresh output directory.

```powershell
python -I -B tests/detector_pacing.py $fixture _scratch/lid/load-1 --assets $assets
python -I -B tests/detector_pacing.py --summarize _scratch/lid/load-1
```

Discard the initial disabled warm-up. The driver brackets Tiny whole, Tiny sliding, ECAPA whole and ECAPA sliding with disabled runs before and after. It repeats that bracket with the four candidates in reverse order. Each invocation starts fresh processes. `summary.json` reports both directions separately. For preview and final latency, compare each candidate p95 to both disabled p95s. Mark the phase inconclusive if the disabled values differ by at least 50 ms or the result crosses the 100 ms added-latency limit depending on the baseline. Compare Stop against both baselines with a 1,000 ms budget. Require consistent results across directions before drawing conclusions.

`--load` paces the actual AUTO worker (four threads, CPU or Vulkan reported per meeting) and Nemotron (up to eight CPU threads) independently of a detector with one running and one queued request. It sends growing one-second preview prefixes and exact finalized spans. All variants send 50 ms system packets throughout the timeline, filling partial packets, excluded ranges and gaps with zeros.

The replay requests Smart Turn on every final. Production requests it on finals after a pause. The replay sends every scheduled preview, while production coalesces previews under load. A slow CPU can therefore build an artificial queue here. The live WhisperX turn worker is absent. Silent gap packets keep the speaker clock running but do not reproduce the missing room audio.

The driver continues after a detector error when the result records the failure and includes the completed control. Inspect the reported failure even if subsequent trials succeed. A failed disabled control or missing result stops the run. Use `--summarize` to print the comparison again from a complete directory without inference.

Read `summary.workload` beside CPU cost. Interpret overhead only when at least 90% of eligible windows **and** at least 90% of eligible finals were scored within 500 ms. Include dropped and expired work in the denominators. Otherwise report insufficient detector work, even if the remaining requests were fast.

Match fixture digests, splits, worker backends, packet counts and both output hashes against off. Investigate any mismatch before interpreting latency. Report p50/p95 preview and final response time from scheduled input availability including queuing, dropped and stale counts, and each meeting's delay from last span end until the workers finish. `control_stop_ms` and `detector_stop_ms` separate caption and speaker drain from observer drain. These are fixed-span worker measurements. They omit the desktop scheduler, preview agreement, UI rendering and note generation.
