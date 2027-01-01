# Set up Minuta

[First meeting](USER_GUIDE.md) · [Local speech](#local-transcription) · [Accounts](#accounts-and-models) · [Audio](#audio-and-languages) · [Teams](#teams-speakers) · [Speakers](#local-speaker-detection-experimental) · [Updates](#updates)

Download the Windows x64 EXE to a writable folder. Close an older copy before opening a new one. Minuta runs one instance at a time. Settings are stored in `%LOCALAPPDATA%\io.github.kamkie.minuta\desktop.json`.

The instructions below use English button names. To change the interface, select **EN** or **PL** next to Minuta, and choose **English** or **Polski**. Finish recording first. Minuta remembers the choice, keeps custom prompts, and leaves recorded speech and saved meetings in their original languages. Use the sun and moon buttons to change the theme.

## Meeting mode

Choose **Models and account → Meeting mode** before recording. Use **Set as account default** to reuse your choice for that account. **Use account default** clears a temporary override. Existing setups keep their saved choices under **Advanced**.

| Mode | Speech | Analysis and review |
| --- | --- | --- |
| On device | Local Cohere Transcribe 2 | Hints and summaries can send text to your configured provider when enabled. Audio review is optional. |
| Private meeting | Local Cohere Transcribe 2 | Online analysis, online audio repair and Astra stay off, including after reopening or resuming a private recording. |
| Cloud live | Gemini Live 1 sends audio to Google using your API key | Uses the account’s analysis settings. Audio review is optional. |
| Advanced | Your saved model, including Whisper or GPT Live | Keeps the account’s automatic repair and Astra choices. |

Local transcription has no provider charge. Cloud transcription, analysis and audio review can consume provider credit or plan usage. Starting a private segment in an existing meeting makes the saved meeting private going forward.

For a first recording, follow the row that fits your meeting. For details about optional review and account usage, see [Astra options](MEETING_TOOLS.md#astra-meeting-notes) and [data and costs](DATA_AND_COSTS.md).

## Local transcription

Minuta needs separate model files for local speech. Get the **Source code (zip)** for your version from [Releases](https://github.com/kamkie/minuta/releases), or use the [current source](https://github.com/kamkie/minuta/archive/refs/heads/main.zip) for a build from main. Extract it and open PowerShell 7 in the folder containing the scripts.

### Cohere for On device and Private meeting

1. Install [uv](https://docs.astral.sh/uv/) and allow several GB for the runtime and models.
2. Run the following command, replacing the example folder with the location of your Minuta EXE.

   ```powershell
   ./cohere.ps1 -Destination 'D:\Apps\Minuta\cohere'
   ```

3. Check that the **cohere** folder sits beside the EXE. Restart Minuta and choose **On device** or **Private meeting** in **Models and account**. Before you run the installer again, close Minuta. It can keep the models in use for up to 10 minutes after a recording.

The installer prepares Python, the transcription engine and both models. Cohere detects language automatically. Dim words can still change as you speak. A phrase can move to the next line as the recognizer hears how the sentence ends. Only completed phrases enter the transcript.

### Whisper

In builds with a meeting mode picker, choose **Advanced**. In older builds, use the transcription picker directly.

1. Download the source archive for your release, extract it, and run `./whisper.ps1` from its root in PowerShell 7. The script downloads whisper.cpp and the small q5_1 model and checks their SHA-256 hashes.
2. Copy the resulting `dist/whisper` folder next to the Minuta EXE. Keep them together if you move the app.
3. Choose **Whisper**. For local processing, set **Astra transcription** to **Off** and turn off **Hints, questions and summaries**.

Whisper returns text after each phrase. Mixed-language speech can be harder to recognize. You can combine local transcription with cloud analysis if you want to send text to a model.

## Accounts and models

In **Models and account**, choose a personal or work profile. Open **Accounts** from the key icon. Each profile has its own ChatGPT sign-in and API keys. For a provider key, skip to [API keys](#api-keys).

### ChatGPT plan

1. Select **Continue with ChatGPT** and authorize plan usage in the browser. Return to Minuta and check for **Using ChatGPT plan** and your email.
2. Choose **On device** for local Cohere captions or **Advanced** for Whisper or add a provider key for cloud transcription. ChatGPT plan usage covers OpenAI meeting analysis, including image questions on compatible models. Standard cloud transcription and paid clip repair need a provider key. [Astra review](MEETING_TOOLS.md#astra-transcription) has separate account options.
3. In **Models and account**, select analysis models available to the signed-in account. Minuta preserves existing selections. Change any saved model that your plan cannot use.

Plan requests use the allowance or credits you have enabled in [ChatGPT usage settings](https://chatgpt.com/settings/usage). **Manage usage** opens those settings. When ChatGPT reports a plan limit, Minuta pauses plan requests. Select **Use ChatGPT plan** after the limit resets. To use an OpenAI API key instead, save it and select **Switch to paid API key**. This changes future OpenAI analysis requests for the profile. Minuta never retries a failed plan request against your key automatically.

**Sign out** removes local session tokens. Minuta keeps the registration for the next sign-in. Select **Use another ChatGPT account** after signing out to replace it. Windows protects ChatGPT sessions for the current Windows user alongside the app settings, outside the meetings folder.

### API keys

Under **API keys**, save keys for any providers you want to use directly. Windows Credential Manager stores each key under `Minuta/<provider>/<profile>`. Saved keys take precedence over environment variables.

### Model choices

| Feature | Options |
| --- | --- |
| Live partial captions | Local Cohere, OpenAI `gpt-live-transcribe`, Gemini Transcribe Live 1 or Gemini 3.5 Transcribe Live |
| Transcribe completed phrases | OpenAI `gpt-transcribe` or local Whisper |
| Conversation analysis, hints, questions, live notes, final summary | OpenAI, Gemini, or Claude |

Each profile remembers its transcription model and its analysis models. You can change the analysis models during a call. The transcript menu keeps the recommended options above, local Whisper and your saved choice handy. Select **Browse all provider models** to find additional transcription models. Search by name, filter by provider or choose **All uses** to see everything returned by the providers. Rows for other uses are informational. Select analysis models in their own fields, where the current selection and quick suggestions appear first.

Minuta loads cached lists immediately, checks for changes hourly outside recordings and fetches fresh lists after key changes. With analysis off, automatic checks cover cloud transcription providers only when cloud transcription is selected. If a refresh fails, the previous list stays available. You can enter a custom analysis model ID. IDs starting with `gemini-` or `claude-` select those providers. Other IDs select OpenAI. A listed model may still require access.

Open an analysis model picker to compare base input and output prices in USD per million tokens. **Refresh** checks model availability and, outside recordings, prices. The transcript setting shows the selected model’s per-channel rate and whether the provider lists it. Minuta keeps supported recording options available even when an account’s model list is incomplete. New speech protocols require app support.

For environment-based configuration use `OPENAI_API_KEY_PERSONAL`, `GEMINI_API_KEY_PERSONAL`, or `ANTHROPIC_API_KEY_PERSONAL`. Replace `_PERSONAL` with `_WORK` for the work profile. Personal Gemini and Claude profiles can also use unsuffixed variables. Removing a stored key leaves environment variables in place.

Each supported text model has an **Effort** menu. Minuta remembers the selection separately for each account, task and model, even when two tasks use the same model. **Auto** shows Minuta's choice for latency-sensitive tasks. **Default** lets the provider decide. A change applies to the next request.

## Audio and languages

> [!IMPORTANT]
> System audio includes every application playing through the active output. Check your devices and let participants know before you start recording.

Minuta selects one microphone for **Me** and one computer output for **Others**. It follows the Windows default for each channel until you set a priority. The Audio badge counts the active sources.

Open **Audio** and drag a device higher in its list or use the arrows. Minuta saves the order immediately and uses the first available device. For example, put your headset above the speakers. When the headset disconnects, Minuta uses the speakers and switches back when the headset returns. **Follow Windows** puts the current Windows default first again. Each channel has its own switch.

Minuta checks for changes every two seconds during setup and recording. A missing device keeps its rank and appears as **Offline**. Use × to forget it. Recording can start with one working channel. If all devices disconnect during a meeting, Minuta keeps the recording clock running and resumes capture when audio returns. Gaps during a switch can contain silence.

The recording bar draws both channels around one line, with the newest sound on the right. Your microphone grows up in the blue of **Me** in the transcript. Computer audio grows down in the green of the other speakers. The thin meter at the right edge spans −60 to 0 dBFS with fast attack and gradual decay. A channel without sound for five seconds shows **No signal**, or an icon when space is short. If the microphone has stayed silent since the start, the red label asks you to check it. Computer audio stays visible meanwhile.

### Mixed languages and vocabulary

**Languages and vocabulary** starts with Polish and English. Search by Polish or English name or language code. When both languages are present, you can toggle **Mainly Polish with switches to English** for OpenAI. This preference is independent of the interface language.

- Each profile and the no-account mode have their own vocabulary.
- Choose **Add automatically**, **Suggest**, or **Manual only** separately for languages and terms. Automatic learning uses high-confidence matches from at least two separate turns. Speech providers can supply language tags. Term suggestions and further language recognition use conversation analysis. With analysis off, Minuta relies on provider language tags and manual vocabulary entries. During a call, use the arrows below the transcript to browse pending suggestions. Select **+** to add one, **×** to skip it or **↶** to undo the last addition. Select the range (for example **1–3 of 6**) to open the full list. Hover over the range for vocabulary totals, session additions and hidden suggestions. Newly added terms appear first in the dictionary with badges for automatic and manual additions. Pausing keeps the session count. Reopening a saved meeting starts a fresh count.
- Search ignores case and Polish accents. Clearing the search restores the list. Gemini uses the first 1,000 terms, in insertion order. OpenAI applies changes after a phrase, Gemini groups them during pauses, and Whisper uses them on the next recognition.

OpenAI live captions default to **Minimal** latency. Higher latency gives the model more context when switching languages.

Both Gemini models keep streaming on the same connection when Minuta requests a completed caption. Minuta looks for a 400 ms pause, accepts a shorter pause after 10 seconds, and requests a split after 15 seconds of continuous speech. This can split a sentence. Google controls when the final text arrives. These breaks help hints keep up with long turns, but do not identify different voices.

### Echo and quiet speech

In **Audio → Microphone processing**, configure live microphone filtering without altering the saved stereo recording:

- **Speaker echo suppression** (on by default) compares microphone audio with recent playback before live transcription. You can switch it on or off during a meeting — for example, turn it off when using headphones.
- **Noise reduction** (OpenAI speech models) enables OpenAI’s microphone noise filter (**Off**, **Near-field** for headsets/close mics, or **Far-field** for desk mics and speakerphones). Changes apply live between utterances.
- **Detect quiet speech** (OpenAI, Cohere and Whisper) adapts to background noise, keeps a short lead-in and allows brief pauses.
- **Microphone boost (+12 dB)** (OpenAI, off by default) amplifies a quiet microphone up to fourfold for live transcription without changing the saved audio. Keep it off if speaker bleed leaks into your transcript.

Minuta also hides a duplicate microphone draft while the same phrase is visible on the computer channel. The stereo recording keeps both original channels. Headphones can help when room reflections still reach the microphone.

## Teams speakers

Open the transcript in desktop Teams and keep the meeting window visible. **Test Teams** shows the last six visible entries and the age of the latest change. Type a few words to test matching without recording or using an API key. The test stops when closed. If the panel is missing, restore the meeting window, open **Show transcript**, and leave just one meeting transcript visible.

Consistent Teams transcript matches for your microphone can supply your display name. Minuta keeps the local channel identity stable in the saved transcript.

Minuta reads the visible English or Polish Teams interface through Windows UI Automation. If Teams flattens a name and a clock into one unmarked line in the middle of a turn, Minuta keeps an unfamiliar single word with the speech unless it has a login marker or a known speaker label. This can leave a new speaker unnamed. A name marked **(?)** is tentative. The last visible speaker can lag behind the audio. After 15 seconds without a change, panel data becomes stale.

For a one-on-one call, enable **One-on-one** before recording. Enter the remote speaker’s name or let Teams identify them. Minuta can apply that name to earlier computer audio. A third speaker or multiple remote speakers return matching to individual turns. You can turn off Teams names in **Models and account**.

For private commands and mute behavior, see [Voice commands while muted](MEETING_TOOLS.md#voice-commands-while-muted).

## Local speaker detection (experimental)

For setup, install [uv](https://docs.astral.sh/uv/) and run `./speakers.ps1 -Destination 'D:\Apps\Minuta\speakers'` from PowerShell 7 in the source folder. Use the actual folder beside Minuta.exe. The installer prepares a Python 3.12 environment and downloads several GB of packages and models. Restart Minuta. Existing pyannote installations still work when the new runtime is absent.

Turn on **Local speakers · Nemotron 3 + WhisperX** in **Models and account**. Select a computer output in **Audio**. The microphone stays **Me**. Manual names, one-on-one assignments and Teams matches take priority.

During recording, select a speaker label or **Edit whole turn** and enter a name. Choose **Name Speaker 2**, for example, to apply it to earlier and later speech from that voice in this segment, including individual lines of split turns. To remove your assignment, select **Others** and then choose the same voice. **Save whole turn** assigns the entire selected turn to one person. Confirmed Teams matches can also name earlier speech. Ambiguous matches leave the voice numbered. Manual assignments take priority.

### Understanding the labels

During recording, the **Live transcript** header shows the latest clear voice on the computer channel, even before the first words arrive. Nemotron uses 1.04 seconds of input buffering plus processing time. The number disappears during silence or overlap. Drafts use the voice from their own audio interval. A live label such as **Speakers 1 + 2 (?)** means both voices were heard in that turn. Short or uncertain turns may show **Others**.

Minuta can revise a completed turn’s speaker when more audio makes a voice clearer. For example, a short question between two answers may initially carry the first speaker’s number and switch a few seconds later. Manual turn assignments take priority.

When a mixed turn ends, Minuta shows the text right away. For computer audio transcribed by Cohere, Minuta uses the final caption’s word times to match each word to Nemotron’s speaker activity. Drafts skip this step. If word times are missing or the wording has changed, WhisperX can align English and Polish captions with measured audio spans in the background. The same turn updates in place with a line for each speaker. Unresolved overlaps stay **Others**.

The transcript pane, Markdown export and material for the final note show speaker changes on separate lines. A wording correction inside one speaker’s text keeps the split. Edits across speakers can remove it. Minuta keeps the turn ID, original words, corrections and recording range. The raw transcript file stays aligned with those turns. Use **Quality → Improve speaker attribution** for an older recording. Approximate timestamps, including Gemini transcription, support one label per turn.

### When speaker labels change after Stop

**On device** and **Private meeting** reuse the live speaker labels when the local speaker analysis reached the final computer turn. This saves a second scan before the note. For a more detailed pass choose **Quality → Improve speaker attribution**. An incomplete track still triggers the full pass.

In the other modes, Minuta normally analyzes the saved segment again before composing notes, preserving named splits. It matches voice numbers to the live timeline and can retry a short exchange when the second pass hears only one voice. Resuming starts fresh numbers for the new segment.

With the optional WeSpeaker model, Minuta also compares voices across nearby completed computer turns. A later correction can take tens of seconds while examples accumulate. The comparisons run locally. Minuta saves the timeline and labels, and discards the voice vectors. Running `speakers.ps1` installs the model. Minuta can also reuse the same model from the local pyannote folder.

Speaker analysis runs locally on the CPU. Labels appear in the text sent to your selected analysis models. Existing transcription and audio storage settings still apply. The local runtime uses [NVIDIA Nemotron 3 Diarization](https://huggingface.co/nvidia/Nemotron-3-Diarization) through a [third-party ONNX conversion](https://huggingface.co/trishtan/nemotron-3-diarization-onnx) with [WhisperX](https://github.com/m-bain/whisperX) and [Polish wav2vec2](https://huggingface.co/jonatasgrosman/wav2vec2-large-xlsr-53-polish).

### Overlapping speech

**Now** wraps each speaker’s live caption within the transcript pane. Once both turns arrive, Minuta orders them by start time. For overlapping recordings, each timestamp shows the start, a bar on a shared time scale and the end. Hover over the bar for milliseconds. These are capture boundaries, which can include a short pause. Older meetings use their saved audio index when it matches the transcript.

## Updates

Minuta 0.5.1 and later check [GitHub Releases](https://github.com/kamkie/minuta/releases) at startup and every six hours outside recording and saving. Select **Updates** below the meeting list to check manually. When a stable update is available, choose **Download** with the version number, then **Update and restart**. Finish recording and save drafts first.

Minuta compares the EXE size and SHA-256 digest with GitHub’s release metadata. It keeps the original path, so the filename can show an older version. Check the window title for the running version. If you need to roll back, close the app and rename the desired `Minuta-<version>-<id>.bak` backup to a separate `.exe` in the same folder.

With a read-only app folder, download the new EXE manually and close the previous copy before opening it. Saved meetings and settings remain in your Windows profile.
