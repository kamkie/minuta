# Minuta user guide

[Home](../README.md) · [Download](https://github.com/kamkie/minuta/releases/latest) · [Developer guide](../CONTRIBUTING.md)

[Setup](#setup) · [Teams](#teams-speakers) · [During a meeting](#during-a-meeting) · [Review](#review-a-transcript) · [History](#history-and-follow-ups) · [Data and costs](#data-and-api-costs) · [Updates](#updates)

## Setup

Download the Windows x64 EXE to a writable folder. Close an older copy before opening a new one. Minuta runs one instance at a time. Settings are stored in `%LOCALAPPDATA%\io.github.kamkie.minuta\desktop.json`.

The instructions below use English button names. To change the interface, select **EN** or **PL** next to Minuta, and choose **English** or **Polski**. Finish recording first. Minuta remembers the choice, keeps custom prompts, and leaves recorded speech and saved meetings in their original languages. Use the sun and moon buttons to change the theme.

### Accounts and models

In **Models and account**, choose a personal or work profile. Open **Accounts** from the key icon. Each profile has its own ChatGPT sign-in and API keys.

1. Select **Continue with ChatGPT** and authorize plan usage in the browser. Return to Minuta and check for **Using ChatGPT plan** and your email.
2. Choose **On device** for local Cohere captions or **Advanced** for Whisper or add a provider key for cloud transcription. ChatGPT plan usage covers OpenAI meeting analysis, including image questions on compatible models. Cloud audio and transcript repair still need a provider key.
3. In **Models and account**, select analysis models available to the signed-in account. Minuta preserves existing selections. Change any saved model that your plan cannot use.

Plan requests use the allowance or credits you have enabled in [ChatGPT usage settings](https://chatgpt.com/settings/usage). **Manage usage** opens those settings. When ChatGPT reports a plan limit, Minuta pauses plan requests. Select **Use ChatGPT plan** after the limit resets. To use an OpenAI API key instead, save it and select **Switch to paid API key**. This changes future OpenAI analysis requests for the profile. Minuta never retries a failed plan request against your key automatically.

**Sign out** removes local session tokens. Minuta keeps the registration for the next sign-in. Select **Use another ChatGPT account** after signing out to replace it. Windows protects ChatGPT sessions for the current Windows user alongside the app settings, outside the meetings folder.

Under **API keys**, save keys for any providers you want to use directly. Windows Credential Manager stores each key under `Minuta/<provider>/<profile>`. Saved keys take precedence over environment variables.

| Feature | Options |
| --- | --- |
| Live partial captions | OpenAI `gpt-live-transcribe`, Gemini Transcribe Live 1 or Gemini 3.5 Transcribe Live |
| Transcribe completed phrases | OpenAI `gpt-transcribe` or local Whisper |
| Conversation analysis, hints, questions, live notes, final summary | OpenAI, Gemini, or Claude |

Each profile remembers its transcription model and four analysis models. You can change the analysis models during a call. The transcript menu keeps the recommended options above, local Whisper and your saved choice handy. Select **Browse all provider models** to find additional transcription models. Search by name, filter by provider or choose **All uses** to see everything returned by the providers. Rows for other uses are informational. Select analysis models in their own fields, where the current selection and quick suggestions appear first.

Minuta loads cached lists immediately, checks for changes hourly outside recordings and fetches fresh lists after key changes. With analysis off, automatic checks cover cloud transcription providers only when cloud transcription is selected. If a refresh fails, the previous list stays available. You can enter a custom analysis model ID. IDs starting with `gemini-` or `claude-` select those providers. Other IDs select OpenAI. A listed model may still require access.

Open an analysis model picker to compare base input and output prices in USD per million tokens. **Refresh** checks model availability and, outside recordings, prices. The transcript setting shows the selected model’s per-channel rate and whether the provider lists it. Minuta keeps supported recording options available even when an account’s model list is incomplete. New speech protocols require app support.

For environment-based configuration use `OPENAI_API_KEY_PERSONAL`, `GEMINI_API_KEY_PERSONAL`, or `ANTHROPIC_API_KEY_PERSONAL`. Replace `_PERSONAL` with `_WORK` for the work profile. Personal Gemini and Claude profiles can also use unsuffixed variables. Removing a stored key leaves environment variables in place.

### Meeting mode

Choose **Models and account → Meeting mode** before recording. Use **Set as account default** to reuse your choice for that account. **Use account default** clears a temporary override. Existing setups keep their saved choices under **Advanced**.

| Mode | Speech | Analysis and review |
| --- | --- | --- |
| On device | Local Cohere Transcribe 2 | Hints and summaries can send text to your configured provider when enabled. Audio review is optional. |
| Private meeting | Local Cohere Transcribe 2 | Online analysis, online audio repair and Astra stay off, including after reopening or resuming a private recording. |
| Cloud live | Gemini Live 1 sends audio to Google using your API key | Uses the account’s analysis settings. Audio review is optional. |
| Advanced | Your saved model, including Whisper or GPT Live | Keeps the account’s automatic repair and Astra choices. |

Local transcription has no provider charge. Cloud transcription, analysis and audio review can consume provider credit or plan usage. Starting a private segment in an existing meeting makes the saved meeting private going forward.

### Astra meeting notes

With **On device**, analysis enabled and GPT-6.3 Astra selected for final notes, open **Models and account → Astra meeting notes**. Each account remembers its choice.

- **After Stop** is the default for every account. Astra starts the final note after Stop. Speaker labels can finish in parallel.
- **Astra Live · one session** uses your local Codex ChatGPT login. Minuta sends batches of eligible speech clips, captions and meeting context to OpenAI. One ephemeral Astra thread checks wording, updates topics and hints, and maintains a readable note in Live notes. At Stop Minuta finishes any outstanding turns and saves the note. An edit that invalidates the note can require another update on that thread. The live option consumes extra plan usage. Questions and voice commands use their existing routes.
- **Live drafts · text** is optional. Every four minutes Astra updates a working draft from completed speech, leaving the newest 30 seconds for later corrections. Find it below Topics in Live notes. Terra or your selected live analysis model keeps updating the board. Draft requests use the notes account and appear as **Astra drafts** in Metrics.
- **Live drafts + audio via Codex** adds an optional audio pass. Every 20 seconds the Codex account on this computer can send settled microphone and computer clips and vocabulary to OpenAI. This account can differ from the notes account. Completed corrections enter the transcript. Unchecked speech, including the last few seconds, keeps its local wording.

A completed topic merge retires suggestions targeting the merged topics. Without a title, Minuta combines the titles of the source and destination. Undo restores the previous title. Expired hints are labeled separately from outstanding questions.

At Stop, Minuta sends the last matching draft, the remaining speech and current meeting context to the final model. Changing text, speaker attribution or mute status in a covered turn invalidates the draft. If no matching draft is ready, Minuta sends the full transcript. Only the final note goes into the saved summary. Manual note regeneration always uses the complete transcript.

With live drafts, local speaker refinement can run alongside final notes. You can read the note while labels finish. Minuta applies the refined labels to the transcript and export after the note is ready. This does not rewrite the note. For a note based on the revised labels, regenerate it from the saved meeting.

### Astra transcription

After Stop, open **Quality → Review with Astra…**. Check the Codex account shown, then choose **Send for review** to send eligible speech from the last recording segment and your vocabulary to OpenAI using that Codex plan. Review runs in the background. You can switch meetings. Suggestions stay in memory until you apply or discard them or close Minuta.

Astra keeps manually assigned speaker names and skips manually edited text. If a batch cannot be read, its turns count as unresolved. If review stops after finding changes, **Partial review** shows the reason and keeps the finished suggestions.

Compare the saved wording with each suggestion. **Apply changes** updates the transcript in one undoable step. **Keep current transcript** discards the proposal. If you edit the transcript while waiting, start a new review. **Corrected** shows the original wording, and **Undo change** restores the previous version. Regenerate notes separately if needed.

For automatic checks, under **Models and account → Advanced**, choose **Astra transcription** for the selected profile. The default is **Off**. Your live transcriber stays the same, including Whisper or Gemini. You can use Astra with meeting analysis turned off.

- **Live + after Stop · ChatGPT via Codex** keeps GPT Live captions, local speaker tracking and your usual analysis model for hints and topics. Every 20 seconds Minuta checks for completed speech at least six seconds old. Astra corrects wording in the background. The analysis model can revisit changed citations after a ten-second pause, at most once every 90 seconds. Remaining checks run before the final note. Slow requests can delay updates. Stop allows up to 15 seconds for the current batch, then checks remaining speech. Minuta retries temporary connection failures with increasing delays. If Codex is missing, signed out, out of quota or otherwise unavailable permanently, corrections end for this recording, including at Stop. This mode replaces automatic paid audio repair, even if Codex fails. A warning appears and the existing transcript stays available. If you switch away from GPT Live, only the Stop pass runs.
- **After Stop · ChatGPT via Codex** uses the ChatGPT account signed in to Codex on this PC. This can differ from the account you use in Minuta for notes. Run `codex login status` to check the login method. You need a version of Codex with App Server audio support and access to GPT-6.3 Astra. Both Codex modes send audio directly to a temporary thread for each batch, and close the process when the pass ends. Usage counts toward your Codex plan. The **Audio** estimate includes its value at API rates, separately from API charges.
- **After Stop · OpenAI API key** uses this profile’s paid API key. Existing profiles with Astra enabled keep this setting. This option uploads binary WAV files with a one-hour expiry and requests deletion after every response.

All Astra options send recorded speech from the latest segment to OpenAI. Minuta processes microphone and computer audio separately in batches of up to 10 minutes or 128 turns. Later computer audio batches can start with up to eight short voice samples from that segment to help match speakers. Muted turns, voice commands, manual text edits and previously accepted audio retries are excluded.

The two After Stop options can change wording and speaker labels before the final note. The microphone stays **Me**. Confirmed names take priority. Minuta keeps the live timing and original recognition for comparison. Brief or overlapping voices and matches across separate uploads can be uncertain. Use **Undo** in transcript review to restore the version before the Stop pass, including any live corrections.

With either After Stop option, a successful pass replaces the usual post-Stop audio repair and local speaker pass. If Codex is unavailable, signed out, times out or fails during a batch, Minuta displays a warning and keeps completed results. It continues with your usual settings for the remaining turns, including paid audio repairs if enabled. Minuta never switches from Codex to paid Astra automatically. Earlier live checks and any completed requests still count toward **Audio**.

### Local transcription

For **Cohere Transcribe 2** and **Smart Turn 3.2**, install [uv](https://docs.astral.sh/uv/) and use PowerShell 7 on Windows x64. From the extracted source directory run `./cohere.ps1 -Destination 'D:\Programy\Minuta\cohere'` with your own EXE directory in place of `D:\Programy\Minuta`. The default destination is `dist/cohere`. The script prepares Python 3.13, transcribe.cpp and both models. Allow several GB of space. Restart Minuta and choose **On device** or **Private meeting**.

Minuta warms up one recognizer per recording, using Vulkan where available or CPU otherwise. It shares the recognizer between both channels. Drafts refresh roughly every second when the computer keeps up. Words that match across two passes appear at normal contrast. The dim tail can still change. Only completed phrases enter the transcript and feed analysis. A pause or eight seconds of continuous speech triggers a phrase check. For continuous computer or microphone speech, Cohere can move an unfinished sentence back into the preview at a timed sentence boundary or a clear pause. Muted commands and dictation keep their existing timing. It listens to that audio again with the following words. The previous row can shorten as the next one takes shape. When Smart Turn hears an unfinished thought at a pause, automatic hints wait another half second. Cohere detects language automatically. Vocabulary is available to Astra review.

For **Whisper**, use **Advanced** and follow these steps.

1. Download the source archive for your release, extract it, and run `./whisper.ps1` from its root in PowerShell 7. The script downloads whisper.cpp and the small q5_1 model and checks their SHA-256 hashes.
2. Copy the resulting `dist/whisper` folder next to the Minuta EXE. Keep them together if you move the app.
3. Choose **Whisper** and turn off **Hints, questions and summaries** for local meeting processing without an API account.

Whisper returns text after each phrase. Mixed-language speech can be harder to recognize. You can combine local transcription with cloud analysis if you want to send text to a model.

### Local speaker detection (experimental)

Turn on **Local speakers · Nemotron 3 + WhisperX** in **Models and account**. Select a computer output in **Audio**. The microphone stays **Me**. Manual names, one-on-one assignments and Teams matches take priority.

During recording, the **Live transcript** header shows the latest clear voice on the computer channel, even before the first words arrive. Nemotron uses 1.04 seconds of input buffering plus processing time. The number disappears during silence or overlap. Drafts use the voice from their own audio interval. A live label such as **Speakers 1 + 2 (?)** means both voices were heard in that turn. Short or uncertain turns may show **Others**.

Minuta can revise a completed turn’s speaker when more audio makes a voice clearer. For example, a short question between two answers may initially carry the first speaker’s number and switch a few seconds later. Manual turn assignments take priority.

When a mixed turn ends, Minuta shows the text right away. For English and Polish turns with measured timestamps, WhisperX then aligns the words to the audio in the background. The same turn updates in place with a line for each speaker. Unresolved overlaps stay **Others**.

With computer audio and speaker detection enabled, Minuta starts loading the first supported alignment model in the background a second after startup. This only loads local model files. It does not record audio. The model stays available for the first recording for up to ten idle minutes. Starting sooner reuses the load in progress. Later recordings load the model on demand.

During recording, select a speaker label or **Edit whole turn** and enter a name. Choose **Name Speaker 2**, for example, to apply it to earlier and later speech from that voice in this segment, including individual lines of split turns. To remove your assignment, select **Others** and then choose the same voice. **Save whole turn** assigns the entire selected turn to one person. Confirmed Teams matches can also name earlier speech. Ambiguous matches leave the voice numbered. Manual assignments take priority.

**On device** and **Private meeting** reuse the live speaker labels when the local speaker analysis reached the final computer turn. This saves a second scan before the note. For a more detailed pass choose **Quality → Improve speaker attribution**. An incomplete track still triggers the full pass.

In the other modes, Minuta normally analyzes the saved segment again before composing notes, preserving named splits. It matches voice numbers to the live timeline and can retry a short exchange when the second pass hears only one voice. Resuming starts fresh numbers for the new segment.

With the optional WeSpeaker model, Minuta also compares voices across nearby completed computer turns. A later correction can take tens of seconds while examples accumulate. The comparisons run locally. Minuta saves the timeline and labels, and discards the voice vectors. Running `speakers.ps1` installs the model. Minuta can also reuse the same model from the local pyannote folder.

The transcript pane, Markdown export and material for the final note show speaker changes on separate lines. A wording correction inside one speaker’s text keeps the split. Edits across speakers can remove it. Minuta keeps the turn ID, original words, corrections and recording range. The raw transcript file stays aligned with those turns. Use **Quality → Improve speaker attribution** for an older recording. Approximate timestamps, including Gemini transcription, support one label per turn.

For setup, install [uv](https://docs.astral.sh/uv/) and run `./speakers.ps1 -Destination 'D:\Apps\Minuta\speakers'` from PowerShell 7 in the source folder. Use the actual folder beside Minuta.exe. The installer prepares a Python 3.12 environment and downloads several GB of packages and models. Restart Minuta. Existing pyannote installations still work when the new runtime is absent.

Speaker analysis runs locally on the CPU. Labels appear in the text sent to your selected analysis models. Existing transcription and audio storage settings still apply. The local runtime uses [NVIDIA Nemotron 3 Diarization](https://huggingface.co/nvidia/Nemotron-3-Diarization) through a [third-party ONNX conversion](https://huggingface.co/trishtan/nemotron-3-diarization-onnx) with [WhisperX](https://github.com/m-bain/whisperX) and [Polish wav2vec2](https://huggingface.co/jonatasgrosman/wav2vec2-large-xlsr-53-polish).

### Overlapping speech

**Now** wraps each speaker’s live caption within the transcript pane. Once both turns arrive, Minuta orders them by start time. For overlapping recordings, each timestamp shows the start, a bar on a shared time scale and the end. Hover over the bar for milliseconds. These are capture boundaries, which can include a short pause. Older meetings use their saved audio index when it matches the transcript.

### Transcript corrections

Hover over the spelling check icon beside a turn to see what changed and why. A pencil identifies a manual edit. Click either icon to compare the original wording with the displayed text. Press Esc to close the details. When the selected languages use Latin script, Minuta can hide short, unexpected fragments locally. This includes a short Japanese kana fragment separated from the following words by a double space. The rest of the caption stays visible. Conversation analysis can correct high-confidence recognition mistakes in names or technical terms and offer the corrected term in **Add to vocabulary?**. Your edits take precedence. Hints, notes and Markdown use the displayed text. The meeting folder keeps original speech recognition text and correction history in `turns.json`.

### Audio and languages

Minuta selects one microphone for **Me** and one computer output for **Others**. It follows the Windows default for each channel until you set a priority. The Audio badge counts the active sources.

Open **Audio** and drag a device higher in its list or use the arrows. Minuta saves the order immediately and uses the first available device. For example, put your headset above the speakers. When the headset disconnects, Minuta uses the speakers and switches back when the headset returns. **Follow Windows** puts the current Windows default first again. Each channel has its own switch.

Minuta checks for changes every two seconds during setup and recording. A missing device keeps its rank and appears as **Offline**. Use × to forget it. Recording can start with one working channel. If all devices disconnect during a meeting, Minuta keeps the recording clock running and resumes capture when audio returns. Gaps during a switch can contain silence.

In **Audio → Microphone processing**, configure live microphone filtering without altering the saved stereo recording:

- **Speaker echo suppression** (on by default) compares microphone audio with recent playback before live transcription. You can switch it on or off during a meeting — for example, turn it off when using headphones.
- **Noise reduction** (OpenAI speech models) enables OpenAI’s microphone noise filter (**Off**, **Near-field** for headsets/close mics, or **Far-field** for desk mics and speakerphones). Changes apply live between utterances.
- **Detect quiet speech** (OpenAI, Cohere and Whisper) adapts to background noise, keeps a short lead-in and allows brief pauses.
- **Microphone boost (+12 dB)** (OpenAI, off by default) amplifies a quiet microphone up to fourfold for live transcription without changing the saved audio. Keep it off if speaker bleed leaks into your transcript.

Minuta also hides a duplicate microphone draft while the same phrase is visible on the computer channel. The stereo recording keeps both original channels. Headphones can help when room reflections still reach the microphone.

> [!IMPORTANT]
> System audio includes every application playing through the active output. Check your devices and let participants know before you start recording.

OpenAI live captions default to **Minimal** latency. Higher latency gives the model more context when switching languages.

Both Gemini models keep streaming on the same connection when Minuta requests a completed caption. Minuta looks for a 400 ms pause, accepts a shorter pause after 10 seconds, and requests a split after 15 seconds of continuous speech. This can split a sentence. Google controls when the final text arrives. These breaks help hints keep up with long turns, but do not identify different voices.

**Languages and vocabulary** starts with Polish and English. Search by Polish or English name or language code. When both languages are present, you can toggle **Mainly Polish with switches to English** for OpenAI. This preference is independent of the interface language.

- Each profile and the no-account mode have their own vocabulary.
- Choose **Add automatically**, **Suggest**, or **Manual only** separately for languages and terms. Automatic learning uses high-confidence matches from at least two separate turns. Speech providers can supply language tags. Term suggestions and further language recognition use conversation analysis. With analysis off, Minuta relies on provider language tags and manual vocabulary entries. During a call, use the arrows below the transcript to browse pending suggestions. Select **+** to add one, **×** to skip it or **↶** to undo the last addition. Select the range (for example **1–3 of 6**) to open the full list. Hover over the range for vocabulary totals, session additions and hidden suggestions. Newly added terms appear first in the dictionary with badges for automatic and manual additions. Pausing keeps the session count. Reopening a saved meeting starts a fresh count.
- Search ignores case and Polish accents. Clearing the search restores the list. Gemini uses the first 1,000 terms, in insertion order. OpenAI applies changes after a phrase, Gemini groups them during pauses, and Whisper uses them on the next recognition.

The microphone and computer meters span −60 to 0 dBFS with fast attack and gradual decay.

## Teams speakers

### Hold to talk

“Clear all hints” dismisses unpinned hints. Pinned hints stay visible.

During recording, hold **Hold to talk** in the recording bar, speak and release to send. Press **Esc** to cancel. Ask a question, dictate a note, add a topic or task, request a hint or say “Clear all hints.” The selected transcription service processes this audio. The live analysis model interprets the command. These requests can incur API charges.

Minuta separates the held microphone interval from the meeting audio and transcript. The transcript view interleaves timestamped private input from `voice-input.json`. This file stays separate from the shared transcript and Markdown export. Computer audio continues recording. **Teams keeps its own microphone setting.** Other people can still hear you when Teams is unmuted.

In **My notes**, use **Hold to dictate** to append speech directly. Release to keep it or press **Esc** to cancel. As with typed notes, saved dictation is included in the full export. While you hold, the recording bar shows the live text. Confirmations appear in the panel footer and disappear after 15 seconds.

In **Questions**, choose **Reply to this answer** on an earlier answer, then use **Hold to reply**. With no explicit selection the voice button follows the latest answer, or starts a question when the thread is empty. Your typed draft stays in the editor.

Click a speaker name to open a menu beside that turn. **Speaker** changes the attribution. For microphone speech, choose the label that describes how you were speaking. **Actions** lets you ask about the turn, use it in the current thread, save a note, create an action or run a command. Changing the label by itself runs no command.

**Actions → Reinterpret with Astra** sends the selected audio, language settings and vocabulary to OpenAI using the current Codex plan. Astra listens directly. Compare the result with the original, edit it if needed and choose **Apply correction**. Closing the menu leaves the transcript unchanged. This option works during a meeting and on saved turns. Private meetings keep online repair off.

Choose **Actions → Reinterpret this turn from audio** in the speaker menu during or after a meeting. Minuta sends the selected channel and time range to OpenAI gpt-transcribe for a separate, billed pass. To resolve sentences split across pauses, audio checks can include text and speaker labels from up to three nearby turns on each side on the same channel.

With transcript repair and automatic analysis or automatic notes enabled, the conversation memory model can also review the new reading, original recognition and context. This additional text request counts toward **Thinking**. Compare the preview and choose **Apply correction** or **Cancel**. The original words remain available. With analysis on, the board revisits the corrected turn. Manual edits are preserved.

A command Minuta cannot recognize appears in Questions when open. Otherwise it appears below Hints. Temporary notices count down for 15 seconds. With Hints closed, they use a separate footer below the live panels.

### Voice commands while muted

Before recording, switch on **Voice commands when muted in Teams** in **Models and account**. Use **Test Teams** to check the microphone indicator. Keep one desktop call visible, mute in Teams and wait for **Teams muted** before speaking. Hardware mute can cut off Minuta's microphone too. Teams speaker names and the transcript pane are optional.

Ask Minuta a question, request a hint, dictate a personal note or ask it to add a topic. You can also address Minuta directly to merge, cover, defer or reopen topics, or undo a merge. The model receives the current topic IDs, titles and status. For example, say “Minuta, add a topic about the migration deadline.” Answers appear in Questions. The live analysis model classifies muted speech when analysis is enabled, which may incur API charges.

**Me** is ordinary microphone speech. **Me (muted)** marks speech captured entirely during confirmed mute. **Me → Minuta** marks a recognized command. Both remain in the recording, transcript and Markdown export. Other participants did not hear them. Click a microphone label to correct it without running a command.

If Teams is minimized, the control is unreadable or the turn crosses a mute transition, Minuta can label speech as ordinary and skip the command. With analysis off, confirmed muted turns keep their muted label.

### Speaker names

Consistent Teams transcript matches for your microphone can supply your display name. Minuta keeps the local channel identity stable in the saved transcript.

Open the transcript in desktop Teams and keep the meeting window visible. **Test Teams** shows the last six visible entries and the age of the latest change. Type a few words to test matching without recording or using an API key. The test stops when closed. If the panel is missing, restore the meeting window, open **Show transcript**, and leave just one meeting transcript visible.

Minuta reads the visible English or Polish Teams interface through Windows UI Automation. If Teams flattens a name and a clock into one unmarked line in the middle of a turn, Minuta keeps an unfamiliar single word with the speech unless it has a login marker or a known speaker label. This can leave a new speaker unnamed. A name marked **(?)** is tentative. The last visible speaker can lag behind the audio. After 15 seconds without a change, panel data becomes stale.

For a one-on-one call, enable **One-on-one** before recording. Enter the remote speaker’s name or let Teams identify them. Minuta can apply that name to earlier computer audio. A third speaker or multiple remote speakers return matching to individual turns. You can turn off Teams names in **Models and account**.

## During a meeting

Start with **New meeting**, optionally enter a title, then select **Start recording**. The meeting list collapses to make room for the transcript. The right toolbar opens up to two panels. A third replaces the older panel. Use **Settings** to hide or restore the panels, or **Esc** to close the most recent one.

Drag the dividers to resize panels. Double-click to reset the sidebar width, equalize stacked panels, or restore hints to 55% of its column. The dividers also support the arrow keys.

### Hints and notes

In **On device**, automatic updates during continuous remote speech, including when the last analysis labeled the meeting a discussion, are grouped at intervals of 8 seconds for Fast, 16 for Balanced and 32 for Economy. Local speech, a question mark, two seconds of silence from the computer, manual hints and pending note edits can trigger earlier analysis. Stop processes remaining changes.

Select **Get hint** to ask for a suggestion even while listening or waiting for an answer. The current live caption can help with an unfinished sentence. Outside passive listening, **Fast** (the default) starts analysis immediately after a completed turn. **Balanced** groups turns for 900 ms and **Economy** for 1.8 seconds. A completed remote question can bypass this wait. Minuta includes unfinished captions as context when a turn is ready or when you request help. Caption changes alone do not start analysis. A private hint can appear while you speak, as soon as the model returns its hint list and before the rest of the topic update arrives. Additional requests can increase API costs. Turn off **Suggest follow-ups while listening** for quieter presentations or choose **On demand** for manual hints only. Topics use completed turns. Conversation analysis can update or close a topic even when hints are off.

Choose **Live analysis · Topics and Hints** in **Models and account**. One model reads the current batch and returns topic updates, live notes and timely suggestions in one response. It can update the board without offering a hint. Minuta uses your existing Topics model and its effort setting for this shared request. Questions and final notes keep their separate models.

Minuta estimates your role and what you want to achieve as people speak. It keeps draft follow-ups as the speaker adds details. With automatic hints and **Suggest follow-ups while listening** enabled, Minuta can review the drafts together while you speak. A new draft can trigger one extra request even if the room goes quiet. The model can drop an answered question and ask about a remaining gap. For example, when you’re leading a design review it might ask for the trade-off behind a choice. When you’re presenting the design it might help you explain that trade-off.

An automatic goal can change as the conversation becomes clearer. **Accept** or edit it to keep your wording. Use **Steer** in the question panel for private, meeting-specific guidance. **My notes** still provides personal context.

Each supported text model has an **Effort** menu. Minuta remembers the selection separately for each account, task and model, even when two tasks use the same model. **Auto** shows Minuta's choice for latency-sensitive tasks. **Default** lets the provider decide. A change applies to the next request.

Open **Prompts** and edit **Topics and live notes** for the facts and follow-ups to capture. Edit **Hints** for what to say next. Existing custom prompts are preserved. **Prompts** also lets you edit wording preferences, include the latest question and answer, and choose **With new turns** or **On demand**. Automatic updates follow changes in the conversation. Live notes update with completed turns and edits to **My notes**. Minuta combines pending changes into one batch. Only one live analysis request can be in flight. A direct question or an explicit refresh can bring the next update forward. Automatic mode also processes outstanding turns when you stop. Choose **On demand** to request hints manually. When catching up after a long gap, analysis may need multiple requests.

The hints pane can show several different options, including replies, follow-ups, reminders and challenges. Select a linked hint to see the corresponding topic and its evidence. **Why?** shows brief context. **Collapse** gives more room to hints in the stacked layout.

One spinner and timer in **Hints** show live analysis activity. When you hide Hints, the indicator moves to **Live notes**. Each suggestion has its own expiry bar. Hover over the list to hold incoming suggestions and countdowns while you read. Analysis continues and confirmed answers can still retire unpaused hints.

Live analysis chooses the lifetime by importance. Low priority gets 15–30 seconds, normal gets 30–60 seconds and high gets 60–120 seconds. The default is 30 seconds. Unpaused hints disappear even during hover when their topic closes or Minuta recognizes that they were answered, superseded or challenged. Conversation analysis checks both standalone and topic-linked hints against new transcript evidence. A completed suggestion can disappear while its topic stays open. Minuta remembers the last twelve resolved suggestions with their evidence so the next hint can build on completed work. Editing away the evidence clears the corresponding resolution.

Click a hint’s countdown to keep its wording and pause that hint after you move the pointer away. Click again to resume with the remaining time. Pausing a standalone hint pins it to a topic. **New wording** refreshes unpaused hints. **Dismiss** hides an unwanted suggestion and leaves its topic open. **Undo** restores the suggestion.

Select the history icon above the live hints or **Hint history** in a saved meeting. Search the meeting’s past suggestions by wording or explanation. The list includes expired and addressed suggestions with their original times. Earlier meetings show the entries retained in their local `topics.json`.

### Live notes

Say “Zanotuj, że test trwał 30 sekund” or “Note that the test took 30 seconds” on your microphone. **Spoken notes** displays the requested fact after the next conversation analysis. The model uses the language of the request. Summary generation receives the requested measurements. Spoken interface commands such as “Zrób countdown” do not start a timer or create an action item. When you discuss Minuta itself, summaries can distinguish recorded model usage, cache rates, costs and timings from estimates in the transcript.


The notebook icon shows or hides one panel during recording. Select a section heading to fold or expand it. On smaller screens, drag the divider between hints and notes to give either more room.

- **My notes** holds your own text and the questions and answers you chose to include. Select text and choose **Use selection as topic** to start a draft. Your original text stays in place.
- **Topics** shows the current understanding of each subject and labels decisions, actions, proposals and issues. **Unanswered**, **Partial answer** and **Answered** apply to individual spoken questions. A topic can stay open after one of its questions has been answered. Expand **Discussion history** to see a timeline. Click the time to read the quotation, or ↗ to jump to the transcript. **Refresh** reviews recent turns.
- **Private Q&A** groups your question and Minuta’s answer under the related topic. Unmatched exchanges have their own section. Choose **Ask privately** on a spoken question to draft a private question. Choose **Ask a follow-up** to continue a private thread. The composer shows the target. Use **×** or **Esc** to detach it and keep your draft. **Enter** sends and **Shift+Enter** inserts a new line. An AI response leaves the meeting question open until the participants address it. You can add selected content to your notes.
- With **Use the latest question and answer in hints** and automatic hints enabled, completing a question triggers a hint refresh. A refined suggestion links back to the exchange. Choose **Compare previous hint** to see what changed.
- **Hints** highlights timely suggestions from Topics. Each has its own countdown. Expiry leaves a suggestion as **Unaddressed** in its topic. **Show as hint** brings it back. **Addressed** records your confirmation. When Minuta detects a participant’s answer, the observation links to the quoted turn, even if the hint has already timed out.

Computer speech participates in live topics and hints even when speakers overlap. Microphone-only recordings use individual coaching.

The hints header shows when Minuta is listening, processing, waiting, retrying or paused. With metrics enabled, a countdown appears for pending work and changes to a status when the interval expires. Each visible hint keeps its own lifetime.

With automatic analysis running, edits to **My notes** are sent as personal context after a short pause. Hints and questions can use the current text immediately. For live OpenAI analysis, Minuta opens a Responses WebSocket with storage disabled. Both the ChatGPT plan and an API key support this. The first request defines Minuta v1, a compact event format. Later requests carry new or corrected turns and changes to topics, hint visibility, guidance and private steering. Minuta reuses earlier suggestions by ID. The assistant sends new or revised hints first and returns only changes to the board. An empty response object acknowledges a turn. An expired hint stays in history for later resolution. Existing cards retire when their topic closes. A new question can still get a fresh hint on an automatically covered topic. Mark a topic covered yourself to stop suggestions on it. A question using the same model can use that context. A different model gets the current board, notes and recent turns. On the ChatGPT plan, requests run one at a time. After a disconnect, a token refresh or a private reply that consumes the connection’s last response ID, Minuta sends the completed board conversation with the next update. Private answers stay out of that history. Subsequent updates send changes again. The replay history lives in memory for the current meeting and sign-in. Switching billing sources or changing the board model starts a fresh snapshot.

In **Models → Compact OpenAI context at**, choose 32k, 64k, 96k, 128k, 192k or 272k input tokens. The default is 272k. Once a response reports at least that many input tokens, the next board update uses the current topics, guidance and recent speech as a fresh starting point. Earlier transcript entries and saved hints stay on your device. A lower threshold reduces repeated input at the cost of less verbatim context. When a socket is unavailable, Minuta can stream over HTTP using the same billing source.

Claude and Gemini stream live analysis and question responses over HTTP. Answers appear as text arrives. Minuta applies topic changes and hints after it receives a complete update. Claude can cache the analysis instructions and the transcript prefix for questions. Gemini can automatically reuse matching prefixes. For Gemini 2.5 and 3.x, Minuta also requests a five-minute cache of the analysis instructions and goal after the same prefix appears twice. If that cache is unavailable, analysis can continue with the full prompt. Cache hits depend on the model, input length and timing. Provider charges for creating or storing a Gemini cache are outside the token estimate.

With analysis off, you can still write notes and track topics manually.

For a single final summary, set live notes to **On demand** and enable **Summarize when the meeting ends**. This makes a separate request after new audio is recorded. If the full meeting exceeds the model’s context window, Minuta passes a running digest between chunks. When full notes are off, the Markdown export includes the live board. A completed final summary takes its place in the export.

### Meeting goal and topics

Before a call, open **Meeting goal and topics**. During recording, expand **Meeting goal** above **My notes**. Choose **Set manually** or **Change** to edit the goal, then **Done** to save. When analysis identifies the purpose of the meeting, Minuta fills an empty goal and displays it beside the title. Expand **Meeting goal** for **Accept**, **Edit** and **Dismiss**. Clearing or dismissing it leaves the field empty. **Suggest from discussion** requests another suggestion for review. **Reference files** expands separately. The goal, topics, evidence, suggestions and pins are saved in the meeting’s local `topics.json`.

Expand a topic and choose **Merge into…**, then choose the topic whose title you want to keep. You can also ask to combine two topics in Questions. **Review merge** shows the direction and the history counts. **Merge** groups their evidence, tasks, open questions and private threads. **Undo merge** reverses the latest merge and keeps subsequent updates.

With **Hold to talk** or a selected turn’s **Actions → Run as command**, say “Merge Audio cost and Thinking cost into Koszt” to move both into the existing Koszt topic immediately. If Koszt is new, Minuta renames the first topic as part of the merge. **Undo merge** restores one source at a time. You can also ask Minuta to mark a topic covered, defer it, reopen it or undo the last merge. The command model receives the current topic IDs, titles and status.

During a presentation, Minuta can track the subjects being discussed even without a goal or a spoken question. Each topic shows what the speaker said and any remaining questions.

Topics keep their insertion order across status changes and private follow-ups. Use the filters to narrow the list. Asking about database products, schema design and indexing can open several separate issues. A list of products answers only one. An explicit “I did not design the schema” answers another. A brief change of subject leaves the gaps open. Minuta can stay quiet while you are listening or waiting for an answer. The **Info** filter shows informational topics. Topics follow both sides of the conversation, including presentations. The goal helps rank hints. When the computer channel falls silent, suggestions can resume during solo work. Checks on the same test can share one hint. **Tested · Result unknown** records an attempt when the speaker has yet to confirm the result.

- Select **＋ Add topic** once. Enter a title and press **Enter** or **Add**. Use **Cancel**, **×** or **Esc** to exit. **Restore draft** recovers the cancelled text within the meeting.
- **Get hint** suggests how to return to the subject.
- **Mark covered** moves the topic to **Covered**. **Defer** moves it to **Later**. **Reopen** returns it to **Open**.
- **Remove topic** removes the subject and its related notes. You can undo the latest manual status change or removal.

**Reference files** accepts UTF-8 TXT, MD and CSV files, such as a release plan or a career path. Choose **Add folder** to attach supported files directly inside the selected directory. Subfolders are skipped. Minuta ranks excerpts locally using the recent transcript, goal, questions and open gaps. It sends up to four matching excerpts of 600 characters each, including filenames and line numbers, to live analysis and questions. **Detach** removes a file from future requests. Files detach when recording ends or the app closes. You can attach them again in history.

### Ask a question

During recording, type a direction such as “Watch for commitments without an owner” and select **Steer**. Minuta uses it for live hints and private answers throughout this meeting. If speech is available, Minuta requests a hint immediately. **Replace direction** applies new text. **Clear** removes the direction. The direction is private live context and stays out of the transcript, saved Q&A and final notes.

Hints and questions use the same meeting context. A private question can stream while live analysis continues. **Use the latest question and answer in hints** controls whether that exchange informs future hints. Minuta keeps the local board and transcript when it refreshes model context after a correction, a change in private context or a long conversation.

Select **Ask a question**. Press **Enter** to send or **Shift+Enter** for a new line. **Prompt** edits the shared instructions for live and post-meeting questions. **Questions only** expands the question panel when two panels are open. **Both panels** restores the previous layout.

Paste, drop, or select a JPEG, PNG, or WebP image. Minuta converts it to JPEG locally with a maximum long edge of 2,048 pixels. Only the current question includes the image. Choose a model that supports images. **Retry** uses the current model and instructions. After reopening a meeting, reattach the image before choosing **Retry with image**.

Choose **Include question in meeting note** and **Include answer in meeting note** independently to include the question, answer, or both in `Minuta.md`. Removing a selection keeps the original in history. Images are excluded from notes. The selection appears in the full export. Your editable text in **My notes** stays unchanged.

## Review a transcript

Select **Stop** to save. The status bar shows the current step and elapsed time while Minuta saves the audio, checks the transcript and prepares any requested notes. If you try to close Minuta early, a red warning explains what is still running. Dismissing that warning leaves the progress indicator visible. Wait until processing finishes before closing Minuta.

While notes are being prepared, the heading shows the title from the meeting list. If you left it blank, Minuta shows the meeting date and time until a summary title is available. A title you entered takes priority. Rename it in history with the pencil button. **Save** updates both the list and the Markdown heading.

Click a remote speaker in the transcript to correct the name or select **Others**. A channel-wide correction also covers earlier segments of a saved meeting and preserves manual edits. Speaker changes update the transcript and its Markdown copy. Regenerate notes separately to incorporate corrections.

The saved meeting opens on **Note** for a quick overview. **Details** contains supporting evidence, personal notes, selected questions and answers, and usage costs. **Topics** opens the board with filters for status, actions and spoken questions. With no final summary the app opens the board if available, then falls back to personal notes. Use **Questions** for private exchanges, **Transcript** for the timeline, **Hint history** for earlier suggestions and **Quality** for diagnostics.

Open **My notes** to edit your own text after a meeting. Minuta saves your changes locally as you type. **Save** writes pending edits immediately and **Revert** restores the last saved text. The full Markdown export includes your notes. If you also edited that section outside Minuta, check the export separately. **Regenerate notes** in Quality updates the AI summary when you choose.

In **Transcript**, drag the scrollbar to move through a saved meeting or jump to a timestamp from Topics. Select the underlined speaker, then **Actions → Reinterpret this turn from audio** to preview a correction for that turn.

Select **Quality** to review short, missing, unconfirmed, or unexpected-script turns. An **[unconfirmed]** marker means Minuta preserved a partial caption after receiving an empty final result. An empty result can also be noise.

- For OpenAI recordings, **Check and repair the transcript** is on by default. Live analysis can flag missing numbers, conflicting measurements, ambiguous units, clipped names and uncertain wording. Minuta starts checking selected clips in the background once they have been saved. It matches results to the original words, channel and timestamps before applying them after Stop. Short names may use nearby speech for context. Automatic audio repair skips Whisper and Gemini recordings.
- With automatic analysis enabled, the conversation model proofreads the latest recording segment in batches. It compares the original wording, earlier corrections and new audio readings. For suspected omissions or broken sentences Minuta can check the audio again, including adjacent speech from the same speaker. Manual edits stay in place. Minuta groups changed turns when updating topics before generating the note. Proofreading uses the configured model account. Audio checks use the OpenAI API and incur transcription charges.
- Use **Transcribe again** for one clip, **Edit text** for a local correction, or **Undo change** for the last quality edit. The original transcript is kept in `transcript-original.txt`. Select **Regenerate notes** to refresh the full notes.
- **Compare with Teams** reads DOCX, VTT, or timestamped TXT locally. For TXT use lines like `[00:03:12] Alex · We approved the pilot.` Minuta estimates the time offset, suggests speaker matches and flags possible gaps. Review a proposed turn before adding it. Older mono recordings have approximate timing.

With the local speaker runtime installed, select **Improve speaker attribution** in **Quality** to reanalyze the entire computer channel and cluster voices across the recording. Only unnamed and numbered automatic labels are eligible. Manual names and Teams matches stay intact. Use **Undo change** to revert or **Regenerate notes** to refresh the summary.

### Actions and results

The **Actions** filter collects personal tasks and actions across topics. Mark an item done or reopen it. A failed test finishes the attempt and keeps the reported issue available for follow-up. **Questions** gathers spoken questions, including tentative answers and questions where a speaker explicitly said the answer was unknown. Observation-only topics can appear as **Informational**.

The **Note** tab starts with a 30-second **TL;DR** and a concise account of key outcomes, open questions and next steps. **Export note** saves both layers to a separate Markdown file. **Details** keeps supporting evidence and timestamps. **Full export** opens the folder containing Minuta.md.

## History and follow-ups

Select **Copy path** beside **Pause** during recording or beside **Meeting files** afterwards to copy the full folder path of the open meeting. The last part of the path is the meeting ID. In narrow windows, look for the two overlapping sheets.

Reopen a meeting to read notes, the transcript, or saved questions. **Follow up** links a new question to a specific answer. The model receives up to the last 48,000 bytes of transcript, recent notes, and up to six question and answer pairs totaling at most 12,000 characters. Earlier meetings may have no question history.

**Resume** records another segment with the current devices and models, preserving the timeline, notes, questions, and costs. New segments are numbered from `audio-0002.flac`. Minuta backs up the earlier export as `Minuta-przed-0002.md` before updating it.

## Data and API costs

**Meetings folder** opens `%LOCALAPPDATA%\io.github.kamkie.minuta\Spotkania`. Each meeting has its own folder. Minuta records stereo WAV audio (about 346 MB per hour). If a connection drops, recording continues and captions may have gaps.

When you stop, Minuta compresses the new segment to lossless FLAC (`audio.flac` for the first segment). Keep room for both files during conversion. Minuta compares every decoded sample with the WAV before removing it. If conversion fails, Minuta keeps the WAV and shows a warning. Earlier WAV recordings remain unchanged and work alongside new FLAC segments.

| Feature | What it sends |
| --- | --- |
| Cloud transcription | Microphone and computer audio, language settings, vocabulary, and configured context |
| Live analysis | Transcript turns, notes, goal, topics and reference excerpts. When suggestions are active the same request can include recent hints and resolutions, model diagnostics, up to 2,000 characters of live captions and the latest private exchange if enabled. |
| Questions | Relevant transcript, goal, topic memory, notes, instructions and applicable excerpts or attachments |
| Full notes | Goal and topic memory, full transcript with times and speakers, title, languages, context, vocabulary, working and manual notes, and selected questions and answers |
| Update check | An HTTPS request to GitHub identifying the app version |

**Metrics** toggles audio levels, costs, and timing. On wide screens, costs appear beside the audio levels. With less space they appear underneath. Select the cost bar to see model calls, tokens, and successful response times. **Wait** measures the interval from new speech to an automatic request. **First text** and **Total** start when the request is made. **API costs** aggregates priced meetings by month or across history. ChatGPT plan calls count toward token and request totals and are excluded from estimated API charges. Check ChatGPT for actual plan and credit usage.

The meeting bar shows four values during recording and after Stop. **Audio** includes transcription and audio repairs. **Thinking** covers all model calls, including live analysis, proofreading, final notes and later questions. ChatGPT plan calls are estimated at API prices. **Cache hit** is the percentage of all measured input tokens served from cache. **Cumulative rate** divides Audio plus Thinking by the recorded hours, excluding pauses. A dash means the value is unavailable. A ≥ sign marks a partial estimate. Select the bar for details by task. The spending history and Markdown export keep the separate billing totals.

Minuta saves each new estimate at request time. For older plan-only tasks it estimates from saved token totals, the average input size and current rates. Older reports lack cache-write counts, so these estimates omit any write surcharges and may be low. Older tasks that mix billing sources lack separate token counts, so the equivalent is marked partial.

**Live analysis cache** shows the share of input tokens served from cache. Older sessions can also show **Hint cache** for previously separate hint requests. Select the cost bar to see each model’s percentage next to its cost. Period totals divide all cached input tokens by all input tokens for that task. A measured zero shows as **0.0%**. The percentage is hidden when there are no measured input tokens. **Transcript** covers the selected speech model. **Transcript repair** shows the cost and duration of clips processed again by `gpt-transcribe`. Both charges count once toward the total. Text corrections made during conversation analysis appear under **Live analysis · Topics and Hints**.

For slow launches, check `%LOCALAPPDATA%\io.github.kamkie.minuta\app.log`. The `startup_setup` and `startup_ready` times both start when Minuta enters its main function. They mark native setup and the point when the interface unlocks. Account checks and audio device detection run in parallel. The meeting list loads in the background. The `accounts`, `devices` and `history` times measure each operation separately. Opening a meeting loads its transcript and notes.

For recording issues, open **Meeting files** and read `app.log`. Each line is a timestamped JSON event. Look for `speech_pause` and `speech_limit` when checking Gemini turn boundaries, and `speech_final` for the provider response. Use `mode` and `request_id` to pair the start and end of concurrent requests. For live analysis, the board and any hint lifecycle events share the same request ID. The event `analysis_finished` gives the phase and saved topic count. For hints, `hint_requested` marks a click, `hint_deferred` and `hint_skipped` give the reason for a delay or skip, and `hint_lifecycle` records the first and latest changes, request start, first visible hint and completion in milliseconds. The `manual` flag identifies requested hints. Compare `proposed` with `shown` to check filtering. The `held` flag records hover delays. `outcome` distinguishes displayed hints, silent responses, filtered suggestions and checks without suggestions. A silent or filtered result has no visible time. Hover can delay publication until after completion.

Each `hint_lifecycle` event in the meeting’s `app.log` includes the candidate index and first decisive rule. `echo` marks a match with speech or a question. `reply_suppressed` means the current conversation state blocked a reply. `batch_duplicate` points to another candidate via `related_candidate`. `new`, `update` and `unchanged` distinguish a new card, an edit and a retained card. A `history` index links to the zero-based hint history row in `topics.json`.

**Meeting events.** Open `meeting-events.jsonl` beside `app.log` for the meeting timeline. Match `request_id` and `request_start_ms` to see the proposed wording and topic alongside the decision, including hints the interface filtered. The timeline also records recording state, board updates, hint interactions, goal changes and voice routes. It can contain private meeting content. The separate startup log stays technical. Each meeting log rotates at 2 MiB and retains one previous file with suffix `.1`.

Minuta estimates each channel separately using the samples sent to the provider. OpenAI skips long silences. Gemini receives silence too. The Gemini estimate assumes 25 audio tokens per second and 175 output tokens per minute. Whisper runs locally with zero API cost.

With a configured cloud provider, Minuta checks the public [LiteLLM price list](https://github.com/BerriAI/litellm/blob/main/model_prices_and_context_window.json) daily outside recordings. This download from GitHub sends no API keys, model selections or meeting data. Minuta saves the last successful list locally and uses built-in estimates for missing entries where available. Rate changes leave saved charges intact.

**Live LLM** covers conversation analysis, hints, live notes and questions asked during recording. **Live rate** combines those charges with transcription per recorded hour, excluding pauses and repair audio. **Final note** includes transcript proofreading and processing long meetings in parts. Select the cost bar to see **Transcript proofreading** separately. Final notes and post-meeting questions count toward the total. **Other LLM** covers charges without a known task.

Unknown prices or missing usage produce partial totals. Taxes, discounts, free allowances, and requests without a server response are excluded.

At the end of each recording segment, `capture_timing` in the meeting log reports microphone and computer timing separately. Divide the frame counts by 24,000 for seconds.

- `trimmed_frames` counts samples dated before recording started or resumed.
- `input_frames` counts incoming samples after resampling and trimming, including silent samples.
- `discarded_frames` counts input lost to late or overlapping packets or a writer backlog.
- `gap_frames` counts jumps forward when a packet arrives, including startup delay. It excludes trailing silence before pause or stop. Computer audio can have long gaps when nothing is playing.

## Updates

Minuta 0.5.1 and later check [GitHub Releases](https://github.com/kamkie/minuta/releases) at startup and every six hours outside recording and saving. Select **Updates** below the meeting list to check manually. When a stable update is available, choose **Download** with the version number, then **Update and restart**. Finish recording and save drafts first.

Minuta compares the EXE size and SHA-256 digest with GitHub’s release metadata. It keeps the original path, so the filename can show an older version. Check the window title for the running version. If you need to roll back, close the app and rename the desired `Minuta-<version>-<id>.bak` backup to a separate `.exe` in the same folder.

With a read-only app folder, download the new EXE manually and close the previous copy before opening it. Saved meetings and settings remain in your Windows profile.
