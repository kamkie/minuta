# Minuta

[![CI](https://github.com/kamkie/minuta/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/kamkie/minuta/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/kamkie/minuta)](https://github.com/kamkie/minuta/releases/latest)

Minuta is a portable meeting assistant for **Windows x64**. Follow a mixed-language conversation, spot unanswered questions while you can still ask them, and leave with a Markdown record of decisions and next steps.

**[Download for Windows](https://github.com/kamkie/minuta/releases/latest)** · [Record your first meeting](docs/USER_GUIDE.md) · [Data and costs](docs/DATA_AND_COSTS.md) · [Report an issue](https://github.com/kamkie/minuta/issues)

![Minuta showing a live cloud cost discussion, three suggested questions, personal notes and an open topic](docs/meeting.png)

*Sample meeting in Minuta 0.13.0. Sam has confirmed who is on call for Friday. The rollback threshold is still open, so Minuta suggests asking about it.*

## Get started

Download the EXE to a writable folder. Choose [local speech recognition](docs/SETUP.md#local-transcription) or [connect an account](docs/SETUP.md#accounts-and-models) for cloud features. The [first meeting guide](docs/USER_GUIDE.md) explains how to choose a meeting mode in 0.14.0 and how to use the Transcript picker in 0.12.0.

| I want to… | Start here |
| --- | --- |
| Keep meeting content on my PC | [Choose a recording mode](docs/USER_GUIDE.md#meeting-mode) |
| Hear both sides and identify speakers | [Audio](docs/SETUP.md#audio-and-languages) · [Teams](docs/SETUP.md#teams-speakers) · [Local speakers](docs/SETUP.md#local-speaker-detection-experimental) |
| Get a useful prompt during a call | [Hints and topics](docs/MEETING_TOOLS.md#hints-and-notes) · [Ask privately](docs/MEETING_TOOLS.md#ask-a-question) |
| Correct a name, export notes or resume | [Review a meeting](docs/USER_GUIDE.md#review-a-transcript) |

## Working on Minuta

- [Product intent](docs/PRODUCT_INTENT.md) and [behavioral invariants](docs/INVARIANTS.md) describe what the app is for and what users should be able to rely on.
- [How we work](docs/WORKING_INTENT.md) explains how we judge improvements and [which implementation choices can change](docs/WORKING_INTENT.md#accidental-implementation).
- [Contributing](CONTRIBUTING.md) covers issues and pull requests. The [developer guide](docs/DEVELOPMENT.md) covers builds, tests, diagnostics and releases.
