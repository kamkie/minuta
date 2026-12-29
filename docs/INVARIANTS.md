# What should survive a rewrite

[Product intent](PRODUCT_INTENT.md) describes the outcomes we want. These are the distinctions a user should still be able to rely on when the interface, speech recognition or analysis changes. The examples describe expected behavior. Recognition and judgment can fail, which is why the evidence and the ability to correct it matter.

## What happened in the room?

The meaning of a request, answer or decision depends on context across turns. It survives a change of wording, a switch of spoken language or a different interface language. “Could you run the test?” and “Możesz uruchomić test?” can both be requests for action.

| Situation | What stays true |
| --- | --- |
| Someone proposes Friday, then says the date still needs approval. | The proposal and its qualification travel together. A decision needs evidence of agreement. A request to do something can be an action even when phrased as a question. |
| A speaker answers one part of a compound question. | Each part keeps its own status. “I don’t know” records a real response while leaving the underlying fact unknown. A subject can remain open after a question is answered. |
| Someone tried a fix and the test failed. | The attempt happened. The problem remains. When the result was never reported, it stays unknown. |
| A subject comes back with a revised answer. | The current account changes in place. Earlier statements, speaker attribution and times remain available for inspection. Separate issues on the same subject can still have different owners or outcomes. |
| I set a goal or attach a plan that says Friday. | It can guide attention and help formulate a question. It supplies no evidence that participants agreed to Friday. |

## What still needs attention?

A suggestion has a visible lifetime. The issue behind it can outlive that lifetime.

| Event | Expected consequence |
| --- | --- |
| A new subject comes up or more speech arrives during analysis. | An earlier suggestion can still be useful. New speech alone neither answers it nor invalidates work in progress. A new fact that changes the answer matters. |
| I pause a suggestion to read it. | Its wording and remaining time stay put. Listening and analysis continue. A different suggestion can have a different lifetime. |
| A linked suggestion expires or I dismiss it. | The suggestion leaves view and its history remains accessible. The underlying question can still be open. |
| Someone answers later. | The answer can resolve the earlier suggestion even after expiry. Its evidence explains why. A genuinely new gap can justify another hint on the same topic. |
| I defer or close a topic myself. | Automatic updates respect that choice. I can reopen it. The system can revise its own earlier conclusions when evidence changes. |

## Who said it, and who controls it?

- **My writing belongs to me.** My notes remain editable with analysis off and after the meeting. A late response, a new summary or a suggestion based on my writing leaves my text intact. My chosen goal and explicit corrections take priority over guesses.
- **A private exchange has a different audience.** A question to Minuta and its answer can inform a follow-up. Only the parts I select belong in the exported note as Q&A. Private steering guides the meeting assistant and stays out of the conversation record. An assistant answer cannot establish what a participant said. A private question can still use an online service when enabled.
- **Giving a command differs from addressing the room.** A recognized aside while muted can appear with attribution in the record. Audio deliberately set aside for private input stays separate from the meeting transcript. Neither supplies evidence of a shared commitment. Dictating a note can add text to my notes. The call’s microphone state is a separate matter.
- **Voices and sources are distinct.** Two people can share one audio source. Overlapping speech can contain two real contributions. Playback leaking into my microphone supplies no evidence that I repeated or endorsed it. An uncertain speaker can remain unnamed until better evidence or my correction arrives.

## What changes when the record changes?

**Try one correction end to end.** A participant says “I can’t cover Friday.” Recognition turns “can’t” into “can” and the assistant assigns them the rollout. I correct the transcript.

1. I can inspect the initial reading alongside the correction and locate the speech that prompted it.
2. The corrected words are the basis for subsequent analysis. An automatic assignment that depended on the faulty quote loses its support. The ownership question is open again unless other evidence answers it.
3. If I regenerate the note, it reflects the correction. A summary written before the edit can be stale. My own edits survive automated review.

The same reasoning applies to a late speaker correction, a name spoken in another language or words attached to the wrong side of a pause. A correction should reach the user, the evidence and subsequent summaries.

## What survives interruption?

- **Capture and analysis can fail independently.** A remote service outage can leave a caption gap while local recording continues. Live microphone filtering leaves the original recorded channels available for review. A missing input is a gap, never evidence of silence or agreement.
- **A meeting has continuity.** Reopening makes earlier material available. Resuming adds to the timeline, notes, questions and usage. A reconnect or a change in what the assistant can remember leaves the saved record intact.
- **Privacy follows the meeting.** Local transcription describes where speech becomes text. Enabled analysis can still send text elsewhere. A private meeting keeps meeting content out of online processing through recording, review, reopen and resume.
- **Usage keeps its meaning.** Audio and reasoning have distinguishable costs. Subscription consumption, an estimate at API prices and actual API billing answer different questions. Missing usage is unknown. A resumed meeting carries earlier usage forward once.

See [how we work](WORKING_INTENT.md) for ways to test these distinctions and the [user guide](USER_GUIDE.md) for current controls.
