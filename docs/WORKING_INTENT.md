# How we work on Minuta

**The goal is a better next meeting.** We want to learn quickly from real use, preserve the things people already rely on and be able to explain why a change helped. These principles summarize recurring choices in the design, testing and delivery discussions. Build instructions live in the [developer guide](DEVELOPMENT.md).

## Accidental implementation

An **accidental implementation detail** is a choice we could replace while delivering the same outcome. It may have been carefully chosen. The test is whether a different solution would break a promise to the person in the meeting.

For example, the user needs time to read a hint and a way to find it later. The exact countdown, color and number of columns are adjustable. Treating the end of that countdown as proof that someone answered would change the meaning of the meeting.

Likewise, a single ongoing conversation can span several connections. Losing a manually deferred topic on reconnect breaks continuity. Replacing the connection strategy while preserving the topic is an engineering choice.

### What changes and what stays

| What we want to preserve | What we have changed or can try again |
| --- | --- |
| A single understanding of the meeting across hints, topics and private follow-ups | How many models, requests or connections produce it |
| Useful help while the opportunity is still open | When to start work, how much speech to group and what to reuse |
| Meaning across languages, including switches within a sentence | Recognition engines, prompts, vocabulary tools and correction techniques |
| A familiar workflow that stays readable while the meeting moves | Interface toolkit, exact styling, panel arrangement and progressive disclosure |
| A dependable record with understandable privacy and cost choices | Storage formats, service providers, defaults and how much work happens before Stop |

This distinction explains why a successful experiment can change a default without changing [product intent](PRODUCT_INTENT.md). The [invariants](INVARIANTS.md) describe what a replacement still owes the user.

## Start with the moment that went wrong

“There were only five hints” is an observation. Maybe the meeting needed five. Maybe the useful sixth suggestion arrived after the answer, was suppressed as a duplicate or never reached the screen. The deciding evidence is what the user could have done **at that moment**.

We reconstruct the question, what the assistant knew then, what it proposed, what reached the user and what happened next. A report can contain several independent problems in the recording, personal notes and screenshots. Tracking each observation through to an outcome keeps a good fix for one from obscuring the rest.

## Compare on equal terms

Replay the same material before and after a change. Keep the relevant conditions comparable and identify what was simulated. A saved transcript can test a late answer. Real-time audio exposes lost speech and waiting. A live session also exercises devices, interruptions and what a person can actually read.

| Question | Evidence that helps us decide |
| --- | --- |
| Did speech improve? | Listen at disputed timestamps. Compare missed words, incorrect names and numbers, speaker changes, echo and quiet interruptions. Use a checked reference for error rates. Disagreement between two recognizers tells us where to listen. |
| Was the hint useful in time? | Read examples of shown, withheld and missed suggestions in context. Measure from the end of the relevant speech to visibility. Separate recognition, waiting, analysis and display delays. |
| Did the meeting make sense afterwards? | Follow a correction, a partial answer and a late decision through the topic history, regenerated note and export. Look for invented certainty, duplicated subjects and missing follow-ups. |
| Did the trade-off pay off? | Compare the whole meeting as well as the difficult clip. Include time after Stop, actual usage, estimated cost per recorded hour and the billing source. Look for regressions in other meetings, languages and provider choices. |
| Can I use it while someone is talking? | Try setup, live use and review with realistic content in narrow and wide windows. Watch a timer change, read a suggestion during an update and return to an earlier question without losing the draft or reading position. |

## Non-goals

- **Winning a proxy metric.** Fewer duplicates can mean lost interjections. More cache hits can accompany stale advice. A faster Stop can move cost into the meeting. Show the user-visible result alongside the number.
- **Teaching the app one recording.** A memorable phrase makes a good regression example. The intended behavior should also work with different wording, speakers and languages. The [conversation content rule](../CONTRIBUTING.md#conversation-content) records the current engineering boundary.
- **Preserving machinery for its own sake.** A migration succeeds when the familiar tasks still work. Pixel matching and maintaining a second implementation add little if an important interaction disappeared.
- **Treating a proposal as a result.** A mockup can settle layout. A replay can compare alternatives. A review can reveal omissions. Each answers a different question from using the identified build in a real meeting.

## How we know what changed

We want a short path from an observation to a build the user can try. The version and revision connect the result to the code, even when two builds share a release number. A test build, the installed copy and a published release can differ. The useful handoff says which one was checked, what improved, what got worse and what remains uncertain.

Examples from the project history show how these principles developed.

- [The native interface migration](https://github.com/kamkie/minuta/pull/19) and [the workflow follow-up](https://github.com/kamkie/minuta/pull/23) separated visual similarity from the ability to complete the same tasks.
- [Microphone timing](https://github.com/kamkie/minuta/pull/51) changed the quality of the input to echo comparisons. A recording fault can change which algorithm appears to win.
- [Role-aware hints](https://github.com/kamkie/minuta/pull/67) and [queued follow-ups](https://github.com/kamkie/minuta/pull/69) addressed different reasons why useful help might be missing. [Meeting events](https://github.com/kamkie/minuta/pull/62) let us inspect what happened to each suggestion.
- [Build identity](https://github.com/kamkie/minuta/pull/54) made it possible to connect feedback to the exact revision under test.
