# Contributing to Minuta

[Home](README.md) · [User guide](docs/USER_GUIDE.md) · [Continuous integration](https://github.com/kamkie/minuta/actions/workflows/ci.yml)

## Conversation content

**Never add regexes, phrase blocklists, or language-specific word/stop-word lists operating on spoken conversation content in Rust.** Natural-language classification belongs exclusively in LLM prompts and structured JSON schemas. Rust may enforce only language-agnostic structural invariants such as schema types, recent turn IDs, exact nonempty quotes, lengths, rates and Unicode script families. Parsing document formats, timecodes and model IDs is structural. The Windows test suite runs `conversation_content_is_model_classified` to guard this boundary.

Run `cargo test --locked --release multilingual_model_replay -- --ignored --nocapture` with `MINUTA_FIXTURES` set to the parent of the December 20 recordings. The opt-in check sends selected M1, M3, M4 and M5 excerpts plus synthetic German and Czech cases to the personal OpenAI and Gemini profiles and incurs usage charges. M1 supplies the archived spelling repair as context to test vocabulary classification. M5 (22:34) checks early observations during playback and two unrelated remarks that previously dismissed hints.

For the December 27 monologue, set `MINUTA_MONOLOGUE_DIR` to the saved meeting folder and run `cargo test --locked --release monologue_replay -- --ignored --nocapture`. The test replays the 125 raw transcript turns in 17 batches through the personal OpenAI profile. It checks four speech recognition repairs, a genuine English term and the answer to an earlier question. It uses the configured plan or API billing and prints excerpts locally. The saved meeting stays unchanged.

For the December 28 recording, set `MINUTA_BATTERY_DIR` to the saved meeting folder and run `cargo test --locked --release battery_replay -- --ignored --nocapture`. The test replays 146 raw turns in 18 batches through the personal OpenAI profile, then sends flagged clips for paid transcription. It checks topic evidence, measurement repairs and the archived duplicate-word correction in memory. It prints excerpts locally and leaves the saved meeting unchanged.

For the December 28 talk about Byzantine Christmas, set `MINUTA_CEREMONIES_DIR` to the saved meeting folder and run `cargo test --locked --release ceremonies_replay -- --ignored --nocapture`. The test uses the recorded live request boundaries, personal OpenAI analysis and paid clip repair. It checks the transcript, topic titles, factual claims, generated notes and the cost block upgrade in memory. It prints excerpts locally and leaves the recording and saved files unchanged.

For the December 28 Polish vehicle review, set `MINUTA_REVIEW_DIR` to a copy of the saved meeting and `MINUTA_PROFILE_ROOT` to the original meetings root. Run `cargo test --locked --release polish_live_review -- --ignored --nocapture` to replay the raw turns at the recorded analysis boundaries, check selected clips in the background and regenerate the note in memory. The timer starts after the last live analysis response. The shorter `polish_repair_replay` test starts from the pre-repair snapshot and uses the original changed turn IDs as targets. Both use the personal OpenAI profile, incur paid transcription usage and print excerpts locally.

Use the same folder with `cargo test --locked --release ceremonies_clips -- --ignored --nocapture` to check paid clip repair directly against the archived recognition errors and live text edits.

## Build on Windows

Minuta is a Windows x64 desktop application. The GPUI Kit interface calls the Rust application services directly.

Install Rust stable with the MSVC toolchain, Visual Studio Build Tools with Desktop development with C++ and the Windows SDK, and PowerShell 7.

```powershell
git clone https://github.com/kamkie/minuta.git
Set-Location minuta
rustup component add clippy rustfmt
cargo run --locked
```

Close any running Minuta instance before launching another build.

To build the portable release EXE, run `./prepare.ps1`. The output is `dist/Minuta-<version>.exe`. The script also refreshes `dist/Minuta.exe` when that copy is not running. Use `./prepare.ps1 -WithWhisper` to include the optional local speech runtime and model in `dist/whisper`. [whisper.ps1](whisper.ps1) checks both downloads against pinned SHA-256 values.

### Identify a build

Read the title bar or open Updates. The same version appears in Windows file properties,
the diagnostic log and the portable filename. For example, `0.9.1+3.g12ab34cd56.dirty`
means package 0.9.1, three commits since the nearest release tag, commit `12ab34cd56`,
with local changes to tracked files (staged or unstaged). Run `git show 12ab34cd56`
to inspect the commit. The ID identifies the base commit of a dirty build.

- A clean checkout of the matching `v0.9.1` tag produces `Minuta-0.9.1.exe`.
- A PR or RC package keeps its own prefix, for example `0.9.2-pr54+3.g12ab34cd56`.
  Use `git archive` with a commit to carry its identity into an exported build.
- Without a reachable release tag the version includes just the commit after `+`.
  Without Git or exported metadata it ends in `+unknown`.

The updater compares Cargo package versions. CI builds the PR test merge, so its
commit ID can differ from a portable build made directly from the PR branch.

## Find the relevant code

| Area | Entry points |
| --- | --- |
| Native window, controls and tests | [desktop](src/desktop/) |
| App state, recording lifecycle, commands | [main.rs](src/main.rs) |
| Capture, mixing, speech providers | [audio.rs](src/audio.rs), [live.rs](src/live.rs), [gemini.rs](src/gemini.rs), [whisper.rs](src/whisper.rs) |
| Windows integration | [credentials.rs](src/credentials.rs), [teams.rs](src/teams.rs), [speakers.rs](src/speakers.rs) |
| Transcript review, vocabulary, exports | [quality.rs](src/quality.rs), [discovery.rs](src/discovery.rs), [store.rs](src/store.rs) |
| Model requests, diagnostics, usage and estimates | [notes.rs](src/notes.rs), [diagnostics.rs](src/diagnostics.rs), [costs.rs](src/costs.rs), [pricing.rs](src/pricing.rs) |
| Meeting, tools and preferences | [meeting.rs](src/desktop/meeting.rs), [panels.rs](src/desktop/panels.rs), [preferences.rs](src/desktop/preferences.rs), [settings.rs](src/desktop/settings.rs) |
| Portable updates | [updates.rs](src/updates.rs) |

### Localization and saved meetings

English is the source language. Use `t()` and add a Polish translation in [resources.rs](src/desktop/resources.rs). This file also holds the default prompts and the list of bundled Lucide icons. Keep user text, model output, IDs and protocol values separate from UI labels.

[src/i18n.rs](src/i18n.rs) provides `tr` for native messages and `localized_format!` for checked formatting. The interface locale is independent of the speech settings.

The archive directory remains `%LOCALAPPDATA%\io.github.kamkie.minuta\Spotkania`. The raw transcript uses stable speaker tokens such as `Ja` and `Rozmówcy` to match entries in `quality.json`. The UI and English Markdown export present them as **Me** and **Others**. Existing exports can have Polish or English headings. When changing the export, test edits to both formats, including Windows line endings and user-edited sections.

## Test a change

Run the following commands at the repository root in PowerShell 7.

```powershell
New-Item -ItemType Directory -Force _scratch, target | Out-Null
cargo fmt --all --check
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --locked --release
```

The Rust suite covers native window interactions and includes local WebSocket servers, a synthetic Win32 panel for Teams, archive round trips, and a disposable copy of the running executable for replacement tests. [The native interaction tests](src/desktop/tests.rs) run inside the GPUI test window.

For a short Windows output recording, set `MINUTA_TEST_HOME` to a directory containing the Whisper runtime and run `cargo test --locked --release record_and_resume_loopback -- --ignored`.

### Optional checks

For the local Nemotron and WhisperX checks, run `./speakers.ps1` then set `MINUTA_TEST_HOME` to the absolute path of `dist`. Set `MINUTA_SPEAKER_AUDIO` to the December 28 three-speaker recording's stereo `audio.flac`. Set `MINUTA_SPEAKER_MEETINGS` to a semicolon-separated list of saved meeting directories. Set `MINUTA_LIVE_MEETING` to the directory of the two- or three-speaker December 28 recording. Run `cargo test --locked --release --bin minuta nemotron_ -- --ignored --nocapture --test-threads=1`. The tests cover local packet streaming, live splits, late identities, export and undo. The original source turns stay aligned by ID, with within-turn changes stored in `turns.json`.

To check the other recording, change `MINUTA_LIVE_MEETING` and run `cargo test --locked --release --bin minuta nemotron_before_stop -- --ignored --nocapture`. This replays computer audio at wall-clock speed using saved raw transcription events. It supplies test names through a delayed Teams entry and manual voice assignments, then verifies the saved splits and final-note input on a disposable copy.

Set `MINUTA_PRELOAD=1` for the same replay with the startup worker ready before the first packet. Compare scheduling time, background load time and the first split delay with a cold run.

For the December 29 two-speaker recording, run the same `nemotron_before_stop` replay with its meeting directory. It checks the speaker of the entire 00:21 question and both neighboring turns during recording and after Stop, including export and final-note input.

For the December 29 Polish commentary, set `MINUTA_LIVE_MEETING` and `MINUTA_COMMENTARY` to its saved meeting directory. With the local WeSpeaker weights installed, run the same live replay and `cargo test --locked --release --bin minuta commentary_speaker_replay -- --ignored --nocapture` for the final pass. Both simulate changes in memory or a disposable copy. The separate `contextual_audio_replay` test uses the personal OpenAI profile for a paid audio check and text review, and prints the preview locally.

Run `cargo test --locked --release --bin minuta astra_` for local checks including Codex protocol fixtures and a loopback Files and Responses API fixture. With `MINUTA_COMMENTARY` set as above, `cargo test --locked --release --bin minuta astra_stop_replay -- --ignored --nocapture` reconstructs the pre-edit turns in a temporary meeting, uploads the speech using the personal OpenAI API key and incurs Astra charges. It checks billing, file deletion, export, original recognition and Undo. Set `MINUTA_ASTRA_RESULT` to a new private Markdown path to keep the test export. The replay simulates the live cost and prints the transcript locally.

To replay through the local Codex ChatGPT login, use `cargo test --locked --release --bin minuta astra_codex_stop_replay -- --ignored --nocapture`. This sends audio to OpenAI and uses Codex plan quota. Run the compiled test binary with `--ignored --exact quality::astra::tests::astra_codex_unavailable_replay` and a process-local PATH containing just the Windows system directory to verify the warning, unchanged transcript and absence of an Astra charge when Codex is missing.

To test live Astra corrections with the same recording, run `cargo test --locked --release --bin minuta rolling_astra_replay -- --ignored --nocapture`. This uses Codex ChatGPT quota. The fixture plays audio.flac at recording speed with saved raw turns and speaker labels, then checks the Stop pass, original text and billing. Use a single segment over 30 seconds with completed turns near the start. GPT Live, local speaker recognition and hint generation are not rerun.

| Command | What it exercises |
| --- | --- |
| `./tests/speech.ps1` | Generates a Polish speech sample with Windows SAPI and transcribes it locally. Install a Polish voice and prepare Whisper first. |
| `./tests/voices.ps1 -HomeDir ./dist` | Replays alternating UK and US English SAPI voices at real speed through Whisper and local speaker detection. Prepare both runtimes in the same folder using `./whisper.ps1` and `./pyannote.ps1`. See [local speaker detection](docs/USER_GUIDE.md#local-speaker-detection-experimental). |
| `cargo test --locked --release updates::tests::public_release -- --ignored --nocapture` | Downloads the latest public GitHub EXE and checks its metadata and SHA-256 without installing it. |

For the 19:52 Polish recording, set `MINUTA_BOUNDARY_DIR` to the meeting directory and `MINUTA_TEST_HOME` to the folder containing Cohere. Run `cargo test --locked --release --bin minuta polish_boundary_replay -- --ignored`. It replays the computer channel locally, checks the two phrases crossing eight-second boundaries and verifies that the audio spans do not overlap.

The optional `home_office_echo_replay` test reads the December 29 dual-channel Minuta test from `MINUTA_FLOW_DIR` with Cohere installed under `MINUTA_TEST_HOME`. It checks microphone turn starts against commentary, isolated clicks and reflected playback. `single_astra_audio_replay` sends a synthetic mono 24 kHz PCM16 WAV from `MINUTA_ASTRA_WAV` through the local Codex plan. `explicit_topic_route_replay` sends a synthetic Polish command and three topic titles using the personal ChatGPT plan in `MINUTA_PROFILE_ROOT` (the meetings directory).

Other ignored tests have their own prerequisites, including provider credentials or a local meeting archive. Check the individual test before running it.

To time local account checks, audio enumeration and meeting metadata reads separately, set `MINUTA_TEST_MEETINGS` to the directory containing the meeting folders, and `MINUTA_TEST_HOME` to the Minuta installation folder. Run `cargo test --locked --release profile_startup -- --ignored --nocapture`. Compare with the [application log](docs/USER_GUIDE.md) for elapsed startup times including window creation.

To check discovery, set `MINUTA_CATALOG_PROFILE` to `personal` or `work` and `MINUTA_CATALOG_SERVICE` to `openai`, `gemini` or `claude`. Run `cargo test --locked --release configured_catalog -- --ignored --nocapture`. The `configured_transcription_sessions` test uses the same profile to open each listed OpenAI transcription session and closes it before sending audio.

To measure live hints with synthetic Polish speech, set `MINUTA_SYNTHETIC_DIR` to a folder containing `scenario_normal.wav`, `scenario_swapped.wav` and `ground_truth.json` with event timings. Run `cargo test --locked --release polish_hint_replay -- --ignored --nocapture`. This sends both stereo fixtures through dual OpenAI transcription sessions and uses the personal profile for live analysis and hints. It incurs API charges. The test prints synthetic captions, visible hints and end-of-question latency. Set `MINUTA_REPLAY_HINT_MODEL=gpt-6.1-terra` to measure shared-model caching against the board. The default `gpt-6-luna` exercises the separate-model path.

To compare hint models, set `MINUTA_HINT_REPLAY` to a saved single-session meeting folder with sequential turn IDs and run `cargo test --locked --release saved_hint_comparison -- --ignored --nocapture`. This sends completed transcript prefixes to the personal OpenAI and Gemini accounts and incurs API charges. It regenerates one shared board at recorded hint request boundaries and prints suggested text, model latency and hint costs. Compare these with the original history in `topics.json`. This approximates live behavior because interim captions, concurrent analysis, UI interactions and live connections are absent.

For the shared WebSocket path, use the same `MINUTA_HINT_REPLAY` folder with `cargo test --locked --release saved_socket_replay -- --ignored --nocapture`. This uses the personal OpenAI profile for both lanes and incurs API charges. It reports fork hits, input tokens, cached tokens and hint costs. The 22:34 M5 recording has 59 hint boundaries. Compare weighted cache rates (`cached / input`) with `costs.json`. The replay serializes requests and uses completed turns, so timings and cache rates can differ from live capture.

Set `MINUTA_COMMENTARY_DIR` to the December 20 dual-channel regression recording (M4) and run `cargo test --locked --release commentary_recording_replay -- --ignored` to replay participant evidence with synthetic board and hint responses locally. The same fixture supports `repair_dump_replay` and `playback_gate_replay`. For `cohere_echo_replay`, prepare `./cohere.ps1` with PowerShell 7 and uv, set `MINUTA_TEST_HOME` to the absolute `dist` path, and use the same flags plus `--nocapture`. This replays both channels locally at real speed from 128 to 202 seconds. It checks live previews, finalization and absence of microphone turns in the playback-only interval. Set `MINUTA_ATTRIBUTION_DIR` to M1 and `MINUTA_TEST_HOME` to the speaker runtime installation folder to run `full_track_attribution_replay` with the same flags.

To check the combined Topics and Hints workflow and two private questions, set `MINUTA_STREAM_MODEL` to a Claude or Gemini model ID and run `cargo test --locked --release --bin minuta provider_stream_replay -- --ignored --nocapture`. The test uses five paid requests on the personal profile with synthetic meeting content. It compares streamed and completed text, applies board updates and prints timing and token counts. Use `claude-haiku-5-5`, `gemini-4-helium` and `gemini-3.6-flash` to cover Claude prompt caching, Gemini implicit reuse and Gemini explicit caching. Implicit hits can vary between runs.

The opt-in `gemini_cache_replay` sends the M4 transcript through the personal Gemini profile and incurs API charges. It uses Gemini 3.5 Flash by default. Override with `MINUTA_CACHE_MODEL` and optionally set `MINUTA_CACHE_HISTORY` to another meeting folder to prepend its transcript. Use `--ignored --nocapture` to see token counts. Implicit caching can miss even with a stable prefix.

To replay only the local turn detector, set `MINUTA_REPLAY_WAV` to a stereo 24 kHz Minuta WAV or FLAC recording and run `cargo test --locked --release gemini::tests::replay_boundaries -- --ignored --nocapture`. The output gives counts and durations. For a live Gemini test, `gemini::tests::synthetic_stream` sends up to 27.5 seconds of a generated 24 kHz mono PCM16 speech fixture (`MINUTA_SYNTHETIC_WAV`) using the personal Gemini profile. Set `MINUTA_SYNTHETIC_MODEL` to `gemini-transcribe-live-1` or `gemini-3.5-transcribe-live`. This test uses the API and can incur charges.

## Submit a pull request

Describe the user-visible change and how you tested it. For UI changes, show the affected view with sample meeting content. Include regression coverage for any behavior that changes. Commit changes to Cargo.lock with dependency updates.

The [CI workflow](.github/workflows/ci.yml) runs on pull requests, pushes to `main`, and release tags. It checks formatting and Clippy, runs the native tests on Windows, and scans Rust and Actions with CodeQL. The Windows job uploads the EXE and checksum as the `windows-x64` artifact. [Dependabot](.github/dependabot.yml) checks Cargo and GitHub Actions weekly.

## Publish a release

1. Set the version in [Cargo.toml](Cargo.toml). Run `cargo check` to refresh [Cargo.lock](Cargo.lock). Include both files in the PR.
2. After merging, select the commit to release. This PowerShell 7 example uses the fetched tip of `main`. Pushing the tag starts publication.

   ```powershell
   git fetch origin
   $commit = git rev-parse origin/main
   $manifest = git show "${commit}:Cargo.toml"
   $version = ($manifest | Select-String '^version = "([^"]+)"$' | Select-Object -First 1).Matches.Groups[1].Value
   if (!$version) { throw "Could not read the package version" }
   git tag -a "v$version" $commit -m "Minuta $version" && git push origin "refs/tags/v$version"
   ```

3. Follow the [tag run](https://github.com/kamkie/minuta/actions/workflows/ci.yml). The workflow checks the `vMAJOR.MINOR.PATCH` tag against the app version and verifies that the tag still points to the tested commit. After all checks pass it publishes the built EXE, checksum, and generated release notes on [GitHub Releases](https://github.com/kamkie/minuta/releases).
4. Download both files to the same folder and check the hash. With `$version` from the previous step, the following expression returns `True` for a match.

   ```powershell
   $exe = "Minuta-$version.exe"
   (Get-FileHash $exe -Algorithm SHA256).Hash -eq ((Get-Content "$exe.sha256") -split ' ')[0]
   ```

The updater looks for a stable release named `v<version>` with a `Minuta-<version>.exe` asset. It checks the asset’s size and the SHA-256 digest returned by GitHub. The separate checksum file supports manual verification.
