# Minuta user guide

[Home](../README.md) · [Download](https://github.com/kamkie/minuta/releases/latest) · [Developer guide](../CONTRIBUTING.md)

[Setup](#setup) · [Teams](#teams-speakers) · [During a meeting](#during-a-meeting) · [Review](#review-a-transcript) · [History](#history-and-follow-ups) · [Data and costs](#data-and-api-costs) · [Updates](#updates)

## Setup

Download the Windows x64 EXE to a writable folder. Close an older copy before opening a new one. Minuta runs one instance at a time. If Windows lacks WebView2, install the [WebView2 Runtime](https://developer.microsoft.com/en-us/microsoft-edge/webview2/).

The instructions below use English button names. To change the interface, select **EN** or **PL** next to Minuta, choose **English** or **Polski**, then select **Apply and reload**. Finish recording first. Reloading discards unsaved drafts. Minuta remembers the choice, keeps custom prompts, and leaves recorded speech and saved meetings in their original languages. Use the sun and moon buttons to change the theme.

### Accounts and models

In **Models and account**, choose a personal or work profile. Under **API keys**, save a key for each cloud provider you intend to use. Windows Credential Manager stores it under `Minuta/<provider>/<profile>`. Saved keys take precedence over environment variables.

| Feature | Options |
| --- | --- |
| Live partial captions | OpenAI `gpt-live-transcribe` or Gemini Transcribe Live 1 |
| Transcribe completed phrases | OpenAI `gpt-transcribe` or local Whisper |
| Hints, questions, live notes, final summary | OpenAI, Gemini, or Claude |

Each profile remembers its four analysis models independently. You can change them during a call. With analysis enabled, Minuta refreshes model lists for configured providers in the background on startup, when you first choose a profile, after key changes, and hourly outside recordings. If a refresh fails, the last list is still available. You can enter a model ID manually. IDs starting with `gemini-` or `claude-` select those providers. Other IDs select OpenAI. A listed model may still require access.

For environment-based configuration use `OPENAI_API_KEY_PERSONAL`, `GEMINI_API_KEY_PERSONAL`, or `ANTHROPIC_API_KEY_PERSONAL`. Replace `_PERSONAL` with `_WORK` for the work profile. Personal Gemini and Claude profiles can also use unsuffixed variables. Removing a stored key leaves environment variables in place.

### Local transcription

1. Download the source archive for your release, extract it, and run `./whisper.ps1` from its root in PowerShell 7. The script downloads whisper.cpp and the small q5_1 model and checks their SHA-256 hashes.
2. Copy the resulting `dist/whisper` folder next to the Minuta EXE. Keep them together if you move the app.
3. Choose **Whisper** and turn off **Hints, questions and summaries** for local meeting processing without an API account.

Whisper returns text after each phrase. Mixed-language speech can be harder to recognize. You can combine local transcription with cloud analysis if you want to send text to a model.

### Audio and languages

In **Audio**, pick one or more microphones and outputs, then choose **Apply**. Minuta mixes the microphones into **Me** and the outputs into **Others**. Selecting the default device and the same device by name captures it once. You can switch devices during a call. Headphones help prevent echo.

> [!IMPORTANT]
> System audio includes every application playing through the selected outputs. Check your devices and let participants know before you start recording.

**Detect quiet speech** adapts to background noise, keeps a short lead-in and allows pauses. It can amplify a quiet microphone up to fourfold for OpenAI without changing the saved audio. Sending more audio can increase costs. For OpenAI live captions, try medium latency when switching languages. Higher latency gives the model more context.

**Languages and vocabulary** starts with Polish and English. Search by Polish or English name or language code. When both languages are present, you can toggle **Mainly Polish with switches to English** for OpenAI. This preference is independent of the interface language.

- Each profile and the no-account mode have their own vocabulary. Use **Import** to copy the previous shared list once.
- Choose **Add automatically**, **Suggest**, or **Manual only** separately for languages and terms. Automatic learning uses high-confidence matches from at least two separate turns. Review or undo suggestions during a call.
- Search ignores case and Polish accents. Clearing the search restores the list. Gemini uses the first 1,000 terms, in insertion order. OpenAI applies changes after a phrase, Gemini groups them during pauses, and Whisper uses them on the next recognition.

## Teams speakers

Open the transcript in desktop Teams and keep the meeting window visible. **Test Teams** shows the last six visible entries and the age of the latest change. Type a few words to test matching without recording or using an API key. The test stops when closed. If the panel is missing, restore the meeting window, open **Show transcript**, and leave just one meeting transcript visible.

Minuta reads the visible English or Polish Teams interface through Windows UI Automation. A name marked **(?)** is tentative. The last visible speaker can lag behind the audio. After 15 seconds without a change, panel data becomes stale.

For a one-on-one call, enable **One-on-one** before recording. Enter the remote speaker’s name or let Teams identify them. Minuta can apply that name to earlier computer audio. A third speaker or multiple remote speakers return matching to individual turns. You can turn off Teams names in **Models and account**.

## During a meeting

Start with **New meeting**, optionally enter a title, then select **Start recording**. The meeting list collapses to make room for the transcript. The right toolbar opens up to two panels. A third replaces the older panel. Use **Settings** to hide or restore the panels, or **Esc** to close the most recent one.

Drag the dividers to resize panels. Double-click to reset the sidebar width, equalize stacked panels, or restore the hint to 30% of its column. The dividers also support the arrow keys.

### Hints and notes

**Prompts** lets you edit or reset the instructions for each task. Hints default to every 15 seconds and live notes to every three minutes. Automatic calls wait for new speech. **Get hint** and **Refresh** run immediately. Shorter intervals can increase costs. Minuta filters repeated suggestions and can include the last question and answer in hints.

For a single final summary, set live notes to **On demand** and enable **Summarize when the meeting ends**. This makes a separate request after new audio is recorded. If the full meeting exceeds the model’s context window, Minuta passes a running digest between chunks. The final result replaces the working notes only after completion.

### Meeting goal and topics

Open **Meeting goal and topics** before or during a call. Optionally describe your role and what you want to achieve, such as “I’m coordinating the release. Find out if we can ship on Friday.” Minuta saves the goal and topics with the recording and sends them to the hint model. You can change the goal as the conversation moves on.

Hints can suggest a reply, flag a gap in an answer, or stay quiet. For example, if the team has agreed on a test date but still needs a decision, the hint might ask who can approve the release. When you are listening to a story, **Nothing to add right now** is a normal result.

Add your own topics at any time. Each hint can add one new **Open** topic. Without a goal, a new automatic topic needs a quote from your side of the conversation. Partial answers keep a topic open. Select **Transcript excerpt** to check the evidence behind an update. A concrete answer can mark a topic **Covered**, and an explicit postponement can mark it **Deferred**. You can override the status or reopen the topic.

**Add files** accepts UTF-8 TXT, MD, and CSV files. Minuta searches them locally and sends up to four excerpts of 600 characters each, including filenames and line numbers, to hint and question models. If nothing matches, it uses the start of the files. **Detach** removes a file from future requests. Files detach when recording ends or the app closes. You can attach them again in history.

### Ask a question

Select **Ask a question**. Press **Enter** to send or **Shift+Enter** for a new line. **Prompt** edits the shared instructions for live and post-meeting questions. **Questions only** expands the question panel when two panels are open. **Both panels** restores the previous layout.

Paste, drop, or select a JPEG, PNG, or WebP image. Minuta converts it to JPEG locally with a maximum long edge of 2,048 pixels. Only the current question includes the image. Choose a model that supports images. **Retry** uses the current model and instructions. After reopening a meeting, reattach the image before choosing **Retry with image**.

Choose **Add question to notes** and **Add to notes** independently to include the question, answer, or both in `Minuta.md`. Removing a selection keeps the original in history. Images are excluded from notes.

## Review a transcript

Select **Stop** to save. A title you entered takes priority. Otherwise Minuta uses the summary title or a timestamp. Rename it in history with the pencil button. **Save** updates both the list and the Markdown heading.

Click a remote speaker in the transcript to correct the name or select **Others**. A channel-wide correction also covers earlier segments of a saved meeting and preserves manual edits. Speaker changes update the transcript and its Markdown copy. Regenerate notes separately to incorporate corrections.

Open **Quality** to review short, missing, unconfirmed, or unexpected-script turns. An **[unconfirmed]** marker means Minuta preserved a partial caption after receiving an empty final result. An empty result can also be noise.

- For OpenAI recordings, **Repair transcript before generating notes** is on by default. It reprocesses flagged clips from the latest segment, with up to two seconds of surrounding audio, the previous turn, and vocabulary. This incurs additional transcription charges. Automatic repair skips Whisper and Gemini recordings.
- Use **Transcribe again** for one clip, **Edit text** for a local correction, or **Undo change** for the last quality edit. The original transcript is kept in `transcript-original.txt`. Select **Regenerate notes** to refresh the full notes.
- **Compare with Teams** reads DOCX, VTT, or timestamped TXT locally. For TXT use lines like `[00:03:12] Alex · We approved the pilot.` Minuta estimates the time offset, suggests speaker matches and flags possible gaps. Review a proposed turn before adding it. Older mono recordings have approximate timing.

## History and follow-ups

Reopen a meeting to read notes, the transcript, or saved questions. **Follow up** links a new question to a specific answer. The model receives up to the last 48,000 bytes of transcript, recent notes, and up to six question and answer pairs totaling at most 12,000 characters. Earlier meetings may have no question history.

**Resume** records another segment with the current devices and models, preserving the timeline, notes, questions, and costs. Audio files are numbered from `audio-0002.wav`. Minuta backs up the earlier export as `Minuta-przed-0002.md` before updating it.

## Data and API costs

**Meetings folder** opens `%LOCALAPPDATA%\io.github.kamkie.minuta\Spotkania`. Each meeting has its own folder. New stereo WAVs use about 346 MB per hour. If a connection drops, local WAV recording continues and captions may have gaps.

| Feature | What it sends |
| --- | --- |
| Cloud transcription | Microphone and computer audio, language settings, vocabulary, and configured context |
| Hints, questions, live notes | Relevant transcript, current notes, instructions, and applicable excerpts or attachments |
| Full notes | Full transcript with times and speakers, title, languages, context, vocabulary, working and manual notes, and selected questions and answers |
| Update check | An HTTPS request to GitHub identifying the app version |

**Metrics** toggles audio levels, costs, and timing. Select the cost bar to see model calls, tokens, and successful response times. **Wait** measures the interval from new speech to an automatic request. **First text** and **Total** start when the request is made. **API costs** aggregates priced meetings by month or across history.

Minuta estimates each audio channel separately using the samples sent to the provider. OpenAI skips long silences. Gemini receives silence too. The app’s built-in estimates per minute are USD 0.017 for GPT Live Transcribe, USD 0.0045 for GPT Transcribe and repairs, USD 0.0064 on average for Gemini Transcribe Live, and zero API cost for local Whisper.

The estimate uses reported usage and the [built-in rate table](../src/pricing.rs). Unknown prices or missing usage produce partial totals. Taxes, discounts, free allowances, and requests without a server response are excluded. Post-meeting questions count toward the total but not the hourly average. Pauses are excluded from recorded time.

## Updates

Minuta 0.5.1 and later check [GitHub Releases](https://github.com/kamkie/minuta/releases) at startup and every six hours outside recording and saving. Select **Updates** below the meeting list to check manually. When a stable update is available, choose **Download** with the version number, then **Update and restart**. Finish recording and save drafts first.

Minuta compares the EXE size and SHA-256 digest with GitHub’s release metadata. It keeps the original path, so the filename can show an older version. Check the window title for the running version. If you need to roll back, close the app and rename the desired `Minuta-<version>-<id>.bak` backup to a separate `.exe` in the same folder.

On 0.5.0 or earlier, or with a read-only app folder, download the new EXE manually and close the previous copy before opening it. Saved meetings and settings remain in your Windows profile.
