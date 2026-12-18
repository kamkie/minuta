# Minuta

[![CI](https://github.com/kamkie/minuta/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/kamkie/minuta/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/kamkie/minuta)](https://github.com/kamkie/minuta/releases/latest)

Minuta is a portable meeting assistant for **Windows x64**. Follow a live transcript, ask questions about the conversation, and leave with a Markdown record of decisions, tasks, and open questions.

This branch builds the [native GPUI desktop app](docs/NATIVE.md) by default. It opens the same archive as the webview edition. Run `cargo run --locked --release` on Windows. The screenshot below shows the original meeting layout. Published downloads follow the latest release.

**[Download for Windows](https://github.com/kamkie/minuta/releases/latest)** · [User guide](docs/USER_GUIDE.md) · [Developer guide](CONTRIBUTING.md) · [Report an issue](https://github.com/kamkie/minuta/issues)

![A sample design review in Minuta with live captions, a suggested response, decisions, and next steps](docs/meeting.png)

## Get started

1. Download the `Minuta-<version>.exe` asset from [Releases](https://github.com/kamkie/minuta/releases/latest). Put it in a writable folder and run it. Minuta uses Microsoft Edge WebView2.
2. Open **Models and account**. Choose a transcription model and add your provider key under **API keys**, or [set up local Whisper](docs/USER_GUIDE.md#local-transcription).
3. In **Audio**, select your microphone and the output device your call uses. Choose **Apply**. Minuta captures all apps playing through that output.
4. Choose the languages you expect to hear in **Languages and vocabulary**. Let participants know you are recording, then select **Start recording**.
5. Select **Stop** and open **Meetings folder** to find the recording, transcript, and `Minuta.md`.

> [!NOTE]
> The interface defaults to English. Select **EN** next to Minuta to switch to Polish. This changes the interface and default note prompts independently of the languages spoken in your meetings. The latest published build may predate the language switch.

## Choose how to use Minuta

| Goal | Where to start |
| --- | --- |
| Transcribe on your computer | [Use Whisper and turn off cloud analysis](docs/USER_GUIDE.md#local-transcription) |
| See who is speaking in Microsoft Teams | [Open the Teams transcript and test speaker matching](docs/USER_GUIDE.md#teams-speakers) |
| Track an agenda or ask about a screenshot | [Use topics, hints, and questions](docs/USER_GUIDE.md#during-a-meeting) |
| Correct a transcript and regenerate notes | [Review quality and compare with Teams](docs/USER_GUIDE.md#review-a-transcript) |
| Check what leaves your device | [Data and API costs](docs/USER_GUIDE.md#data-and-api-costs) |

Recordings and notes stay in your Windows profile. Cloud features send audio or text to the providers you select and can incur charges. [See the user guide](docs/USER_GUIDE.md) for setup, updates, and troubleshooting.

## Contributing

Minuta uses Rust and GPUI Kit. The original Tauri 2 interface is available with the optional `webview` feature. The [developer guide](CONTRIBUTING.md) covers the project layout, Windows build, tests, localization, and release workflow.
