# Optional tests and meeting replays

[Developer guide](DEVELOPMENT.md#test-a-change) · [Speech](#speech-and-devices) · [Speakers](#speaker-attribution) · [Corrections](#transcript-and-note-quality) · [Providers](#providers-and-live-analysis)

The [standard suite](DEVELOPMENT.md#test-a-change) runs without these recordings. The dated examples below refer to local test recordings outside the repository. A test can expect specific words, timings or speakers. The examples identify the fixtures so someone with access can reproduce the comparison.

Some checks use configured accounts, send speech or text to a provider, consume credits or print excerpts. The individual recipes describe those effects.

## Speech and devices

For a short Windows output recording, set `MINUTA_TEST_HOME` to a directory containing the Whisper runtime and run `cargo test --locked --release record_and_resume_loopback -- --ignored`.

| Command | What it exercises |
| --- | --- |
| `./tests/speech.ps1` | Generates a Polish speech sample with Windows SAPI and transcribes it locally. Install a Polish voice and prepare Whisper first. |
| `./tests/voices.ps1 -HomeDir ./dist` | Replays alternating UK and US English SAPI voices at real speed through Whisper and local speaker detection. Prepare both runtimes in the same folder using `./whisper.ps1` and `./pyannote.ps1`. See [local speaker detection](SETUP.md#local-speaker-detection-experimental). |
| `cargo test --locked --release updates::tests::public_release -- --ignored --nocapture` | Downloads the latest public GitHub EXE and checks its metadata and SHA-256 without installing it. |

For the 19:52 Polish recording, set `MINUTA_BOUNDARY_DIR` to the meeting directory and `MINUTA_TEST_HOME` to the folder containing Cohere. Run `cargo test --locked --release --bin minuta polish_boundary_replay -- --ignored`. It replays the computer channel locally, checks the two phrases crossing eight-second boundaries and verifies that the audio spans do not overlap.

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

To compare full Astra Live updates with **Update only what changed**, set `MINUTA_SUSHI_DIR` to a saved meeting folder. You can instead set `MINUTA_LIVE_MEETING` to the meeting ID and `MINUTA_PROFILE_ROOT` to the meetings directory. Run `cargo test --locked --release --bin minuta astra_live_delta_sushi_replay -- --ignored --nocapture` twice, first with `MINUTA_ASTRA_DELTA=0`, then with `MINUTA_ASTRA_DELTA=1`. Each run sends the meeting's speech and captions to OpenAI and uses Codex ChatGPT quota. It works on a temporary copy without earlier corrections, topics, notes, meeting title or meeting context, and fails if the original folder changes. Requests take their real time and silence between them is skipped. The output lists Stop wait, busy share, tool calls, topics, questions, tokens, API-equivalent cost and a note excerpt. Set `MINUTA_REPLAY_MS` to stop after that many milliseconds of the recording. The same `MINUTA_ASTRA_DELTA` variable overrides the saved setting in the app. To check only that the installed Codex accepts the tools, run `delta_tools_are_accepted_by_the_installed_codex` with `--ignored`. It opens a thread without sending meeting content or using quota.

To replay a meeting through [Astra Agent](MEETING_TOOLS.md#astra-agent), set `MINUTA_LIVE_MEETING` and `MINUTA_PROFILE_ROOT` as above and run `cargo test --locked --release --bin minuta astra_agent_replay -- --ignored --nocapture`. This sends the captions to OpenAI and uses Codex ChatGPT quota. `MINUTA_AGENT_AUDIO` is `ephemeral` by default, which also sends speech clips, or `off`. `MINUTA_AGENT_WEB_SEARCH` is `disabled` by default, `cached` or `live`. `MINUTA_AGENT_CONTEXT_DIR` sets the context folder. Without it the thread starts in an empty folder, because the copied meeting folder already holds the whole transcript and the agent could read ahead. `MINUTA_REPLAY_MS` works as above.

The run works on a clean copy and fails if the original folder changes. The Codex thread stays in Codex Desktop and the copy stays in the temporary folder because the thread refers to its files. Remove both yourself when you no longer need them. Besides the values listed above, the output gives the thread ID, the history file with its size and entry counts, and the time spent after the note was saved. The test fails if the history contains audio.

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
