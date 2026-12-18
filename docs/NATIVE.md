# Native Minuta for Windows

Build with `cargo build --release --locked` from the repository root. Start `target/release/minuta.exe` after closing other copies of Minuta. The app uses GPUI Kit and the same Rust recording, recognition, archive and export services as the webview edition.

The first run uses Polish for both the interface and speech. **Ustawienia → Polski / English** switches the interface. Change speech separately under **Spotkanie** or **Słownik**. The language buttons offer Polish, English, both or automatic detection. Use one language for short answers when possible.

## Record

1. Put the [Whisper runtime](USER_GUIDE.md#local-transcription) next to the executable or select a speech model from **Models**. For local speaker recognition, install [pyannote](USER_GUIDE.md#local-speaker-detection-experimental) next to the executable. Whisper can use GPU acceleration with a compatible runtime.
2. Select **New meeting**, give it a title and set any goal, context and one-on-one speaker. **Audio** selects microphones and outputs. A change during recording takes effect immediately. System audio captures all apps playing through the selected output. Let participants know before recording.
3. Choose **Start recording**. **Meeting** shows levels, and **Audio** shows device choices. An enabled source with five seconds of silence displays **No signal**. Use **Pause** for breaks. **Vocabulary** applies languages and keywords to subsequent speech.
4. Type personal notes under **Notes**. Choose **Stop** and allow pending recognition to finish. **Files** opens the meeting folder. Open a previous meeting to read, rename or resume it. Resuming adds a new WAV segment.

## Work with a meeting

- **Review** lets you name remote speakers, edit text, insert turns and undo changes. Audio repair sends clips to OpenAI. Local edits use the saved text.
- **Models** manages personal and work credentials in Windows Credential Manager. Model IDs can be set independently for each task. Selecting a text model from the fetched catalog sets all five text fields. **Usage** lists estimates and refreshes the price book.
- **Questions** supports replies, optional JPEG paths and selecting questions and answers for the Markdown export. **Topics** saves the meeting goal and tracks open, covered and deferred items. **Hints** supports explanations, pins and history. **Prompts** controls wording, automatic notes and timing.
- Automatic analysis and summaries start off. Asking a question, requesting analysis or hints, and generating notes use the configured providers. See [data and costs](USER_GUIDE.md#data-and-api-costs).
- **Settings** includes theme, language, the Teams transcript test and update checks. After installing an update, reopen the executable.

## Compatibility

Both editions use `%LOCALAPPDATA%\io.github.kamkie.minuta\Spotkania` and the same Windows credentials. Native preferences live in `desktop.json` beside the archive and are independent of browser storage. The standalone recorder experiment used a different archive.

The native layout has a transcript and one active tool panel. The webview edition retains its draggable multi-panel layout. Its browser tests run separately. The native regression suite runs with `cargo test --locked --release`. For the optional Windows output test, set `MINUTA_TEST_HOME` to a directory containing Whisper and run `cargo test --locked --release record_and_resume_loopback -- --ignored`.
