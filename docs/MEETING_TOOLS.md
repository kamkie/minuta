# Meeting tools

[First meeting](USER_GUIDE.md) · [Hints](#hints-and-notes) · [Topics](#meeting-goal-and-topics) · [Questions](#ask-a-question) · [Voice](#hold-for-command) · [Corrections](#review-a-transcript) · [Astra](#astra-meeting-notes)

[Saved meetings](#history-and-follow-ups) · [Automatic audio checks](#automatic-audio-checks) · [Meeting data](DATA_AND_COSTS.md)

## Arrange the workspace

Start with **New meeting**, optionally enter a title, then select **Start recording**. The meeting list collapses to make room for the transcript. The upper icons on the right open **Questions** during live analysis or **Meeting goal and topics** before and after recording.

The lower tabs open **Audio**, **Models**, **Costs**, **Languages**, **Prompts** and **Accounts**. Switching tabs keeps the meeting panel open above them. Click the active tab again or select **×** to close just that panel. **Esc** closes the most recently opened panel.

Drag the dividers to resize panels. Double-click to reset the sidebar width, equalize stacked panels, or restore hints to 55% of its column. The dividers also support the arrow keys.

During recording, use the upper icons on the right to show or hide **Live transcript**, **Hints**, **Live notes** and **Metrics**. Minuta keeps at least one of the first three panes visible. Jumping to transcript evidence reopens the transcript. Within **Live notes**, select a heading with a chevron to collapse or expand that section. On smaller screens, drag the divider between hints and notes to give either more room.

## Hints and notes

The hints pane can show several different options, including replies, follow-ups, reminders and challenges. Select a linked hint to see the corresponding topic and its evidence. **Why?** shows brief context.

One spinner and timer in **Hints** show live analysis activity. When you hide Hints, the indicator moves to **Live notes**. Each suggestion has its own expiry bar. Hover over the list to hold incoming suggestions and countdowns while you read. Analysis continues and confirmed answers can still retire unpaused hints.

Live analysis chooses the lifetime by importance. Low priority gets 15–30 seconds, normal gets 30–60 seconds and high gets 60–120 seconds. The default is 30 seconds. Unpaused hints disappear even during hover when their topic closes or Minuta recognizes that they were answered, superseded or challenged. Conversation analysis checks both standalone and topic-linked hints against new transcript evidence. A completed suggestion can disappear while its topic stays open. Minuta remembers the last twelve resolved suggestions with their evidence so the next hint can build on completed work. Editing away the evidence clears the corresponding resolution.

Click a hint’s countdown to keep its wording and pause that hint after you move the pointer away. Click again to resume with the remaining time. Pausing a standalone hint pins it to a topic. **New wording** refreshes unpaused hints. **Dismiss** hides an unwanted suggestion and leaves its topic open. **Undo** restores the suggestion.

Select the history icon above the live hints or **Hint history** in a saved meeting. Search the meeting’s past suggestions by wording or explanation. The list includes expired and addressed suggestions with their original times. Earlier meetings show the entries retained in their local `topics.json`.

Minuta estimates your role and what you want to achieve as people speak. It keeps draft follow-ups as the speaker adds details. With automatic hints and **Suggest follow-ups while listening** enabled, Minuta can review the drafts together while you speak. A new draft can trigger one extra request even if the room goes quiet. The model can drop an answered question and ask about a remaining gap. For example, when you’re leading a design review it might ask for the trade-off behind a choice. When you’re presenting the design it might help you explain that trade-off.

An automatic goal can change as the conversation becomes clearer. **Accept** or edit it to keep your wording. Use **Steer** in the question panel for private, meeting-specific guidance. **My notes** still provides personal context.

### Control when suggestions appear

For fewer interruptions during a presentation, turn off **Suggest follow-ups while listening**. To ask only when you need help, choose **On demand** and use **Get hint**.

Open **Prompts** and edit **Topics and live notes** for the facts and follow-ups to capture. Edit **Hints** for what to say next. Existing custom prompts are preserved. **Prompts** also lets you edit wording preferences, include the latest question and answer, and choose **With new turns** or **On demand**. Automatic updates follow changes in the conversation. Live notes update with completed turns and edits to **My notes**. Minuta combines pending changes into one batch. Only one live analysis request can be in flight. A direct question or an explicit refresh can bring the next update forward. Automatic mode also processes outstanding turns when you stop. Choose **On demand** to request hints manually. When catching up after a long gap, analysis may need multiple requests.

#### Timing and automatic updates

In **On device**, automatic updates during continuous remote speech, including when the last analysis labeled the meeting a discussion, are grouped at intervals of 8 seconds for Fast, 16 for Balanced and 32 for Economy. Local speech, a question mark, two seconds of silence from the computer, manual hints and pending note edits can trigger earlier analysis. Stop processes remaining changes.

Select **Get hint** to ask for a suggestion even while listening or waiting for an answer. The current live caption can help with an unfinished sentence. Outside passive listening, **Fast** (the default) starts analysis immediately after a completed turn. **Balanced** groups turns for 900 ms and **Economy** for 1.8 seconds. A completed remote question can bypass this wait. Minuta includes unfinished captions as context when a turn is ready or when you request help. Caption changes alone do not start analysis. A private hint can appear while you speak, as soon as the model returns its hint list and before the rest of the topic update arrives. Additional requests can increase API costs. Turn off **Suggest follow-ups while listening** for quieter presentations or choose **On demand** for manual hints only. Topics use completed turns. Conversation analysis can update or close a topic even when hints are off.

For standard live analysis, choose **Live analysis · Topics and Hints** in **Models and account**. One model reads the current batch and returns topic updates, live notes and timely suggestions in one response. It can update the board without offering a hint. Minuta uses your existing Topics model and its effort setting for this shared request. Questions and final notes keep their separate models.

The hints header shows when Minuta is listening, processing, waiting, retrying or paused. With metrics enabled, a countdown appears for pending work and changes to a status when the interval expires. Each visible hint keeps its own lifetime.

### Live notes

- **My notes** holds your own text and the questions and answers you chose to include. Select text and choose **Use selection as topic** to start a draft. Your original text stays in place.
- **Topics** shows the current understanding of each subject and labels decisions, actions, proposals and issues. **Unanswered**, **Partial answer** and **Answered** apply to individual spoken questions. A topic can stay open after one of its questions has been answered. Expand **Discussion history** to see a timeline. When a later statement answers or corrects a fact, the topic shows the current one and the history keeps the replaced wording as **Earlier version** at its original time. Competing accounts stay separate. Click the time to read the quotation, or ↗ to jump to the transcript. **Refresh** reviews recent turns.
- **Working note** shows Astra’s draft overview. Once the overview and supporting evidence in **Discussion history** are available, the separate **Details** section disappears from Live notes, even if you collapse **Topics**. If either is missing, you can still expand **Details** when the draft contains evidence. The saved meeting keeps its **Details** tab.
- **Private Q&A** groups your question and Minuta’s answer under the related topic. Unmatched exchanges have their own section. Choose **Ask privately** on a spoken question to draft a private question. Choose **Ask a follow-up** to continue a private thread. The composer shows the target. Use **×** or **Esc** to detach it and keep your draft. **Enter** sends and **Shift+Enter** inserts a new line. An AI response leaves the meeting question open until the participants address it. You can add selected content to your notes.
- With **Use the latest question and answer in hints** and automatic hints enabled, completing a question triggers a hint refresh. A refined suggestion links back to the exchange. Choose **Compare previous hint** to see what changed.
- **Hints** highlights timely suggestions from Topics. Each has its own countdown. Expiry leaves a suggestion as **Unaddressed** in its topic. **Show as hint** brings it back. **Addressed** records your confirmation. When Minuta detects a participant’s answer, the observation links to the quoted turn, even if the hint has already timed out.

Computer speech participates in live topics and hints even when speakers overlap. Microphone-only recordings use individual coaching.

With analysis off, you can still write notes and track topics manually.

For a single final summary, set live notes to **On demand** and enable **Summarize when the meeting ends**. This makes a separate request after new audio is recorded. If the full meeting exceeds the model’s context window, Minuta passes a running digest between chunks. When full notes are off, the Markdown export includes the live board. A completed final summary takes its place in the export.

## Meeting goal and topics

Before a call, open **Meeting goal and topics**. During recording, expand **Meeting goal** above **My notes**. Choose **Set manually** or **Change** to edit the goal, then **Done** to save. When analysis identifies the purpose of the meeting, Minuta fills an empty goal and displays it beside the title. Expand **Meeting goal** for **Accept**, **Edit** and **Dismiss**. Clearing or dismissing it leaves the field empty. **Suggest from discussion** requests another suggestion for review. **Reference files** expands separately. The goal, topics, evidence, suggestions and pins are saved in the meeting’s local `topics.json`.

**Reference files** accepts UTF-8 TXT, MD and CSV files, such as a release plan or a career path. Choose **Add folder** to attach supported files directly inside the selected directory. Subfolders are skipped. Minuta ranks excerpts locally using the recent transcript, goal, questions and open gaps. It sends up to four matching excerpts of 600 characters each, including filenames and line numbers, to live analysis and questions. **Detach** removes a file from future requests. Files detach when recording ends or the app closes. You can attach them again in history.

During a presentation, Minuta can track the subjects being discussed even without a goal or a spoken question. Each topic shows what the speaker said and any remaining questions.

Topics keep their insertion order across status changes and private follow-ups. Use the filters to narrow the list. Asking about database products, schema design and indexing can open several separate issues. A list of products answers only one. An explicit “I did not design the schema” answers another. A brief change of subject leaves the gaps open. Minuta can stay quiet while you are listening or waiting for an answer. The **Info** filter shows informational topics. Topics follow both sides of the conversation, including presentations. The goal helps rank hints. When the computer channel falls silent, suggestions can resume during solo work. Checks on the same test can share one hint. **Tested · Result unknown** records an attempt when the speaker has yet to confirm the result.

- Select **＋ Add topic** once. Enter a title and press **Enter** or **Add**. Use **Cancel**, **×** or **Esc** to exit. **Restore draft** recovers the cancelled text within the meeting.
- **Get hint** suggests how to return to the subject.
- **Mark covered** moves the topic to **Covered** and stops suggestions on it. If Minuta marked it covered automatically, a new question can still prompt a hint. **Defer** moves it to **Later**. **Reopen** returns it to **Open**.
- **Remove topic** removes the subject and its related notes. You can undo the latest manual status change or removal.

### Combine topics

Expand a topic and choose **Merge into…**, then choose the topic whose title you want to keep. You can also ask to combine two topics in Questions. **Review merge** shows the direction and the history counts. **Merge** groups their evidence, tasks, open questions and private threads. A merge is permanent.

With **Hold for command** or a selected turn’s **Actions → Run as command**, say “Merge Audio cost and Thinking cost into Koszt” to move both into the existing Koszt topic immediately. If Koszt is new, Minuta renames the first topic as part of the merge. You can also ask Minuta to mark a topic covered, defer it or reopen it. The command model receives the current topic IDs, titles and status.

A completed topic merge retires suggestions targeting the merged topics. Without a title, Minuta combines the titles of the source and destination. Private threads and hints follow the merged topic. Expired hints are labeled separately from outstanding questions.

When a topic grows to cover separate subjects, the model can split it. The new topics take over its notes, questions, tasks and evidence, and the old topic disappears. Topics you added are only split when you ask for it.

## Ask a question

Select **Questions**. Press **Enter** to send or **Shift+Enter** for a new line. **Prompt** edits the shared instructions for live and post-meeting questions. **Questions only** expands the question panel when two panels are open. **Show second panel** restores the previous layout.

Paste, drop, or select a JPEG, PNG, or WebP image. Minuta converts it to JPEG locally with a maximum long edge of 2,048 pixels. Only the current question includes the image. Choose a model that supports images. **Retry** uses the current model and instructions. After reopening a meeting, reattach the image before choosing **Retry with image**.

Choose **Include question in meeting note** and **Include answer in meeting note** independently to include the question, answer, or both in `Minuta.md`. Removing a selection keeps the original in history. Images are excluded from notes. The selection appears in the full export. Your editable text in **My notes** stays unchanged.

During recording, type a direction such as “Watch for commitments without an owner” and select **Steer**. Minuta uses it for live hints and private answers throughout this meeting. If speech is available, Minuta requests a hint immediately. **Replace direction** applies new text. **Clear** removes the direction. The direction is private live context and stays out of the transcript, saved Q&A and final notes.

Hints and questions use the same meeting context. A private question can stream while live analysis continues. **Use the latest question and answer in hints** controls whether that exchange informs future hints. Minuta keeps the local board and transcript when it refreshes model context after a correction, a change in private context or a long conversation.

## Hold for command

During recording, hold **Hold for command** in the recording bar, speak and release to send. In a small window the button reads **Command** or shows only its icon. Press **Esc** to cancel. Ask a question, dictate a note, add a topic or task, request a hint or say “Clear all hints.” The selected transcription service processes this audio. With Astra Agent, commands go straight to the meeting thread. Ask it to reorganize the working note, change the board, show a hint or answer directly. You can also ask it to append to **My notes**, add a personal task or clear unpinned hints. **Questions** shows the answer and any changes that could not be applied. Use **Edit in Questions → Run edited command** to run a correction. Other modes use the live analysis model. These requests can incur API charges.

Minuta keeps the held microphone interval and the first 275 ms after command release out of the meeting audio and transcript. With **1-session audio**, commands up to 30 seconds long go to the meeting's Astra thread as audio with the provisional text. Astra checks the wording and carries out the command in the same turn. The command shown in the transcript view and **Questions** then uses the words Astra heard. If the clip is too long, Minuta sends the text alone. If Astra hears no words in the clip, no action runs. Any provisional text stays in your private voice history so you can edit and run it. An interrupted capture shows an error and sends nothing to Astra. An edited or repeated command is always sent as text. A failed command never repeats by itself. With **2-lane audio**, a temporary Codex session checks the clip first. If that fails or takes more than nine seconds, Minuta uses the provisional text. The transcript view interleaves timestamped private input from `voice-input.json`. This file stays separate from the shared transcript and Markdown export. Computer audio continues recording. **Teams keeps its own microphone setting.** Other people can still hear you when Teams is unmuted.

In **My notes**, use **Hold to dictate** to append speech directly. Release to keep it or press **Esc** to cancel. As with typed notes, saved dictation is included in the full export. While you hold, the recording bar shows the live text. Confirmations appear in the panel footer and disappear after 15 seconds.

In **Questions**, choose **Reply to this answer** on an earlier answer, then use **Hold to reply**. With no explicit selection the voice button follows the latest answer, or starts a question when the thread is empty. Your typed draft stays in the editor.

“Clear all hints” dismisses unpinned hints. Pinned hints stay visible.

A command Minuta cannot recognize appears in Questions when open. Otherwise it appears below Hints. Temporary notices count down for 15 seconds. With Hints closed, they use a separate footer below the live panels.

Say “Zanotuj, że test trwał 30 sekund” or “Note that the test took 30 seconds” on your microphone. **Spoken notes** displays the requested fact after the next conversation analysis. The model uses the language of the request. Summary generation receives the requested measurements. Spoken interface commands such as “Zrób countdown” do not start a timer or create an action item. When you discuss Minuta itself, summaries can distinguish recorded model usage, cache rates, costs and timings from estimates in the transcript.

### Voice commands while muted

Before recording, switch on **Voice commands when muted in Teams** in **Models and account**. Use **Test Teams** to check the microphone indicator. Keep one desktop call visible, mute in Teams and wait for **Teams muted** before speaking. Hardware mute can cut off Minuta's microphone too. Teams speaker names and the transcript pane are optional.

Ask Minuta a question, request a hint, dictate a personal note or ask it to add a topic. You can also address Minuta directly to merge, cover, defer or reopen topics. The model receives the current topic IDs, titles and status. For example, say “Minuta, add a topic about the migration deadline.” Answers appear in Questions. The live analysis model classifies muted speech when analysis is enabled, which may incur API charges. This separate check also runs with Astra Agent, in every audio mode. Muted audio and muted speech that is not a command stay out of the Codex thread. A recognized command is carried out like a typed one, so its text can reach the thread and its saved history as a question, hint request, topic or personal note.

**Me** is ordinary microphone speech. **Me (muted)** marks speech captured entirely during confirmed mute. **Me → Minuta** marks a recognized command. Both remain in the recording, transcript and Markdown export. Other participants did not hear them. Click a microphone label to correct it without running a command.

If Teams is minimized or the control is unreadable, Minuta can label speech as ordinary and skip the command. Other providers than Gemini can do so when a turn crosses a mute transition. With analysis off, confirmed muted turns keep their muted label. Gemini does not report when words were spoken, so Minuta reconnects at the first pause after you mute or unmute. The next words can appear a few seconds later. During a Teams call, microphone captions also wait for the next mute reading, usually about a second. Speech too quiet for Minuta to detect counts too, because Gemini may still transcribe it. If a caption could come from either side of a mute, or no mute reading covers it, Minuta marks it **Me (muted)**, leaves it out of the analysis and does not run it as a command. Click the label to correct it.

## Review a transcript

Hover over the spelling check icon beside a turn to see what changed and why. A pencil identifies a manual edit. Click either icon to compare the original wording with the displayed text. Press Esc to close the details. When the selected languages use Latin script, Minuta can hide short, unexpected fragments locally. This includes a short Japanese kana fragment separated from the following words by a double space. The rest of the caption stays visible. Conversation analysis can correct high-confidence recognition mistakes in names or technical terms and offer the corrected term in **Add to vocabulary?**. Your edits take precedence. Hints, notes and Markdown use the displayed text. The meeting folder keeps original speech recognition text and correction history in `turns.json`.

Click a speaker name to open a menu beside that turn. **Speaker** changes the attribution. For microphone speech, choose the label that describes how you were speaking. **Actions** lets you ask about the turn, use it in the current thread, save a note, create an action or run a command. Changing the label by itself runs no command.

**Actions → Reinterpret with Astra** sends the selected audio, language settings and vocabulary to OpenAI using the current Codex plan. Astra listens directly. Compare the result with the original, edit it if needed and choose **Apply correction**. Closing the menu leaves the transcript unchanged. This option works during a meeting and on saved turns. Private meetings keep online repair off.

Choose **Actions → Reinterpret this turn from audio** in the speaker menu during or after a meeting. Minuta sends the selected channel and time range to OpenAI gpt-transcribe for a separate, billed pass. To resolve sentences split across pauses, audio checks can include text and speaker labels from up to three nearby turns on each side on the same channel.

With transcript repair and automatic analysis or automatic notes enabled, the conversation memory model can also review the new reading, original recognition and context. This additional text request counts toward **Thinking**. Compare the preview and choose **Apply correction** or **Cancel**. The original words remain available. With analysis on, the board revisits the corrected turn. Manual edits are preserved.

Click a remote speaker in the transcript to correct the name or select **Others**. A channel-wide correction also covers earlier segments of a saved meeting and preserves manual edits. Speaker changes update the transcript and its Markdown copy. Regenerate notes separately to incorporate corrections.

In **Transcript**, drag the scrollbar to move through a saved meeting or jump to a timestamp from Topics. Select the underlined speaker, then **Actions → Reinterpret this turn from audio** to preview a correction for that turn.

Select **Quality** to review short, missing, unconfirmed, or unexpected-script turns. An **[unconfirmed]** marker means Minuta preserved a partial caption after receiving an empty final result. An empty result can also be noise.

- For OpenAI recordings, **Check and repair the transcript** is on by default. Live analysis can flag missing numbers, conflicting measurements, ambiguous units, clipped names and uncertain wording. Minuta starts checking selected clips in the background once they have been saved. It matches results to the original words, channel and timestamps before applying them after Stop. Short names may use nearby speech for context. Automatic audio repair skips Whisper and Gemini recordings.
- With automatic analysis enabled, the conversation model proofreads the latest recording segment in batches. It compares the original wording, earlier corrections and new audio readings. For suspected omissions or broken sentences Minuta can check the audio again, including adjacent speech from the same speaker. Manual edits stay in place. Minuta groups changed turns when updating topics before generating the note. Proofreading uses the configured model account. Audio checks use the OpenAI API and incur transcription charges.
- **Quality** can open on **Needs review** or **Uncertain speakers**. Choose **All** to see unflagged speech. Find the timestamp, select **Edit text**, correct the wording and choose **Save**. Use **Undo change** for the last quality edit. The original transcript is kept in `transcript-original.txt`.
- Outside private meetings, **Transcribe again** can check a timed clip online. With analysis enabled, **Regenerate notes** refreshes the summary after edits.
- **Compare with Teams** reads DOCX, VTT, or timestamped TXT locally. For TXT use lines like `[00:03:12] Alex · We approved the pilot.` Minuta estimates the time offset, suggests speaker matches and flags possible gaps. Review a proposed turn before adding it. Older mono recordings have approximate timing.

With the local speaker runtime installed, select **Improve speaker attribution** in **Quality** to reanalyze the entire computer channel and cluster voices across the recording. Only unnamed and numbered automatic labels are eligible. Manual names and Teams matches stay intact. Use **Undo change** to revert or **Regenerate notes** to refresh the summary.

### Read and update the saved meeting

Select **Stop** to save. The status bar shows the current step and elapsed time while Minuta saves the audio, checks the transcript and prepares any requested notes. If you try to close Minuta early, a red warning explains what is still running. Dismissing that warning leaves the progress indicator visible. Wait until processing finishes before closing Minuta.

While notes are being prepared, the heading shows the title from the meeting list. If you left it blank, Minuta shows the meeting date and time until a summary title is available. A title you entered takes priority. Click the title above a saved meeting to rename it in place. **Save** or Enter updates both the list and the Markdown heading, and **Cancel** or Esc keeps the old title. The sparkles button suggests a title from the note.

The start time and recorded length follow the title, for example `2026-12-30 19:56 · 6m 59s`. In narrow windows, point at the title to see them.

The saved meeting opens on **Note** for a quick overview. **Details** contains supporting evidence, personal notes, selected questions and answers, and usage costs. **Topics** opens the board with filters for status, actions and spoken questions. With no final summary the app opens the board if available, then falls back to personal notes. Use **Questions** for private exchanges, **Transcript** for the timeline, **Hint history** for earlier suggestions and **Quality** for diagnostics.

Open **My notes** to edit your own text after a meeting. Minuta saves your changes locally as you type. **Save** writes pending edits immediately and **Revert** restores the last saved text. The full Markdown export includes your notes. If you also edited that section outside Minuta, check the export separately. **Regenerate notes** in Quality updates the AI summary when you choose.

### Actions and results

The **Actions** filter collects personal tasks and actions across topics. Mark an item done or reopen it. A failed test finishes the attempt and keeps the reported issue available for follow-up. **Questions** gathers spoken questions, including tentative answers and questions where a speaker explicitly said the answer was unknown. Observation-only topics can appear as **Informational**.

With a final summary, the **Note** tab starts with a 30-second **TL;DR** and a concise account of key outcomes, open questions and next steps. **Export note** saves both layers to a separate Markdown file. **Details** keeps supporting evidence and timestamps. **Full export** opens the folder containing `Minuta.md`. Without a summary, choose **Meeting files** to open that folder.

## History and follow-ups

During recording, select the two overlapping sheets before the title to copy the full folder path. In a saved meeting, select the folder icon to open **Meeting files** or the overlapping sheets immediately to its right to copy the path. The last part of the path is the meeting ID.

Reopen a meeting to read notes, the transcript, or saved questions. **Follow up** links a new question to a specific answer. The model receives up to the last 48,000 bytes of transcript, recent notes, and up to six question and answer pairs totaling at most 12,000 characters. Earlier meetings may have no question history.

**Resume** records another segment with the current devices and models, preserving the timeline, notes, questions, and costs. New segments are numbered from `audio-0002.flac`. Minuta backs up the earlier export as `Minuta-przed-0002.md` before updating it.

## Astra meeting notes

To change **when the note is written**, use this section. To check **what was said**, see [Astra transcription](#astra-transcription). Audio options and text analysis can use online services. [Check what leaves the PC](DATA_AND_COSTS.md#what-leaves-the-pc).

With **On device**, analysis enabled and GPT-6.3 Astra selected for final notes, open **Models and account → Assistant**. Each account remembers its choice.

- **After Stop** is the default for every account. Your live analysis model tracks topics and hints. Astra writes the note after Stop. Speaker labels can finish in parallel.
- **Astra Live** uses your local Codex ChatGPT login. Minuta sends batches of eligible speech clips, captions and meeting context to OpenAI. One ephemeral Astra thread checks wording, updates topics and hints, and maintains a readable note in Live notes. At Stop Minuta finishes any outstanding turns and saves the note. An edit that invalidates the note can require another update on that thread. The live option consumes extra plan usage. Questions and voice commands use their existing routes.
  - **Delta updates + resegment** is off by default and applies from the next recording. Astra receives new speech and edits individual captions, topics, questions, hints and note sections, leaving everything else as it was. Your own edits stay protected. With this on, the live session does not propose a meeting goal, save dictated notes or mark action results. Turn it off to return to full note updates.
- **Astra Agent** uses a Codex thread for the meeting and your private questions. You can keep it in Codex Desktop. See [Astra Agent](#astra-agent).

During live analysis, the [Metrics panel](DATA_AND_COSTS.md#read-the-meeting-costs) shows how far each background session is behind. See [Follow the analysis lag](#follow-the-analysis-lag).

Astra Agent and Astra Live with delta updates can use `attribute` to reassign remote speech to a known voice or a name heard in the meeting. They can also split a caption into two to four verbatim parts. If the wrong speaker interrupted a sentence, Astra can fix the speaker and join the captions in one update. Manual edits and verified names take priority. **Undo** after Stop restores the earlier labels and splits.

Older profiles retain these modes until you select a new assistant.

- **Live drafts · text** updates the note periodically. Every four minutes Astra updates a working draft from completed speech, leaving the newest 30 seconds for later corrections. Read the draft below **Topics** in [Live notes](#live-notes). Terra or your selected live analysis model keeps updating the board. Draft requests use the notes account and appear as **Astra drafts** in Metrics.
- **Live drafts + audio via Codex** adds an optional audio pass. Every 20 seconds the Codex account on this computer can send settled microphone and computer clips and vocabulary to OpenAI. This account can differ from the notes account. Completed corrections enter the transcript. Unchecked speech, including the last few seconds, keeps its local wording.

### Follow the analysis lag

Open **Metrics** to see one label for every active session, for example **Agent: 17s · 2 pending**. It shows how long the oldest unprocessed turn has waited and how many turns are pending. **Caught up** means the queue is empty or fewer than eight turns have waited less than 15 seconds. The indicators use local timestamps and make no extra model calls.

- **Agent** or **Astra Live** is the main Astra session.
- **Audio** is the separate session that corrects captions from the recording, in **2-lane audio** or a live Astra audio pass. It disappears if that session stops.
- **Topics** and **Notes** appear when a live analysis model updates the board. Both usually arrive in the same request, so they differ only when an update skipped live notes.
- **Draft** is the periodic text draft. It runs every four minutes.
- **Repair** covers uncertain clips checked in the background.

A label turns amber at 30 seconds and red at one minute. Audio passes and drafts wait for their own schedule first. The folded panel keeps the label that is furthest behind.

### Astra Agent

This experimental mode uses the ChatGPT plan signed in to Codex on this PC. It is unavailable in private meetings. Astra receives new captions and updates topics, questions, hints and the note in small steps. Your own edits stay protected.

Hints can appear while Astra is still writing the rest of an update. You can dismiss or pin them immediately. If you skip the update or it fails, unconfirmed suggestions disappear.

In **2-lane audio**, Astra names the captions each hint relies on. When the audio session corrects what one of them says, Minuta withdraws the hint and asks Astra again, even if nobody is speaking. In **On demand** mode it asks again only for hints you requested. Astra may have nothing to add. A hint you pinned stays until you unpin it, and one you are reading stays until you move the pointer away. Spelling fixes leave hints alone.

Astra starts the working note with the first useful material and normally reviews it about every 50 seconds of recording. Topics and hints can change between reviews. If a review of new speech times out or Minuta rejects an edit, Astra schedules one more review about 50 seconds later, even during silence. A newer review replaces the scheduled one. **Pause** keeps the review pending until you resume. **Skip** cancels it.

You can request a note edit with **Hold for command** at any time. **Stop** catches up on pending changes before saving the executive summary, overview and timestamped details.

You can change Fast mode, web search and audio during a recording. Choose the context folder and whether to save the thread before you start.

- **Context folder** is where the thread starts. Astra reads the folder's `AGENTS.md` and useful files before the first captions. Without a choice it uses the meeting's own folder.
- **Fast mode** selects the fast Codex service tier for the meeting thread. Changes take effect after the current turn. If Codex declines the change, Minuta shows a notice and keeps the previous tier.
- **Web search** is off by default. When it is on, search queries based on the meeting go to the web. After the current turn Minuta resumes the saved thread with the new setting. A temporary thread starts fresh with the meeting state.
- **Text only** corrects captions from context. **2-lane audio** (default) sends eligible speech clips to a second, temporary session, in batches that cover 20 to 30 seconds of the recording. When that session grows long, Minuta starts a new one and continues with the next clips. It has up to 45 seconds after Stop to finish corrections. If a question is pending, that window starts after the answer finishes or you cancel it. **1-session audio** uses one session for everything. It receives new captions together with their speech clips and, in the same turn, corrects the transcript and updates hints, topics and the note. It also answers your questions and hears your **Hold for command** requests. You can switch during a recording. The new mode starts after the current turns finish. Captions processed in **Text only** stay text, and clips already reviewed stay out of later audio batches. An urgent hint request can send a caption as text before its clip is reviewed. If you switch from **1-session audio** to **2-lane audio**, the editor takes over that outstanding review. Captions from a turn you skipped, or whose update failed, are not processed yet, so the new mode can still send their audio.
- **Keep in Codex Desktop** is on by default. Saved threads include the text of private commands, questions and answers. With **1-session audio** they also keep the speech clips and voice command clips Astra received. The other modes save no audio. Turn this off to use a temporary thread. When a saved thread grows long, Minuta continues in a new one with the transcript, working note and topics so far, and **Open in Codex** follows it. Earlier threads stay in the Codex history under the same name.

**Live updates delayed** means two consecutive live updates timed out. Recording continues locally. Minuta leaves the stalled thread and makes one attempt on a new one. With **1-session audio** it catches up there in batches of up to eight eligible clips. If that attempt fails for any reason, the status changes to **Live updates paused** and automatic updates stop. Select **Refresh** in Topics, ask for a hint or change an Agent option to start again on another new thread. You can still ask a question or stop recording.

If the service temporarily refuses speech updates before any such pause, Minuta retries after 5, 10, 30 and 60 seconds. From the fifth failure onward, automatic retries need both a two-minute wait and new eligible speech. A note review during silence gets two retries, then waits for new speech. Muted or private speech does not restart retries. Metrics shows **Retrying** between attempts, or **Live updates delayed** after two consecutive timeouts. **Refresh** in Topics starts an update immediately. **Stop** also bypasses the wait to finish pending audio.

When Minuta starts a new thread during a meeting, it supplies the visible transcript, working note and topic history as background. During catch-up Astra reviews the stalled note at the start and again with the last batch. Intermediate batches follow the normal note schedule. If recovery leaves audio unreviewed or Astra never updates the stalled note, Minuta flags incomplete analysis at Stop and in the saved note. Check the transcript for the missing part.

If the live thread has stalled or grown too long by the time you select **Stop**, Minuta skips the remaining audio and finishes the note from text on a new thread. If the final update fails, Minuta keeps the working note, adds a warning to the executive summary and lists the captions that the note had not taken into account at the end of Details. When you continue a meeting, parts that the new working note lacks come from the note of the earlier recording. A layer that neither note has says so.

**Ask** waits for the current update and answers in the same thread without changing the note or topics. Use **Stop answer** to cancel a live answer. After Stop, questions resume the saved thread with the latest transcript excerpt and **My notes**. If Codex Desktop has it open, ask there or close it first.

Meetings without a saved thread use the profile's question model after Stop. If Codex reports a permanent thread failure, Minuta keeps the link and retries the same question with that model. Further questions use the profile until you reopen the meeting. You can choose the fallback model in **Models and account → Assistant** when using a temporary session or when the open meeting needs a fallback.

Thin lines in **Live transcript** appear before each lane’s oldest pending turn. Each line disappears when its lane catches up. During the recording the **Metrics** panel shows what Astra is doing. **Skip** stops the current step and discards its result. Its captions are covered by the next update. With Metrics hidden, the button moves to the header of the hints, live notes or transcript. A manual hint request joins the running step when Codex allows it, otherwise it goes next.

At Stop Minuta saves the note. For persistent sessions it also leaves a message in the thread that says where the meeting files are. This uses no quota. **Open in Codex** above the saved meeting continues the conversation in Codex Desktop. Narrow windows shorten it to **Codex**. The icon beside it copies the thread ID, which you can read in the tooltip. From then on Codex asks before it runs something that needs approval. If you edited or cleared the note during the recording, your version stays and the new note is saved next to it. The thread learns about both.

Resuming the recording with persistence enabled continues the saved thread. Minuta sends it the current transcript once, so it learns about corrections made in between. Speech clips come only from the new recording. If the thread is open in another app, Minuta keeps the link and asks you to close it there. Minuta starts a new thread only when the old one no longer exists.

Astra cannot edit files during the meeting. On Windows this mode does not limit reading to the chosen folder and does not block network access by commands. Choose a folder whose instructions you trust.

### Finishing a live draft

At Stop, Minuta sends the last matching draft, the remaining speech and current meeting context to the final model. Changing text, speaker attribution or mute status in a covered turn invalidates the draft. If no matching draft is ready, Minuta sends the full transcript. Only the final note goes into the saved summary. Manual note regeneration always uses the complete transcript.

With live drafts, local speaker refinement can run alongside final notes. You can read the note while labels finish. Minuta applies the refined labels to the transcript and export after the note is ready. This does not rewrite the note. For a note based on the revised labels, regenerate it from the saved meeting.

## Astra transcription

After Stop, open **Quality → Review with Astra…**. Check the Codex account shown, then choose **Send for review** to send eligible speech from the last recording segment and your vocabulary to OpenAI using that Codex plan. Review runs in the background. You can switch meetings. Suggestions stay in memory until you apply or discard them or close Minuta.

Astra keeps manually assigned speaker names and skips manually edited text. If a batch cannot be read, its turns count as unresolved. If review stops after finding changes, **Partial review** shows the reason and keeps the finished suggestions.

Compare the saved wording with each suggestion. **Apply changes** updates the transcript in one undoable step. **Keep current transcript** discards the proposal. If you edit the transcript while waiting, start a new review. **Corrected** shows the original wording, and **Undo change** restores the previous version. Regenerate notes separately if needed.

### Automatic audio checks

For automatic checks, under **Models and account → Advanced**, choose **Astra transcription** for the selected profile. The default is **Off**. Your live transcriber stays the same, including Whisper or Gemini. You can use Astra with meeting analysis turned off.

- **Live + after Stop · ChatGPT via Codex** keeps GPT Live captions, local speaker tracking and your usual analysis model for hints and topics. Every 20 seconds Minuta checks for completed speech at least six seconds old. Astra corrects wording in the background. The analysis model can revisit changed citations after a ten-second pause, at most once every 90 seconds. Remaining checks run before the final note. Slow requests can delay updates. Stop allows up to 15 seconds for the current batch, then checks remaining speech. Minuta retries temporary connection failures with increasing delays. If Codex is missing, signed out, out of quota or otherwise unavailable permanently, corrections end for this recording, including at Stop. This mode replaces automatic paid audio repair, even if Codex fails. A warning appears and the existing transcript stays available. If you switch away from GPT Live, only the Stop pass runs.
- **After Stop · ChatGPT via Codex** uses the ChatGPT account signed in to Codex on this PC. This can differ from the account you use in Minuta for notes. Run `codex login status` to check the login method. You need a version of Codex with App Server audio support and access to GPT-6.3 Astra. Both Codex modes send audio directly to a temporary thread for each batch, and close the process when the pass ends. Usage counts toward your Codex plan. The **Audio** estimate includes its value at API rates, separately from API charges.
- **After Stop · OpenAI API key** uses this profile’s paid API key. Existing profiles with Astra enabled keep this setting. This option uploads binary WAV files with a one-hour expiry and requests deletion after every response.

All Astra options send recorded speech from the latest segment to OpenAI. Minuta processes microphone and computer audio separately in batches of up to 10 minutes or 128 turns. Later computer audio batches can start with up to eight short voice samples from that segment to help match speakers. Muted turns, voice commands, manual text edits and previously accepted audio retries are excluded.

The two After Stop options can change wording and speaker labels before the final note. The microphone stays **Me**. Confirmed names take priority. Minuta keeps the live timing and original recognition for comparison. Brief or overlapping voices and matches across separate uploads can be uncertain. Use **Undo** in transcript review to restore the version before the Stop pass, including any live corrections.

With either After Stop option, a successful pass replaces the usual post-Stop audio repair and local speaker pass. If Codex is unavailable, signed out, times out or fails during a batch, Minuta displays a warning and keeps completed results. It continues with your usual settings for the remaining turns, including paid audio repairs if enabled. Minuta never switches from Codex to paid Astra automatically. Earlier live checks and any completed requests still count toward **Audio**.
