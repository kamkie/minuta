# Conversation analysis

Follow the [conversation content rule](CONTRIBUTING.md#conversation-content). Natural-language classification belongs in model prompts and structured JSON schemas. Never use regexes, phrase blocklists or language-specific word or stop-word lists on spoken conversation content in Rust.

## Meeting note layers

After Stop, Astra Live and Astra Agent must produce three Markdown layers in order. Start with an executive paragraph under `## TL;DR`, then `<!-- minuta:note -->` with a concise thematic overview, then `<!-- minuta:details -->` with additional timestamped evidence grouped by topic and speaker. Use `###` for section headings. Verify the prompts and round-trip the saved note through `store::note_parts` and `store::note_layers` in tests so both Overview and Details contain their own material.
