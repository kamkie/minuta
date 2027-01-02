# Meeting data and costs

[First meeting](USER_GUIDE.md) · [What leaves the PC](#what-leaves-the-pc) · [Files](#saved-files) · [Costs](#read-the-meeting-costs)

## What leaves the PC

**Private meeting** keeps meeting content on the PC, including after reopening or resuming. Starting a private segment in an existing meeting applies that protection going forward. It cannot recall data already sent.

**On device** transcribes locally. If analysis is enabled, text can go to the selected provider. Audio review and live audio features can also send clips. A private question is private from the room and may still go to the configured provider.

The following transfers depend on your [settings](SETUP.md#meeting-mode).

| Feature | What it sends |
| --- | --- |
| Cloud transcription | Microphone and computer audio, language settings, vocabulary, and configured context |
| Live analysis | Transcript turns, notes, goal, topics and reference excerpts. When suggestions are active the same request can include recent hints and resolutions, model diagnostics, up to 2,000 characters of live captions and the latest private exchange if enabled. |
| Questions | Relevant transcript, goal, topic memory, notes, instructions and applicable excerpts or attachments |
| Full notes | Goal and topic memory, full transcript with times and speakers, title, languages, context, vocabulary, working and manual notes, and selected questions and answers |
| Audio repair and Astra review | Selected speech, vocabulary and relevant context. [Astra options](MEETING_TOOLS.md#astra-transcription) explain which account is used and which turns are eligible. |
| Astra Live and audio drafts | Speech clips and meeting context go to OpenAI through the local Codex login when you select an audio option. |
| Astra Agent | Captions, topics, the note and meeting context go to OpenAI through the local Codex login, with anything Astra reads from the context folder or other files on this PC. **2-lane audio** sends eligible clips to a separate temporary session. **1-session audio** sends them to the meeting's own thread, which also updates the captions, hints, topics and note. Clips of **Hold for command** up to 30 seconds long go to that thread too. With **2-lane audio** a temporary session checks them. **Text only** sends no clips. Web search, off by default, sends queries based on the meeting. |
| Update check | An HTTPS request to GitHub identifying the app version |

With automatic analysis on, edits to **My notes** can be sent as personal context. [Reference files](MEETING_TOOLS.md#meeting-goal-and-topics) can supply matching excerpts, filenames and line numbers. Check the account and recording mode before sharing sensitive material.

## Saved files

**Meetings folder** opens `%LOCALAPPDATA%\io.github.kamkie.minuta\Spotkania`. Each meeting has its own folder. Minuta records stereo WAV audio (about 346 MB per hour). If a connection drops, recording continues and captions may have gaps.

When you stop, Minuta compresses the new segment to lossless FLAC (`audio.flac` for the first segment). Keep room for both files during conversion. Minuta compares every decoded sample with the WAV before removing it. If conversion fails, Minuta keeps the WAV and shows a warning. Earlier WAV recordings remain unchanged and work alongside new FLAC segments.

Open **Meeting files** with or without a summary. The folder can contain the recording, original and corrected transcript, personal notes, private questions, usage, logs and a full Markdown export. Meeting events can include the wording of suggested hints and commands.

With **Keep in Codex Desktop** enabled, [Astra Agent](MEETING_TOOLS.md#astra-agent) also leaves a thread in the Codex history on this PC (`~/.codex`), visible in Codex Desktop. A long meeting, or one where Astra stopped responding, can leave several. Each contains captions and the text of private commands, questions and answers. With **1-session audio** it also contains the speech clips Astra received, including the voices of other participants, and the clips of your **Hold for command** requests, even those spoken while you were muted. Codex sends them to OpenAI again as context when you continue the thread. Other muted speech is never added as audio. The text of a [recognized muted command](MEETING_TOOLS.md#voice-commands-while-muted), such as a question or hint request, can be added. Muted speech that is not a command is not. Dictation and voice questions are never added as audio. With **Text only** and **2-lane audio** no audio is saved there. Deleting the meeting in Minuta does not delete the thread. Archive or delete it in Codex.

With a final summary, **Export note** saves a shorter account and **Full export** opens the same folder. Review the file before sharing. The full `Minuta.md` includes your notes and selected Q&A.

## Read the meeting costs

The **Metrics** panel shows four values during recording. The saved meeting shows the total cost and cache hits to the right of its tabs, or just the total in a narrow window. Point at the total to see the same four values. Select it to open or close the full costs. **Audio** includes transcription and audio repairs. **Thinking** covers all model calls, including live analysis, proofreading, final notes and later questions. ChatGPT plan calls are estimated at API prices. **Cache hit** is the percentage of all measured input tokens served from cache. **Cumulative rate** divides Audio plus Thinking by the recorded hours, excluding pauses. A dash means the value is unavailable. A ≥ sign marks a partial estimate. Select the panel values for details by task. The spending history and Markdown export keep the separate billing totals.

**Metrics** in the title bar shows or hides the panel above **Hints**. With hints off it moves above **Live notes**, then above the transcript. Select its heading to fold it to one line with the total cost, cache hits and the largest analysis lag. In a low window the open panel shows the total and the lag labels without the four values, so hints and notes keep their space. The [analysis lag](MEETING_TOOLS.md#follow-the-analysis-lag) of each background session appears above the values. Select the values or **Details** to see model calls, tokens, and successful response times. **Wait** measures the interval from new speech to an automatic request. **First text** and **Total** start when the request is made. **API costs** aggregates priced meetings by month or across history. ChatGPT plan calls count toward token and request totals and are excluded from estimated API charges. Check ChatGPT for actual plan and credit usage.

Unknown prices or missing usage produce partial totals. Taxes, discounts, free allowances, and requests without a server response are excluded.

### Adjust OpenAI context size

With analysis enabled, open **Models and account → Compact OpenAI context at**. Choose 32k, 64k, 96k, 128k, 192k or 272k input tokens. The default is 272k. Once a response reaches that threshold, the next live text update starts from the current topics, guidance and recent speech. A lower setting can reduce repeated input, but the model sees less of the conversation word for word. Earlier transcript entries and saved hints remain on your PC.

### How estimates are calculated

Minuta saves each new estimate at request time. For older plan-only tasks it estimates from saved token totals, the average input size and current rates. Older reports lack cache-write counts, so these estimates omit any write surcharges and may be low. Older tasks that mix billing sources lack separate token counts, so the equivalent is marked partial.

**Live analysis cache** shows the share of input tokens served from cache. Older sessions can also show **Hint cache** for previously separate hint requests. Select the meeting costs to see each model’s percentage next to its cost. Period totals divide all cached input tokens by all input tokens for that task. A measured zero shows as **0.0%**. The percentage is hidden when there are no measured input tokens. **Transcript** covers the selected speech model. **Transcript repair** shows the cost and duration of clips processed again by `gpt-transcribe`. Both charges count once toward the total. Text corrections made during conversation analysis appear under **Live analysis · Topics and Hints**.

Minuta estimates each channel separately using the samples sent to the provider. OpenAI skips long silences. Gemini receives silence too. The Gemini estimate assumes 25 audio tokens per second and 175 output tokens per minute. Whisper runs locally with zero API cost.

With a configured cloud provider, Minuta checks the public [LiteLLM price list](https://github.com/BerriAI/litellm/blob/main/model_prices_and_context_window.json) daily outside recordings. This download from GitHub sends no API keys, model selections or meeting data. Minuta saves the last successful list locally and uses built-in estimates for missing entries where available. Rate changes leave saved charges intact.

**Live LLM** covers conversation analysis, hints, live notes and questions asked during recording. **Live rate** combines those charges with transcription per recorded hour, excluding pauses and repair audio. **Final note** includes transcript proofreading and processing long meetings in parts. Select the meeting costs to see **Transcript proofreading** separately. Final notes and post-meeting questions count toward the total. **Other LLM** covers charges without a known task.
