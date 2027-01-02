# Optional tests and meeting replays

[Developer guide](DEVELOPMENT.md#test-a-change) · [Speech](#speech-and-devices) · [Speakers](#speaker-attribution) · [Corrections](#transcript-and-note-quality) · [Providers](#providers-and-live-analysis)

The [standard suite](DEVELOPMENT.md#test-a-change) runs without these recordings. The dated examples below refer to local test recordings outside the repository. A test can expect specific words, timings or speakers. The examples identify the fixtures so someone with access can reproduce the comparison.

Some checks use configured accounts, send speech or text to a provider, consume credits or print excerpts. The individual recipes describe those effects.

## Speech and devices

Use the [local bilingual replay](BILINGUAL.md) to compare Polish and English switches, first replies, fixed-duration crops and whole meetings against Cohere AUTO. It includes a Windows speech sample and a model-free scoring test.

For a short Windows output recording, set `MINUTA_TEST_HOME` to a directory containing the Whisper runtime and run `cargo test --locked --release record_and_resume_loopback -- --ignored`. To see how soon capture starts and when Cohere becomes ready, point `MINUTA_TEST_HOME` to a folder containing the Cohere runtime and run `cargo test --locked --release capture_starts_before_the_local_model -- --ignored --nocapture`. It makes three short recordings of the default output and deletes them.

| Command | What it exercises |
| --- | --- |
| `./tests/speech.ps1` | Generates a Polish speech sample with Windows SAPI and transcribes it locally. Install a Polish voice and prepare Whisper first. |
| `./tests/voices.ps1 -HomeDir ./dist` | Replays alternating UK and US English SAPI voices at real speed through Whisper and local speaker detection. Prepare both runtimes in the same folder using `./whisper.ps1` and `./pyannote.ps1`. See [local speaker detection](SETUP.md#local-speaker-detection-experimental). |
| `cargo test --locked --release updates::tests::public_release -- --ignored --nocapture` | Downloads the latest public GitHub EXE and checks its metadata and SHA-256 without installing it. |

For the 19:52 Polish recording, set `MINUTA_BOUNDARY_DIR` to the meeting directory and `MINUTA_TEST_HOME` to the folder containing Cohere. Run `cargo test --locked --release --bin minuta polish_boundary_replay -- --ignored`. It replays the computer channel locally, checks the two phrases crossing eight-second boundaries and verifies that the audio spans do not overlap.

For another recording, set `MINUTA_BOUNDARY_EXPECTED` to a local UTF-8 text file containing the expected raw words from the computer channel through the first 204 seconds. This replaces the recording-specific phrase checks with a comparison of every word in order, ignoring case and punctuation. A mismatch reports a count or position without printing the transcript.

The optional `home_office_echo_replay` test reads the December 29 dual-channel Minuta test from `MINUTA_FLOW_DIR` with Cohere installed under `MINUTA_TEST_HOME`. It checks microphone turn starts against commentary, isolated clicks and reflected playback. `single_astra_audio_replay` sends a synthetic mono 24 kHz PCM16 WAV from `MINUTA_ASTRA_WAV` through the local Codex plan. `explicit_topic_route_replay` sends a synthetic Polish command and three topic titles using the personal ChatGPT plan in `MINUTA_PROFILE_ROOT` (the meetings directory).

Other ignored tests have their own prerequisites, including provider credentials or a local meeting archive. Check the individual test before running it.

To time local account checks, audio enumeration and meeting metadata reads separately, set `MINUTA_TEST_MEETINGS` to the directory containing the meeting folders, and `MINUTA_TEST_HOME` to the Minuta installation folder. Run `cargo test --locked --release profile_startup -- --ignored --nocapture`. Compare with the [application log](DEVELOPMENT.md#diagnostics) for elapsed startup times including window creation.

## Speaker attribution

For the local Nemotron and WhisperX checks, run `./speakers.ps1` then set `MINUTA_TEST_HOME` to the absolute path of `dist`. Set `MINUTA_SPEAKER_AUDIO` to the December 28 three-speaker recording's stereo `audio.flac`. Set `MINUTA_SPEAKER_MEETINGS` to a semicolon-separated list of saved meeting directories. Set `MINUTA_LIVE_MEETING` to the directory of the two- or three-speaker December 28 recording. Run `cargo test --locked --release --bin minuta nemotron_ -- --ignored --nocapture --test-threads=1`. The tests cover local packet streaming, live splits, late identities, export and undo. The original source turns stay aligned by ID, with within-turn changes stored in `turns.json`.

To check the other recording, change `MINUTA_LIVE_MEETING` and run `cargo test --locked --release --bin minuta nemotron_before_stop -- --ignored --nocapture`. This replays computer audio at wall-clock speed using saved raw transcription events. It supplies test names through a delayed Teams entry and manual voice assignments, then verifies the saved splits and final-note input on a disposable copy.

Set `MINUTA_PRELOAD=1` for the same replay with the startup worker ready before the first packet. Compare scheduling time, background load time and the first split delay with a cold run.

For the December 29 two-speaker recording, run the same `nemotron_before_stop` replay with its meeting directory. It checks the speaker of the entire 00:21 question and both neighboring turns during recording and after Stop, including export and final-note input.

For the December 29 Polish commentary, set `MINUTA_LIVE_MEETING` and `MINUTA_COMMENTARY` to its saved meeting directory. With the local WeSpeaker weights installed, run the same live replay and `cargo test --locked --release --bin minuta commentary_speaker_replay -- --ignored --nocapture` for the final pass. Both simulate changes in memory or a disposable copy. The separate `contextual_audio_replay` test uses the personal OpenAI profile for a paid audio check and text review, and prints the preview locally.

## Transcript and note quality

Run `cargo test --locked --release multilingual_model_replay -- --ignored --nocapture` with `MINUTA_FIXTURES` set to the parent of the December 20 recordings. The opt-in check sends selected M1, M3, M4 and M5 excerpts plus synthetic German and Czech cases to the personal OpenAI and Gemini profiles and incurs usage charges. M1 supplies the archived spelling repair as context to test vocabulary classification. M5 (22:34) checks early observations during playback and two unrelated remarks that previously dismissed hints.

For the December 27 monologue, set `MINUTA_MONOLOGUE_DIR` to the saved meeting folder and run `cargo test --locked --release monologue_replay -- --ignored --nocapture`. The test replays the 125 raw transcript turns in 17 batches through the personal OpenAI profile. It checks four speech recognition repairs, a genuine English term and the answer to an earlier question. It uses the configured plan or API billing and prints excerpts locally. The saved meeting stays unchanged.

For the December 28 recording, set `MINUTA_BATTERY_DIR` to the saved meeting folder and run `cargo test --locked --release battery_replay -- --ignored --nocapture`. The test replays 146 raw turns in 18 batches through the personal OpenAI profile, then sends flagged clips for paid transcription. It checks topic evidence, measurement repairs and the archived duplicate-word correction in memory. It prints excerpts locally and leaves the saved meeting unchanged.

For the December 28 talk about Byzantine Christmas, set `MINUTA_CEREMONIES_DIR` to the saved meeting folder and run `cargo test --locked --release ceremonies_replay -- --ignored --nocapture`. The test uses the recorded live request boundaries, personal OpenAI analysis and paid clip repair. It checks the transcript, topic titles, factual claims, generated notes and the cost block upgrade in memory. It prints excerpts locally and leaves the recording and saved files unchanged.

For the December 28 Polish vehicle review, set `MINUTA_REVIEW_DIR` to a copy of the saved meeting and `MINUTA_PROFILE_ROOT` to the original meetings root. Run `cargo test --locked --release polish_live_review -- --ignored --nocapture` to replay the raw turns at the recorded analysis boundaries, check selected clips in the background and regenerate the note in memory. The timer starts after the last live analysis response. The shorter `polish_repair_replay` test starts from the pre-repair snapshot and uses the original changed turn IDs as targets. Both use the personal OpenAI profile, incur paid transcription usage and print excerpts locally.

Use the same folder with `cargo test --locked --release ceremonies_clips -- --ignored --nocapture` to check paid clip repair directly against the archived recognition errors and live text edits.

### Astra

Run `cargo test --locked --release --bin minuta astra_` for local checks including Codex protocol fixtures and a loopback Files and Responses API fixture. With `MINUTA_COMMENTARY` set as above, `cargo test --locked --release --bin minuta astra_stop_replay -- --ignored --nocapture` reconstructs the pre-edit turns in a temporary meeting, uploads the speech using the personal OpenAI API key and incurs Astra charges. It checks billing, file deletion, export, original recognition and Undo. Set `MINUTA_ASTRA_RESULT` to a new private Markdown path to keep the test export. The replay simulates the live cost and prints the transcript locally.

To replay through the local Codex ChatGPT login, use `cargo test --locked --release --bin minuta astra_codex_stop_replay -- --ignored --nocapture`. This sends audio to OpenAI and uses Codex plan quota. Run the compiled test binary with `--ignored --exact quality::astra::tests::astra_codex_unavailable_replay` and a process-local PATH containing just the Windows system directory to verify the warning, unchanged transcript and absence of an Astra charge when Codex is missing.

To test live Astra corrections with the same recording, run `cargo test --locked --release --bin minuta rolling_astra_replay -- --ignored --nocapture`. This uses Codex ChatGPT quota. The fixture plays audio.flac at recording speed with saved raw turns and speaker labels, then checks the Stop pass, original text and billing. Use a single segment over 30 seconds with completed turns near the start. GPT Live, local speaker recognition and hint generation are not rerun.

To compare full Astra Live updates with **Delta updates + resegment**, set `MINUTA_SUSHI_DIR` to a saved meeting folder. You can instead set `MINUTA_LIVE_MEETING` to the meeting ID and `MINUTA_PROFILE_ROOT` to the meetings directory. Run `cargo test --locked --release --bin minuta astra_live_delta_sushi_replay -- --ignored --nocapture` twice, first with `MINUTA_ASTRA_DELTA=0`, then with `MINUTA_ASTRA_DELTA=1`. Each run sends the meeting's speech and captions to OpenAI and uses Codex ChatGPT quota. It works on a temporary copy without earlier corrections, topics, notes, meeting title or meeting context, and fails if the original folder changes. Requests take their real time and silence between them is skipped. The output lists Stop wait, busy share, tool calls, topics, questions, tokens, API-equivalent cost and a note excerpt. Set `MINUTA_REPLAY_MS` to stop after that many milliseconds of the recording. The same `MINUTA_ASTRA_DELTA` variable overrides the saved setting in the app. To check only that the installed Codex accepts the tools, run `delta_tools_are_accepted_by_the_installed_codex` with `--ignored`. It opens a thread without sending meeting content or using quota.

To replay a meeting through [Astra Agent](MEETING_TOOLS.md#astra-agent), set `MINUTA_LIVE_MEETING` and `MINUTA_PROFILE_ROOT` as above and run `cargo test --locked --release --bin minuta astra_agent_replay -- --ignored --nocapture`. This sends the captions to OpenAI and uses Codex ChatGPT quota. Set `MINUTA_AGENT_AUDIO` to `ephemeral` (default, separate audio session), `off` (text only) or `single` (one session receives captions and clips and does everything). Set `MINUTA_AGENT_PERSIST` to `1` (default) to save the thread or `0` for a temporary session. `MINUTA_AGENT_WEB_SEARCH` is `disabled` by default, `cached` or `live`. `MINUTA_AGENT_CONTEXT_DIR` sets the context folder. Without it the thread starts in an empty folder, because the copied meeting folder already holds the whole transcript and the agent could read ahead. For the same reason the run refuses a context folder that contains the source or copied meeting folder, or lies inside one. `MINUTA_REPLAY_MS` works as above.

The run works on a clean copy and fails if the original folder changes. It always starts a new Codex thread, even if the source meeting is linked to one. The meeting copy stays in the temporary folder. With persistence enabled the thread also stays in Codex Desktop. Besides the values listed above, the output gives the time spent in live updates and in any lane, including orientation and audio corrections, and the time spent after the note was saved. For saved threads it prints the thread ID, history size in bytes and entry counts. A thread saved with `single` must contain the clips it received. Audio in the history fails the test in the other modes.

### Real-time Astra Agent comparison

Set `MINUTA_REPLAY_DIR` to a **new private directory** under an existing folder to replay at wall-clock speed, including idle time. Without it the faster replay still skips silence. Each run creates a fresh thread and keeps its own meeting copy, event log and summary. The source recording, derived meeting, hints and edit text can contain private material. The runs use Codex plan quota and send eligible speech and captions to OpenAI.

Use the same recording, build, account, empty context, search, persistence and limit for each arm. A single recording with unique turn IDs and ordered caption ends makes timing and audio coverage comparable. Only the latest recording in a resumed meeting supplies clips. In a separate PowerShell process for each run, set `MINUTA_LIVE_MEETING` to the absolute source directory. Leave `MINUTA_SUSHI_DIR` unset because it takes precedence.

| Arm | `MINUTA_AGENT_AUDIO` | `MINUTA_AGENT_ADAPTIVE` |
| --- | --- | --- |
| A, separate audio editor | `ephemeral` | `0` |
| B, normal single session | `single` | `0` |
| C, experimental single session | `single` | `1` |

This example stores a temporary thread's replay evidence under an existing private `_scratch` folder. Choose the arm using the table above.

```powershell
$env:MINUTA_AGENT_PERSIST = '0'
$env:MINUTA_AGENT_WEB_SEARCH = 'disabled'
$env:MINUTA_REPLAY_ACTIVITY = 'cloud'
$env:MINUTA_REPLAY_DIR = Join-Path (Resolve-Path _scratch) ([guid]::NewGuid())
cargo test --locked --release --bin minuta astra_agent_replay -- --ignored --nocapture
```

Default Fast cadence batches passive speech for up to eight seconds in A and B. Model service tier is a separate setting. Captions arrive in archive order one second after speech ends, clamped to Stop. This models recognition timing. It does not rerun recognition or speaker identification. Separate directories allow concurrent runs, though serial runs reduce quota contention.

Use the same `MINUTA_REPLAY_ACTIVITY` for all three arms. Measured modes use the computer channel of the saved 24 kHz stereo WAV or FLAC and reveal detector decisions at 50 ms packet boundaries. Check `config.activity`, `config.activity_packets`, `config.speech_packets`, `injections_accepted` and `injections_refused` in the summary.

- `cloud` mirrors GPT Live transcription with adaptive detection enabled. Only C observes computer speech locally, independently of transcription. A and B retain their normal cloud timing without an activity signal.
- `local` supplies the Cohere detector's packet timing to all arms. Recognition latency and decoded sentence carry at eight-second boundaries are not simulated.
- `absent` (default) supplies no activity data and exercises C's immediate fallback.

With measured activity, C treats 750 ms of continuous silence after the last voiced packet as the end of speech. Short gaps between words keep collection open. The first voiced packet takes effect immediately. Urgent requests, Stop and loss of activity data bypass collection. The `speech_packets` count includes only packets classified as speech.

In the app, set `MINUTA_AGENT_ADAPTIVE=1` for the process and start a recording with **1-session audio** to try C. It runs without a passive batching timer. Each accepted live reply can ask Minuta to collect ongoing remote narration. While speech continues and the thread is idle, Minuta sends up to two eligible clips via [thread/inject_items](https://developers.openai.com/codex/app-server/#inject-items-into-a-thread). The clips enter thread history. The next update reviews them together with their captions. A speech boundary, local contribution, question, explicit request, ready batch or Stop can trigger that update. Missing activity data or refused injection falls back to regular turns. During generation new arrivals accumulate locally. Urgent requests can steer the running turn. Injecting into a busy turn can produce an extra reply. The experiment keeps the same Astra model and applies the configured compaction threshold within the thread. Ordinary live replies put hints first and omit private-command and summary fields. Questions, commands and the final note keep their full schema.

Read `summary.json` alongside `events.jsonl`. Times are milliseconds from recording start. `meeting` is relative to the run directory.

Single-session threads and the separate audio editor renew between turns before the next batch would exceed 57,600,000 decoded WAV bytes (about 1,200 seconds). Priority work can defer renewal up to 62,400,000 bytes. A saved meeting thread also renews. The meeting then links to its successor. The meeting thread renews in every audio mode once its context exceeds 200,000 tokens, or 235,000 for priority work. A new thread that starts close to that limit first has to grow by 50,000 tokens. For a short rehearsal set `MINUTA_REPLAY_AUDIO_BUDGET_SECONDS=60` in the ignored replay test. Leave it unset for normal measurements.

Check `audio_budget_bytes`, `audio_hard_limit_bytes` and `audio_budget_overridden` in the initial `config` event and in `summary.json` under `config`. A 60-second rehearsal reports 2,880,000 and 3,120,000 bytes with the override set, even if the run has no renewal.

The `rotated` event links `previous_thread` to `thread` after a successful renewal. Compare `audio_bytes` plus `next_bytes` with `budget_bytes` and `hard_bytes`, or `context_tokens` with `context_budget` when the reason is `context_budget` or `context_hard_limit`. Check the reason, renewal time (`elapsed_ms`) and time to the next accepted update. For single-session runs, `audio_rotations` and `unexpected_thread_changes` separate planned renewals from other changes such as outage recovery.

- Compare `live_ms` with `config.duration_ms`, and inspect `max_arrival_delay_ms`. `stop_ms` ends at note save. `handover_ms` follows it.
- Each second, `sample` reports pending count and oldest age since actual caption arrival. Compare the live p50, p95 and maximum for `board`, `audio` and `note` across `quarters[0]` through `quarters[3]`. Empty queues count as zero. The Stop drain is separate. A note review can leave sections unchanged. Partial and rejected note updates stay outstanding.
- Match `caption.id` and `end_ms` to acknowledged `start.batch.audio` or `inject.audio`, then to `accepted.audio`. Check `missing_clips`, `unexpected_clips`, `duplicate_clips`, `recovered_clips` and each queue's `remaining` and `retired` IDs. Hiding a caption retires pending work without erasing missing delivery. Acknowledgment records receipt by Codex. Only a later valid update counts as acceptance. An ambiguous transport failure can leave delivery uncertain.
- Match the first relevant visible `hint` and each `edit` against independently marked speech timestamps. `first_hint_ms` measures visibility only. Check accuracy, unsupported suggestions, decisions, owners, timestamps and all three note layers in the copy.
- When a final turn is needed, `pre_final_note` captures the private working Markdown after the audio drain. Compare it with the saved note. Group `operation` events by task, turn, field and layer to see the applied edit sizes and receipt statuses. `json_bytes` measures compact JSON for the parsed operation, including its keys. `markdown_bytes` measures only the UTF-8 body. Neither is a token count.
- Sum costs across tasks including orientation, corrections, retries and final updates. `api_equivalent_usd` estimates the reported usage at API rates. `missing_costs_by_task` counts unmetered or unpriced turns. `cost_partial` also flags possible gaps in interrupted or unfinished turns and compaction charges that Codex does not report separately. Check `interrupted_by_task`, `compactions_by_task`, failed starts and ends before calculating savings. Per-response `usage` records include cached input, output, reasoning and estimated context size. Codex reports no separate cache-write charge here.

## Providers and live analysis

Some comparisons below exercise the earlier separate paths for hints and topics. For current behavior, compare the live meeting events with [the selected analysis mode](MEETING_TOOLS.md#control-when-suggestions-appear).

To check discovery, set `MINUTA_CATALOG_PROFILE` to `personal` or `work` and `MINUTA_CATALOG_SERVICE` to `openai`, `gemini` or `claude`. Run `cargo test --locked --release configured_catalog -- --ignored --nocapture`. The `configured_transcription_sessions` test uses the same profile to open each listed OpenAI transcription session and closes it before sending audio.

To measure live hints with synthetic Polish speech, set `MINUTA_SYNTHETIC_DIR` to a folder containing `scenario_normal.wav`, `scenario_swapped.wav` and `ground_truth.json` with event timings. Run `cargo test --locked --release polish_hint_replay -- --ignored --nocapture`. This sends both stereo fixtures through dual OpenAI transcription sessions and uses the personal profile for live analysis and hints. It incurs API charges. The test prints synthetic captions, visible hints and end-of-question latency. Set `MINUTA_REPLAY_HINT_MODEL=gpt-6.1-terra` to measure shared-model caching against the board. The default `gpt-6-luna` exercises the separate-model path.

To compare hint models, set `MINUTA_HINT_REPLAY` to a saved single-session meeting folder with sequential turn IDs and run `cargo test --locked --release saved_hint_comparison -- --ignored --nocapture`. This sends completed transcript prefixes to the personal OpenAI and Gemini accounts and incurs API charges. It regenerates one shared board at recorded hint request boundaries and prints suggested text, model latency and hint costs. Compare these with the original history in `topics.json`. This approximates live behavior because interim captions, concurrent analysis, UI interactions and live connections are absent.

For the shared WebSocket path, use the same `MINUTA_HINT_REPLAY` folder with `cargo test --locked --release saved_socket_replay -- --ignored --nocapture`. This uses the personal OpenAI profile for both lanes and incurs API charges. It reports fork hits, input tokens, cached tokens and hint costs. The 22:34 M5 recording has 59 hint boundaries. Compare weighted cache rates (`cached / input`) with `costs.json`. The replay serializes requests and uses completed turns, so timings and cache rates can differ from live capture.

Set `MINUTA_COMMENTARY_DIR` to the December 20 dual-channel regression recording (M4) and run `cargo test --locked --release commentary_recording_replay -- --ignored` to replay participant evidence with synthetic board and hint responses locally. The same fixture supports `repair_dump_replay` and `playback_gate_replay`. For `cohere_echo_replay`, prepare `./cohere.ps1` with PowerShell 7 and uv, set `MINUTA_TEST_HOME` to the absolute `dist` path, and use the same flags plus `--nocapture`. This replays both channels locally at real speed from 128 to 202 seconds. It checks live previews, finalization and absence of microphone turns in the playback-only interval. Set `MINUTA_ATTRIBUTION_DIR` to M1 and `MINUTA_TEST_HOME` to the speaker runtime installation folder to run `full_track_attribution_replay` with the same flags.

To check the combined Topics and Hints workflow and two private questions, set `MINUTA_STREAM_MODEL` to a Claude or Gemini model ID and run `cargo test --locked --release --bin minuta provider_stream_replay -- --ignored --nocapture`. The test uses five paid requests on the personal profile with synthetic meeting content. It compares streamed and completed text, applies board updates and prints timing and token counts. Use `claude-haiku-5-5`, `gemini-4-helium` and `gemini-3.6-flash` to cover Claude prompt caching, Gemini implicit reuse and Gemini explicit caching. Implicit hits can vary between runs.

The opt-in `gemini_cache_replay` sends the M4 transcript through the personal Gemini profile and incurs API charges. It uses Gemini 3.5 Flash by default. Override with `MINUTA_CACHE_MODEL` and optionally set `MINUTA_CACHE_HISTORY` to another meeting folder to prepend its transcript. Use `--ignored --nocapture` to see token counts. Implicit caching can miss even with a stable prefix.

To replay only the local turn detector, set `MINUTA_REPLAY_WAV` to a stereo 24 kHz Minuta WAV or FLAC recording and run `cargo test --locked --release gemini::tests::replay_boundaries -- --ignored --nocapture`. The output gives counts and durations. For a live Gemini test, `gemini::tests::synthetic_stream` sends up to 27.5 seconds of a generated 24 kHz mono PCM16 speech fixture (`MINUTA_SYNTHETIC_WAV`) using the personal Gemini profile. Set `MINUTA_SYNTHETIC_MODEL` to `gemini-transcribe-live-1` or `gemini-3.5-transcribe-live`. This test uses the API and can incur charges.
