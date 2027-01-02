# Contributing to Minuta

[Home](README.md) · [Developer guide](docs/DEVELOPMENT.md) · [How we work](docs/WORKING_INTENT.md) · [CI](https://github.com/kamkie/minuta/actions/workflows/ci.yml)

## Propose a change

Describe the moment in the meeting you want to improve. What did you expect, what happened, and which build did you use? A timestamp and a short example help us reproduce the problem. A made-up exchange works well for a public issue. [Meeting files and logs](docs/DATA_AND_COSTS.md) can contain private material.

For a design discussion, start with the [product goals](docs/PRODUCT_INTENT.md) and [behavioral invariants](docs/INVARIANTS.md). For a patch, [build Minuta on Windows](docs/DEVELOPMENT.md#build-on-windows) and [run the standard checks](docs/DEVELOPMENT.md#test-a-change).

## Conversation content

**Never add regexes, phrase blocklists, or language-specific word/stop-word lists operating on spoken conversation content in Rust.** Natural-language classification belongs exclusively in LLM prompts and structured JSON schemas. Rust may enforce only language-agnostic structural invariants such as schema types, recent turn IDs, exact nonempty quotes, lengths, rates and Unicode script families. Parsing document formats, timecodes and model IDs is structural. The Windows test suite runs `conversation_content_is_model_classified` to guard this boundary.

## Meeting note layers

After Stop, Astra Live and Astra Agent must produce three Markdown layers in order. Start with an executive paragraph under `## TL;DR`, then `<!-- minuta:note -->` with a concise thematic overview, then `<!-- minuta:details -->` with additional timestamped evidence grouped by topic and speaker. Use `###` for section headings. Verify the prompts and round-trip the saved note through `store::note_parts` and `store::note_layers` in tests so both Overview and Details contain their own material.

## Submit a pull request

Describe the user-visible change and how you tested it. For UI changes, show the affected view with sample meeting content. Include regression coverage for any behavior that changes. Commit changes to Cargo.lock with dependency updates.

The [CI workflow](.github/workflows/ci.yml) runs on pull requests, pushes to `main`, and release tags. Parallel jobs check formatting and run the native tests on Windows, run Clippy and build the release EXE, and scan Rust and Actions with CodeQL. The required `Windows x64` check passes when every Windows job does. The build job uploads the EXE and checksum as the `windows-x64` artifact. [Dependabot](.github/dependabot.yml) checks Cargo and GitHub Actions weekly.

Maintainers can find [release instructions](docs/DEVELOPMENT.md#publish-a-release) in the developer guide.
