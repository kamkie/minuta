# Developer guide

[Contributing](../CONTRIBUTING.md) · [Code map](#find-the-relevant-code) · [Tests](#test-a-change) · [Diagnostics](#diagnostics) · [Release](#publish-a-release)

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

To build the portable release EXE, run `./prepare.ps1`. The output is `dist/Minuta-<version>.exe`. The script also refreshes `dist/Minuta.exe` when that copy is not running. Use `./prepare.ps1 -WithWhisper` to include the optional local speech runtime and model in `dist/whisper`. [whisper.ps1](../whisper.ps1) checks both downloads against pinned SHA-256 values.

### Identify a build

Read the title bar or open Updates. The same version appears in Windows file properties,
the diagnostic log and the portable filename.

A clean checkout of `v0.13.0` with Cargo version `0.13.0` produces `Minuta-0.13.0.exe`.
After that tag, builds automatically target the next patch. For example,
`0.13.1-dev+86.gd2d3c1c9ea` identifies commit `d2d3c1c9ea`, 86 commits past the
nearest stable tag. Staged or unstaged edits to tracked files append `.dirty`.
An edited release checkout starts at distance zero.

To target a minor release, set its version in [Cargo.toml](../Cargo.toml)
and refresh [Cargo.lock](../Cargo.lock) with `cargo check`. For example, with
Cargo version `0.14.0` and `v0.13.0` as the nearest stable tag, builds use
`0.14.0-dev` plus commit metadata. A clean checkout of `v0.14.0` produces
`Minuta-0.14.0.exe`. The updater offers the stable release
to development, PR and RC builds of that version.

- PR and RC packages keep their own prefixes, such as `0.13.1-pr54` or `0.13.1-rc.2`.
- Use `git archive` with a commit to preserve its identity in an export. CI builds
  the PR test merge, so its commit ID can differ from the PR branch tip.
- Without a reachable stable tag, builds keep the Cargo version and append
  `+g<commit>`. Without Git or exported metadata they append `+unknown`.

## Find the relevant code

| Area | Entry points |
| --- | --- |
| Native window, controls and tests | [desktop](../src/desktop/) |
| App state, recording lifecycle, commands | [main.rs](../src/main.rs) |
| Capture, mixing, speech providers | [audio.rs](../src/audio.rs), [live.rs](../src/live.rs), [gemini.rs](../src/gemini.rs), [whisper.rs](../src/whisper.rs) |
| Windows integration | [credentials.rs](../src/credentials.rs), [teams.rs](../src/teams.rs), [speakers.rs](../src/speakers.rs) |
| Transcript review, vocabulary, exports | [quality.rs](../src/quality.rs), [discovery.rs](../src/discovery.rs), [store.rs](../src/store.rs) |
| Model requests, diagnostics, usage and estimates | [notes.rs](../src/notes.rs), [diagnostics.rs](../src/diagnostics.rs), [costs.rs](../src/costs.rs), [pricing.rs](../src/pricing.rs) |
| Meeting, tools and preferences | [meeting.rs](../src/desktop/meeting.rs), [panels.rs](../src/desktop/panels.rs), [preferences.rs](../src/desktop/preferences.rs), [settings.rs](../src/desktop/settings.rs) |
| Portable updates | [updates.rs](../src/updates.rs) |

### Localization and saved meetings

English is the source language. Use `t()` and add a Polish translation in [resources.rs](../src/desktop/resources.rs). This file also holds the default prompts and the list of bundled Lucide icons. Keep user text, model output, IDs and protocol values separate from UI labels.

[src/i18n.rs](../src/i18n.rs) provides `tr` for native messages and `localized_format!` for checked formatting. The interface locale is independent of the speech settings.

The archive directory remains `%LOCALAPPDATA%\io.github.kamkie.minuta\Spotkania`. The raw transcript uses stable speaker tokens such as `Ja` and `Rozmówcy` to match entries in `quality.json`. The UI and English Markdown export present them as **Me** and **Others**. Existing exports can have Polish or English headings. When changing the export, test edits to both formats, including Windows line endings and user-edited sections.

## Test a change

Run the following commands at the repository root in PowerShell 7.

```powershell
New-Item -ItemType Directory -Force _scratch, target | Out-Null
cargo fmt --all --check
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --locked --release
```

The Rust suite covers native window interactions and includes local WebSocket servers, a synthetic Win32 panel for Teams, archive round trips, and a disposable copy of the running executable for replacement tests. [The native interaction tests](../src/desktop/tests.rs) run inside the GPUI test window.

The [replay guide](REPLAYS.md) covers optional device checks, recorded meetings and provider tests. [How we work](WORKING_INTENT.md) explains what a replay can establish.

## Diagnostics

Start with the exact [build identity](#identify-a-build) and the affected meeting. Use **Copy meeting path** to locate its files. The button is before the title during recording and beside **Meeting files** after Stop. The [data guide](DATA_AND_COSTS.md) describes the contents of the archive.

For slow launches, check `%LOCALAPPDATA%\io.github.kamkie.minuta\app.log`. The `startup_` times all count from launch. `startup_setup` and `startup_runtime` mark native setup, `startup_window` the created window, `startup_first_frame` its first drawn frame and `startup_ready` the point when devices and accounts are known. Account checks and audio device detection run in parallel. The meeting list loads in the background and does not delay `startup_ready`. The `accounts`, `devices` and `history` times measure each operation separately. Opening a meeting loads its transcript and notes.

For recording issues, open **Meeting files** and read `app.log`. Each line is a timestamped JSON event. `recording_start` splits the time from the click on **Start recording** until capture runs (`start_capture_ms`) into preparing and saving the settings, the device scan, configuration checks and opening the recorder. `recognizer_ready` gives the time until the model has loaded or the provider has accepted the session, for each `source` or once for the shared Cohere worker. With `ok` set to false, the recording went on without it. `reused` marks a Cohere worker kept from the previous recording. Look for `speech_pause` and `speech_limit` when checking Gemini turn boundaries, and `speech_final` for the provider response. Use `mode` and `request_id` to pair the start and end of concurrent requests. For live analysis, the board and any hint lifecycle events share the same request ID. The event `analysis_finished` gives the phase and saved topic count. For hints, `hint_requested` marks a click, `hint_deferred` and `hint_skipped` give the reason for a delay or skip, and `hint_lifecycle` records the first and latest changes, request start, first visible hint and completion in milliseconds. The `manual` flag identifies requested hints. Compare `proposed` with `shown` to check filtering. The `held` flag records hover delays. `outcome` distinguishes displayed hints, silent responses, filtered suggestions and checks without suggestions. A silent or filtered result has no visible time. Hover can delay publication until after completion.

Each `hint_lifecycle` event in the meeting’s `app.log` includes the candidate index and first decisive rule. `echo` marks a match with speech or a question. `reply_suppressed` means the current conversation state blocked a reply. `batch_duplicate` points to another candidate via `related_candidate`. `new`, `update` and `unchanged` distinguish a new card, an edit and a retained card. A `history` index links to the zero-based hint history row in `topics.json`.

**Meeting events.** Open `meeting-events.jsonl` beside `app.log` for the meeting timeline. Match `request_id` and `request_start_ms` to see the proposed wording and topic alongside the decision, including hints the interface filtered. The timeline also records recording state, board updates, hint interactions, goal changes and voice routes. It can contain private meeting content. The separate startup log stays technical. Each meeting log rotates at 2 MiB and retains one previous file with suffix `.1`.

At the end of each recording segment, `capture_timing` in the meeting log reports microphone and computer timing separately. Divide the frame counts by 24,000 for seconds.

- `trimmed_frames` counts samples dated before recording started or resumed.
- `input_frames` counts incoming samples after resampling and trimming, including silent samples.
- `discarded_frames` counts input lost to late or overlapping packets or a writer backlog.
- `gap_frames` counts jumps forward when a packet arrives, including startup delay. It excludes trailing silence before pause or stop. Computer audio can have long gaps when nothing is playing.

## Local speech processing

Recording starts before the recognizer is ready. Up to 90 seconds of audio per source wait in order while a local model loads or a provider connects. If that fails, the recording continues and a notice says why. Minuta uses one recognizer per recording, with Vulkan where available or CPU otherwise. It shares the recognizer between both channels. After a recording the loaded Cohere models stay in memory for up to 10 minutes, so the next recording can start captions sooner. They are released earlier when a recording uses another recognizer or Minuta closes. Language settings, waiting audio and captions belong to each recording and are never carried over. Drafts refresh roughly every second when the computer keeps up. Words that match across two passes appear at normal contrast. The dim tail can still change. Only completed phrases enter the transcript and feed analysis. A pause or eight seconds of continuous speech triggers a phrase check. For continuous computer or microphone speech, Cohere can move an unfinished sentence back into the preview at a timed sentence boundary or a clear pause. Muted commands and dictation keep their existing timing. It listens to that audio again with the following words. The previous row can shorten as the next one takes shape. When Smart Turn hears an unfinished thought at a pause, automatic hints wait another half second. Cohere detects language automatically. Vocabulary is available to Astra review.

With computer audio and speaker detection enabled, Minuta starts loading the first supported alignment model in the background a second after startup. This only loads local model files. It does not record audio. The model stays available for the first recording for up to ten idle minutes. Starting sooner reuses the load in progress. Later recordings load the model on demand.

### Cohere pilot after Stop

Set `$env:MINUTA_COHERE_SECOND_PASS = '1'` in PowerShell before starting Minuta with local Cohere and Nemotron speaker detection. The pilot is off by default. To turn it off for the next launch, run `Remove-Item Env:MINUTA_COHERE_SECOND_PASS`.

After saving the live transcript, Minuta gives the drained recognizer up to 15 seconds total to reread the first four eligible 20–30 second windows of computer audio. It uses consecutive computer captions from the latest recording segment. A microphone interjection keeps its own place and prevents a join across it. Short tails, private meetings, microphone audio, muted intervals, Astra-confirmed wording, edited rows and assigned speakers stay out of the pass.

Word timestamps and Nemotron votes split sentences and speakers. An empty or misaligned decode, or a gap before, between or after words with at least one second of exclusive speech, keeps that window unchanged. This check can miss shorter omissions or words missed by both passes. At the deadline Minuta keeps completed windows. A missing recording, failed worker or competing edit cancels the update. Automatic analysis rechecks repaired wording before final notes. Undo restores the live transcript even if automatic speaker refinement followed the pass.

Look in `app.log` for `cohere_second_pass_applied`, `cohere_second_pass_kept` (no accepted windows), `cohere_second_pass_skipped`, `cohere_second_pass_timeout`, `cohere_second_pass_failed` or `cohere_second_pass_conflict`. Window events ending in `_gap` or `_empty_row` identify suspect coverage by recording time.

For a local replay, set `MINUTA_TEST_HOME` to the directory containing the installed `cohere` and `speakers` runtimes and `MINUTA_SECOND_PASS_FIXTURES` to a directory of synthetic 24 kHz mono little-endian PCM16 `.pcm` clips in 50 ms packets. Run `cargo test offline_second_pass_replay -- --ignored --nocapture`. The test prints both transcripts and requires at least one accepted window.

## Live analysis internals

The [meeting controls](MEETING_TOOLS.md) describe the experience these mechanisms support.

With automatic analysis running, edits to **My notes** are sent as personal context after a short pause. Hints and questions can use the current text immediately. For standard live OpenAI text analysis, Minuta opens a Responses WebSocket with storage disabled. Both the ChatGPT plan and an API key support this. The first request defines Minuta v1, a compact event format. Later requests carry new or corrected turns and changes to topics, hint visibility, guidance and private steering. Minuta reuses earlier suggestions by ID. The assistant sends new or revised hints first and returns only changes to the board. An empty response object acknowledges a turn. A question using the same model can use that context. A different model gets the current board, notes and recent turns. On the ChatGPT plan, requests run one at a time. After a disconnect, a token refresh or a private reply that consumes the connection’s last response ID, Minuta sends the completed board conversation with the next update. Private answers stay out of that history. Subsequent updates send changes again. The replay history lives in memory for the current meeting and sign-in. Switching billing sources or changing the board model starts a fresh snapshot.

The [context threshold](DATA_AND_COSTS.md#adjust-openai-context-size) controls when the board starts from a fresh snapshot. When a socket is unavailable, Minuta can stream over HTTP using the same billing source.

Claude and Gemini stream live analysis and question responses over HTTP. Answers appear as text arrives. Minuta applies topic changes and hints after it receives a complete update. Claude can cache the analysis instructions and the transcript prefix for questions. Gemini can automatically reuse matching prefixes. For Gemini 2.5 and 3.x, Minuta also requests a five-minute cache of the analysis instructions and goal after the same prefix appears twice. If that cache is unavailable, analysis can continue with the full prompt. Cache hits depend on the model, input length and timing. Provider charges for creating or storing a Gemini cache are outside the token estimate.

## Publish a release

1. Set the version in [Cargo.toml](../Cargo.toml). Run `cargo check` to refresh [Cargo.lock](../Cargo.lock). Include both files in the PR.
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
