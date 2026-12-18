# Native Minuta for Windows

Build with `cargo build --release --locked` from the repository root. Start `target/release/minuta.exe` after closing other copies of Minuta. The default executable uses GPUI Kit throughout. It calls the Rust recording, recognition, archive and export services directly. The [user guide](USER_GUIDE.md) covers the controls and meeting workflow.

## Moving from the Tauri edition

Both editions use `%LOCALAPPDATA%\io.github.kamkie.minuta\Spotkania` and the same Windows Credential Manager entries. Keep the [Whisper](USER_GUIDE.md#local-transcription) and [pyannote](USER_GUIDE.md#local-speaker-detection-experimental) folders next to the executable if you use those features.

On first launch the native app reads a temporary copy of Minuta’s WebView2 local storage. It imports the interface language, theme, audio sources, model choices, vocabulary, prompts, analysis preferences and panel sizes. It saves native settings to `desktop.json` beside the archive. Later edits to settings stay in the edition where you made them. Changes to meetings are shared.

Check **Audio**, **Models and account**, and **Languages and vocabulary** before starting. For local transcription select **Whisper** and turn off **Hints, questions and summaries**. Cloud transcription sends audio to the chosen provider. Enabling analysis uses the providers selected for the individual tasks. See [data and costs](USER_GUIDE.md#data-and-api-costs).

## Desktop layout

- **New meeting** shows the recording controls and the three setup rows. **Test Teams**, recent meetings, keys, costs, files and updates are in the left sidebar.
- Starting a recording collapses the sidebar. The transcript, hints and live notes share the workspace. The right toolbar opens up to two tools. Drag a divider to resize them. **Settings** hides or restores a group. **Esc** closes the latest tool.
- **Stop** saves the meeting and opens the title editor. Select a saved meeting for its notes, transcript, questions and quality review. **Resume** adds a segment to the same meeting.

## Verification

Run `cargo test --locked --release` for the GPUI interaction tests and backend suite. For the optional Windows output test, set `MINUTA_TEST_HOME` to a directory containing Whisper and run `cargo test --locked --release record_and_resume_loopback -- --ignored`. To verify a previous installation's settings, point `MINUTA_TEST_PROFILE` to its application data directory and run `cargo test --locked --release installed_preferences -- --ignored`.

The [developer guide](../CONTRIBUTING.md) includes the command for running the Tauri edition for comparison.
