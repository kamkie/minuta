# Record your first meeting

[Download for Windows](https://github.com/kamkie/minuta/releases/latest) · [Setup](SETUP.md) · [Meeting tools](MEETING_TOOLS.md) · [Data and costs](DATA_AND_COSTS.md)

## Setup

Download the **Windows x64 EXE** under **Assets**, put it in a writable folder and open it. Close any earlier copy first. Use **EN** or **PL** beside Minuta to change the interface language before recording.

### Meeting mode

Start with **New meeting** if you have a saved meeting open. Open **Models and account** and choose your personal or work profile. Pick the row that matches what you want to do.

| I want to… | Choose | What I need |
| --- | --- | --- |
| Keep meeting content on this PC | **Private meeting** | [Install Cohere](SETUP.md#cohere-for-on-device-and-private-meeting) beside the EXE. You can write notes and manage topics manually. Online analysis and audio review stay off. |
| Get local captions and optional live help | **On device** | Install Cohere. For hints and summaries, [connect an account](SETUP.md#accounts-and-models) and enable **Hints, questions and summaries**. Analysis can send text online. Optional audio checks can send clips. |
| Stream audio for captions | **Cloud live** | Save a Gemini API key in **Accounts**. Audio goes to Google and can incur charges. |
| Pick Whisper, GPT Live or an existing setup | **Advanced** | [Install Whisper](SETUP.md#whisper) or save the speech provider’s API key. Check your analysis and audio review settings. |

**No Meeting mode menu?** The [0.12.0 release](https://github.com/kamkie/minuta/blob/v0.12.0/docs/USER_GUIDE.md) has a **Transcript** picker instead. For cloud captions, add the provider’s key and choose its model. For local processing, install and select [Whisper](SETUP.md#whisper), switch off **Hints, questions and summaries**, and set **Astra transcription** to **Off**. Whisper skips automatic paid clip repair.

### Check the sound

1. Give the meeting a title if you like. Confirm the selected mode.
2. Open **Audio**. Check the microphone for your voice and the computer output for the other side. Drag your preferred device to the top of each list. **Computer audio includes every app playing through that output.**
3. Choose the languages you expect in **Languages and vocabulary**. You can mix languages independently of the interface language.
4. Tell participants you’re recording, then select **Start recording**. Check that the timer advances and that words appear for each side as people speak. Try this first with a short practice recording.

## During a meeting

In a rollout review, someone says “I’ll be on call.” You still need to decide when to roll back. Here’s how to keep track.

- **Live transcript** shows who said what. The **Now** line is provisional. Select a speaker to correct a name.
- **Hints** can suggest “What error rate should trigger a rollback?” Click the countdown to hold a suggestion. **Dismiss** hides it. You can still find the open issue under **Topics**.
- **Live notes → Topics** shows what is known and what is missing. Expand **Discussion history** and select a time to check the source. Use **My notes** for your own text.
- Select **Questions** at the top of the right toolbar to explore an idea privately. Try “What still needs an owner?” Select **Steer** instead to guide future suggestions, for example “Watch for unassigned tasks.” A private question can still go to your configured provider.

For more control, see [meeting goals and reference files](MEETING_TOOLS.md#meeting-goal-and-topics), [voice input](MEETING_TOOLS.md#hold-for-command) and [hint settings](MEETING_TOOLS.md#control-when-suggestions-appear).

## Review a transcript

1. Select **Stop** and wait for saving and any requested analysis to finish. The status bar shows progress.
2. Open **Note** for the short summary, **Details** for supporting material or **Topics** for outstanding questions. If you skipped the summary, start with your topics or personal notes.
3. Find the time of the disputed wording in **Transcript**. Open **Quality → All**, locate that time, choose **Edit text** and **Save**. **Undo change** reverses the last edit. With analysis enabled, choose **Regenerate notes** for a summary based on the correction.
4. Choose **Meeting files** (the folder icon above the note) to find `Minuta.md`, including personal notes and selected questions and answers. This works even without a summary. If you have a final summary, **Note → Export note** saves a shorter Markdown file. Review the file before sharing.

### History and follow-ups

Reopen the meeting from the list to read it or ask a follow-up. **Resume** adds a new recording segment to the same meeting. Select the two overlapping sheets beside **Meeting files** to copy the folder path. To check a speaker or compare a Teams transcript, see [review tools](MEETING_TOOLS.md#review-a-transcript).

## If something looks wrong

| Symptom | First check |
| --- | --- |
| Local captions are unavailable | Check that the [speech runtime](SETUP.md#local-transcription) is beside the EXE and restart Minuta. |
| Only my side appears | Check the [computer output](SETUP.md#audio-and-languages) against the device playing the call. |
| I see “Others” instead of names | Open the desktop Teams transcript and run [Test Teams](SETUP.md#teams-speakers), or [set up local speakers](SETUP.md#local-speaker-detection-experimental). |
| Captions work but hints are quiet | Check the mode, analysis account and **Prompts**. Try **Get hint**. A topic can update without a new suggestion. |
| The note still uses an old name | Wait for speaker processing, check the label and regenerate the note. |
| I see a cost while using a plan | [Read the meeting costs](DATA_AND_COSTS.md#read-the-meeting-costs) to distinguish estimates from API charges. |

[Update Minuta](SETUP.md#updates) · [Find saved files](DATA_AND_COSTS.md#saved-files) · [Report an issue](https://github.com/kamkie/minuta/issues)
