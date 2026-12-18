# Minuta GPUI recorder

This standalone Windows x64 prototype uses Minuta’s [WASAPI capture and WAV writer](../../src/audio.rs) and [local Whisper recognizer](../../src/whisper.rs). It opens ready to record. The demo remains available separately.

From the repository root with Rust stable, the MSVC C++ build tools and Windows SDK installed, run

```powershell
Set-Location prototypes/meeting
cargo run --release --locked
```

The executable is `target/release/minuta-meeting.exe`. The prototype has its own Cargo lockfile and target directory. The regular Minuta build and installer are independent of it.

## Record a meeting

Put the existing `whisper` directory beside the EXE or set `MINUTA_HOME` to the directory containing it. The recorder starts in **Audio only** mode if it cannot find the runtime. With Whisper installed, **Polski** is the initial speech language. Choose **English** for English speech or **Auto** for language detection. The prototype remembers the last language in `%LOCALAPPDATA%\Minuta-GPUI\language.txt`, including for benchmarks. Explicit language selection helps with short or quiet answers. No provider account is needed.

GPUI lets whisper.cpp use hardware acceleration when available. The [b5130 release](https://github.com/ggml-org/whisper.cpp/releases/tag/b5130) includes a Windows x64 CUDA 12.4 build. For the GPU experiment, I put its `whisper-cli.exe` and DLLs together in the prototype’s `whisper` folder with the same `model.bin` used by the CPU build. The Tauri app keeps its existing CPU setting.

1. Choose your microphone and the Windows output used by your meeting app. Use **On** or **Off** to toggle each source. System audio captures all apps playing through that output. Let participants know before you record.
2. Select **Start recording**. Use **Pause** to leave a break out of the recording. Select **Resume** to continue. You can switch devices during recording. If a source shows **No signal** while someone is speaking, check its device and level.
3. Select **Stop** and wait for pending speech to finish. **Open folder** shows the WAV, performance report and, with Whisper enabled, the transcript.

**Recordings** opens the archive before a session. The recorder keeps up to 16 seconds of recent audio per source for recognition. Short captions can change as new speech arrives. A speaker change, long gap or full window starts a new row. The transcript file follows these revisions. The performance report counts caption updates, so the turn count can exceed the number of rows.

Recordings go to `%LOCALAPPDATA%\Minuta-GPUI\Meetings\<timestamp>`. The original Minuta archive and preferences stay separate. The live view uses the two audio sources as speaker labels. Cloud models, Teams matching, speaker identification and generated notes remain in the Tauri app.

## Measure a previous meeting

```powershell
cargo run --release --locked -- --benchmark "D:\meetings\audio.wav" --seconds 180
```

This reads a Minuta WAV at recording speed (24 kHz, 16-bit PCM, stereo or legacy mono), does local transcription, updates the actual GPUI view and exits. Omit `--seconds` to process the whole file. This mode bypasses the devices and WAV writer. It plays no sound and stores only numbers and status flags in `%LOCALAPPDATA%\Minuta-GPUI\Benchmarks`.

The same counters appear in each live meeting’s `performance.json`. CPU is process time divided by wall time, so 100% is one logical core. Private bytes and CPU exclude child Whisper processes. The UI interval measures the timer that polls the recorder every 100 ms. Caption delay starts at the end of the audio segment sent to Whisper. It excludes time spent waiting for a turn to end. A warning count above zero means the session needs checking.

## Try the original layout demo

Run `cargo run --locked --release -- --demo` for the synthetic checkout design review. This mode uses the original sample controls, without recording or provider calls.

- Watch a caption complete every six seconds. Pause and resume. Stop resets the sample to 04:38 and Replay starts it again.
- Start with `--long` to add an hour of sample turns. Scroll up, wait for the next turn, then click **Follow**. The transcript renders only the visible rows and a small margin.
- Pin one hint and wait a minute for the other to expire. Try **Why?**, dismiss, history and **New wording**. The replay cycles through three examples.
- Drag the separator between hints and notes. Toggle either pane from the right rail. Widen the window to 1364 logical pixels to see three columns.
- Open **Ask a question** and type a question. **Ask** streams a fixed sample answer. **Refresh** timestamps the sample notes. **Metrics** shows replay data.
- Switch between light and dark themes. The meeting list, prompts, device and settings controls, speaker edits, vocabulary and remaining rail icons are visual references only.

## Compare and test

The repository CI builds the main Tauri app. Run the prototype checks locally from this directory.

```powershell
cargo run --locked --release -- --freeze --size 1100 820
cargo run --locked --release -- --long --size 760 600
cargo test --locked --release
cargo clippy --locked --release --all-targets -- -D warnings
cargo fmt --check
```

`--freeze` holds the recording at the initial frame for screenshots. The screen starts at 1100 × 820 logical pixels. The two other comparison sizes are 760 × 600 and 1440 × 820.

For the PR comparison I ran a local WebView2 harness using the [Tauri meeting UI](../../ui/) from commit a780166. I replaced startup with sample data and routed the meter through Tauri IPC, keeping the existing poll, transcript, waveform, hints and summary functions. Both frontends read [the same fixture](src/replay.rs) at 150 ms intervals. The harness was a temporary test build. This package runs only the GPUI side.

The two versions use different font metrics and icons. Compare wrapping, reading position and how much of each pane fits on screen. The transcript uses total minutes and seconds, following [the live transcript format](../../src/live.rs).

The layout demo measures UI work alone. Use the recorder or `--benchmark` for transcription measurements.

For a separate Windows hardware check, `cargo test --locked --release loopback_pause_and_finalize -- --ignored` records roughly one second of default system output into a temporary WAV. It checks pause, resume, the two-channel file header, duration and packet delivery.
