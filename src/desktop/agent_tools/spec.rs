//! Wire definitions of the `minuta` namespace for Codex App Server. Every
//! operation list is one flat object keyed by `op`. The engine validates the
//! fields each operation needs and reports them per operation.
use crate::quality::{Function, NamespaceTool, ToolSpec};
use serde_json::{Value, json};

pub(in crate::desktop) const NAMESPACE: &str = "minuta";
pub(super) const GET_STATE: &str = "get_state";
pub(super) const BOARD: &str = "board_apply";
pub(super) const NOTE: &str = "note_patch";
pub(super) const TRANSCRIPT: &str = "transcript_patch";
pub(super) const HINT: &str = "hint";

pub(super) fn name(tool: &str) -> Option<&'static str> {
    [GET_STATE, BOARD, NOTE, TRANSCRIPT, HINT]
        .into_iter()
        .find(|name| *name == tool)
}

fn text(description: &str) -> Value {
    json!({"type":"string","description":description})
}
fn number(description: &str) -> Value {
    json!({"type":"integer","description":description})
}
fn list(items: &str, description: &str) -> Value {
    json!({"type":"array","items":{"type":items},"description":description})
}
fn choice(values: Value, description: &str) -> Value {
    json!({"type":"string","enum":values,"description":description})
}

fn patch(revision: &str, ops: Value) -> Value {
    json!({
        "type":"object",
        "properties":{
            "base_rev":number(&format!("The {revision} this patch is based on, from the latest batch or receipt.")),
            "ops":{"type":"array","minItems":1,"maxItems":super::MAX_OPS,
                "description":"Applied in order. Each result has its own status.",
                "items":{"type":"object","properties":ops,"required":["op"],"additionalProperties":false}}
        },
        "required":["base_rev","ops"],
        "additionalProperties":false
    })
}

fn state() -> Value {
    json!({
        "type":"object",
        "properties":{
            "what":{"type":"array","description":"Parts to return. Defaults to summary, or to one topic when topic_id is set. note includes section text.",
                "items":{"type":"string","enum":["summary","topics","questions","note","turns","hints"]}},
            "from_turn_id":number("First turn to return with turns."),
            "limit":number("Most turns to return, 1-100. Default 20."),
            "topic_id":text("Return this topic with its fact entry IDs and open questions.")
        },
        "additionalProperties":false
    })
}

fn board() -> Value {
    patch(
        "board_rev",
        json!({
            "op":choice(json!(["create_topic","update_topic","split_topic","merge_topics","add_fact","open_question","update_question","revise_source"]),
                "create_topic: title. update_topic: topic_id and title, status or summary. split_topic: source_topic_id and topics, the new topics that replace it. merge_topics: source_topic_ids, target_topic_id. Splits and merges are permanent. add_fact: topic_id, kind, text, turn_id, quote. open_question: topic_id, text, intent, turn_ids. update_question: question_id, state, and for any state except open answer_turn_id with answer_quote. revise_source: after a caption correction, name topic_id, turn_id, an exact quote from the corrected visible caption and either question_id or entry_id. Set reanchor=true for a still valid item, text to replace its wording, or retract=true to remove it."),
            "topic_id":text("Existing topic ID."),
            "title":text("Descriptive subject title, up to 180 characters."),
            "summary":text("Current account of the topic, up to 600 characters. Rewrite it when an answer arrives or a fact is replaced. Empty removes it."),
            "status":choice(json!(["open","covered","deferred"]), "Topic status. Settle its open questions before closing it."),
            "source_topic_id":text("Topic to split. It is removed once its items are in the new topics, and its title is free again."),
            "topics":{"type":"array","minItems":2,
                "description":"New topics that replace the source topic. List the one that continues its main subject first. Together they take every fact and every question of the source topic, including settled questions, each exactly once.",
                "items":{"type":"object","properties":{
                    "title":text("Descriptive subject title, up to 180 characters."),
                    "summary":{"anyOf":[text("Current account of this new topic, up to 600 characters."),{"type":"null"}]},
                    "entry_ids":{"type":"array","minItems":1,"items":{"type":"string"},
                        "description":"entry_id and question_id values that move to this topic. If an ID is missing, the result names it and changes nothing."},
                    "ref":{"anyOf":[text("Your short name for this new topic, such as new-1."),{"type":"null"}]}},
                    "required":["title","summary","entry_ids","ref"],"additionalProperties":false}},
            "source_topic_ids":list("string", "Topics that disappear into the target."),
            "target_topic_id":text("Topic that keeps its ID."),
            "combined_title":text("New title for the merged topic."),
            "entry_id":text("Fact on the revised source turn."),
            "reanchor":{"type":"boolean","description":"Move the quote to the corrected source and preserve the item and its progress."},
            "retract":{"type":"boolean","description":"Remove an item invalidated by corrected speech."},
            "replaces_entry_id":text("Fact this one answers, completes or corrects, including one that recorded the answer as unknown. It keeps its ID and its earlier reading moves to history. Omit for a separate fact or a competing account."),
            "kind":choice(json!(["decision","action","observation","issue","proposal"]), "Fact kind. A decision needs evidence of agreement."),
            "text":text("The fact or the question, up to 480 characters."),
            "turn_id":number("Turn containing quote."),
            "quote":text("Short contiguous substring copied from the turn's text field."),
            "owner":text("Person responsible for an action, if stated."),
            "deadline":text("Deadline of an action, if stated."),
            "intent":text("Short stable key for what the question asks."),
            "turn_ids":list("integer", "Turns in which the question was asked."),
            "question_id":text("Existing question ID."),
            "state":choice(json!(["open","partial","tentative","unknown","answered","negative","deferred"]),
                "partial needs gaps. unknown means a participant said they do not know. negative means the answer is no."),
            "known":text("What participants have established so far."),
            "gaps":list("string", "What is still missing."),
            "answer":text("The answer as stated by participants."),
            "answer_turn_id":number("Turn containing answer_quote."),
            "answer_quote":text("Short contiguous substring copied from the answering turn's text field."),
            "speaker_independent":{"type":"boolean","description":"True only if the answer holds regardless of who said it. Needed when the speaker label ends with (?)."},
            "follow_up_question_id":text("Only for an action that exists solely to get the answer to this deferred question. Minuta completes it when the answer is recorded. Leave it out for any other commitment, even one made in the same sentence, and for an action that involves more than getting this answer. Repeat it when revising the action.")
        }),
    )
}

fn note() -> Value {
    patch(
        "note_rev",
        json!({
            "op":choice(json!(["set_title","set_tldr","upsert_section","remove_section"]),
                "set_title: title. set_tldr: markdown. upsert_section: layer, section_id, heading, markdown. remove_section: layer, section_id."),
            "title":text("Short meeting title, up to 100 characters."),
            "markdown":text("Body text only. Headings start at ####."),
            "layer":choice(json!(["note","details"]), "note for the concise overview, details for supporting discussion. Specify the layer on removal. Upserts default to note."),
            "section_id":text("Stable slug within this layer."),
            "heading":text("Section heading without #."),
            "after_section_id":text("Place the section after this one in the same layer. Empty puts it first. Omit to keep its place or append.")
        }),
    )
}

fn transcript() -> Value {
    patch(
        "transcript_rev",
        json!({
            "op":choice(json!(["correct","resegment","attribute"]),
                "correct: turn_id, heard, likely, reason, confidence. resegment: turn_ids and rows. attribute: turn_id, reason and either speaker or parts."),
            "turn_ids":{"type":"array","items":{"type":"integer"},"minItems":2,"maxItems":4,
                "description":"Adjacent visible captions in order, same speaker and channel."},
            "rows":{"type":"array","minItems":1,"maxItems":4,
                "description":"Complete new wording by input ID in transcript order. Omit an emptied ID or give it empty text.",
                "items":{"type":"object","properties":{"turn_id":number("Input ID."),"text":text("One line.")},
                    "required":["turn_id","text"],"additionalProperties":false}},
            "turn_id":number("Turn to correct or attribute."),
            "speaker":text("Remote speaker label or explicitly spoken name."),
            "parts":{"type":"array","minItems":2,"maxItems":4,
                "description":"Consecutive verbatim parts of one remote turn, with at least two speakers.",
                "items":{"type":"object","properties":{"speaker":text("Remote speaker."),"text":text("Exact words.")},
                    "required":["speaker","text"],"additionalProperties":false}},
            "heard":text("Whole words occurring exactly once in the turn as currently displayed."),
            "likely":text("What was said, in the spoken language, up to 6 words."),
            "reason":text("Why the wording or speaker is right."),
            "confidence":{"type":"number","description":"0.95-1. Leave uncertain wording alone."},
            "vocabulary":{"type":"boolean","description":"True for a name or term worth adding to the vocabulary."}
        }),
    )
}

fn hint() -> Value {
    patch(
        "hint_rev",
        json!({
            "op":choice(json!(["show","resolve"]),
                "show: kind, text, why, intent, and topic_id or subject. resolve: hint_id, turn_id, quote, resolution."),
            "kind":choice(json!(["ask","reply","suggest","clarify","remind","challenge","revisit"]), "Kind of cue."),
            "text":text("Words the local user can use now, up to 600 characters."),
            "why":text("Why this helps now."),
            "source_turn_ids":list("integer", "Every caption that text or why relies on. Empty if none."),
            "topic_id":text("Related topic."),
            "subject":text("Subject of a hint without a topic."),
            "intent":text("Short stable key. Reuse it to revise the same card."),
            "requested":{"type":"boolean","description":"True when answering an explicit request."},
            "request_turn_id":number("Caption containing the request."),
            "qa":number("Index of the private answer used."),
            "importance":choice(json!(["low","normal","high"]), "Controls how long the card stays."),
            "merge_targets":list("string", "Topic IDs to offer for merging."),
            "hint_id":text("Card to resolve."),
            "turn_id":number("Turn containing quote."),
            "quote":text("Exact words that settle the card."),
            "resolution":choice(json!(["answered","completed","attempted","tested_passed","tested_failed","rejected","superseded"]),
                "attempted means tried with an unknown result.")
        }),
    )
}

/// Dynamic tools for `thread/start`.
fn catalog() -> [Function; 5] {
    let function = |name: &str, description: &str, input_schema| Function {
        name: name.into(),
        description: description.into(),
        input_schema,
        defer_loading: None,
    };
    [
        function(
            GET_STATE,
            "Read revisions, topics, open questions, note sections, active hints or a bounded slice of turns.",
            state(),
        ),
        function(
            BOARD,
            "Update topics, evidence-backed facts and questions. Returns new IDs and the fact count per topic.",
            board(),
        ),
        function(
            NOTE,
            "Change the title, TL;DR or individual sections of the meeting note. Other sections stay as they are.",
            note(),
        ),
        function(
            TRANSCRIPT,
            "Correct misheard words, attribute remote speech or move a sentence boundary across adjacent captions.",
            transcript(),
        ),
        function(
            HINT,
            "Show or resolve cue cards for the local user.",
            hint(),
        ),
    ]
}

/// The catalog for an isolated thread. Codex 0.180 accepts only standalone
/// functions there and rejects the thread if they are in a namespace.
pub(in crate::desktop) fn functions() -> Vec<ToolSpec> {
    catalog().into_iter().map(ToolSpec::Function).collect()
}

/// The only tool of the isolated audio lane.
pub(in crate::desktop) fn editor() -> Vec<ToolSpec> {
    catalog()
        .into_iter()
        .filter(|f| f.name == TRANSCRIPT)
        .map(|mut f| {
            // Hints that cite the caption stay on screen only for these.
            f.input_schema["properties"]["ops"]["items"]["properties"]["spelling_only"] = json!({
                "type":"boolean",
                "description":"Set it on every correct. True if only the spelling changes. False if the meaning, a name or a figure changes."
            });
            ToolSpec::Function(f)
        })
        .collect()
}

/// One operation of the structured update. Strict output needs every property
/// to be required, so an optional field accepts null.
fn operation(properties: &Value, op: &str, required: &[&str], optional: &[&str]) -> Value {
    let mut fields = json!({"op":{"type":"string","enum":[op]}});
    let mut names = vec!["op"];
    for name in required {
        fields[*name] = properties[*name].clone();
        names.push(name);
    }
    for name in optional {
        let field = if *name == "ref" {
            text("Your short name for the new item, such as new-1.")
        } else {
            properties[*name].clone()
        };
        fields[*name] = json!({"anyOf":[field,{"type":"null"}]});
        names.push(name);
    }
    json!({"type":"object","properties":fields,"required":names,"additionalProperties":false})
}

/// The final message of one live turn on a persisted thread. The operations are
/// the ones of the tools above, applied by the same engine. Keep the schema
/// stable across private turns and live audio mode changes.
pub(in crate::desktop) fn update() -> Value {
    let list = |tool: &Value, build: &dyn Fn(&Value) -> Vec<Value>| {
        let properties = &tool["properties"]["ops"]["items"]["properties"];
        json!({"type":"array","maxItems":super::MAX_OPS,"items":{"anyOf":build(properties)}})
    };
    let mut fields = json!({
        "board_ops":list(&board(), &|p| vec![
            operation(p, "create_topic", &["title"], &["summary","ref"]),
            operation(p, "update_topic", &["topic_id"], &["title","status","summary"]),
            operation(p, "split_topic", &["source_topic_id","topics"], &[]),
            operation(p, "merge_topics", &["source_topic_ids","target_topic_id"], &["combined_title"]),
            operation(p, "add_fact", &["topic_id","kind","text","turn_id","quote"], &["replaces_entry_id","owner","deadline","follow_up_question_id","ref"]),
            operation(p, "open_question", &["topic_id","text","intent","turn_ids"], &["known","gaps","ref"]),
            operation(p, "update_question", &["question_id","state"], &["known","gaps","answer","answer_turn_id","answer_quote","speaker_independent"]),
            operation(p, "revise_source", &["topic_id","turn_id","quote"], &["question_id","entry_id","text","reanchor","retract"]),
        ]),
        "hint_ops":list(&hint(), &|p| vec![
            operation(p, "show", &["kind","text","why","intent","source_turn_ids"], &["topic_id","subject","requested","request_turn_id","qa","importance","merge_targets"]),
            operation(p, "resolve", &["hint_id","turn_id","quote","resolution"], &[]),
        ]),
        "note_ops":list(&note(), &|p| vec![
            operation(p, "set_title", &["title"], &[]),
            operation(p, "set_tldr", &["markdown"], &[]),
            operation(p, "upsert_section", &["layer","section_id","heading","markdown"], &["after_section_id"]),
            operation(p, "remove_section", &["layer","section_id"], &[]),
        ]),
        "answer":{"anyOf":[text("Markdown reply to the private user, if any."),{"type":"null"}]},
        "command_text":{"anyOf":[text("For a Private command with attached audio, the words you hear, verbatim in the language spoken."),{"type":"null"}]},
        "answer_topic_id":{"anyOf":[text("Existing topic ID for the private answer, if relevant."),{"type":"null"}]},
        "summary_line":text("One plain sentence for the reader of this thread."),
        "command_ops":{"type":"array","maxItems":super::MAX_OPS,"description":"Explicit private commands only. Otherwise empty.",
            "items":{"anyOf":[
                operation(&Value::Null,"dismiss_hints",&[],&[]),
                operation(&json!({"text":text("Personal task requested by the user.")}),"add_task",&["text"],&[]),
                operation(&json!({"text":text("Text to append to My notes.")}),"add_personal_note",&["text"],&[])
            ]}}
    });
    fields["transcript_ops"] = list(&transcript(), &|p| {
        vec![
            operation(
                p,
                "correct",
                &["turn_id", "heard", "likely", "reason", "confidence"],
                &["vocabulary"],
            ),
            operation(p, "resegment", &["turn_ids", "rows"], &[]),
            operation(
                p,
                "attribute",
                &["turn_id", "reason"],
                &["speaker", "parts"],
            ),
        ]
    });
    let names = fields
        .as_object()
        .map(|f| f.keys().cloned().collect::<Vec<_>>());
    json!({"type":"object","properties":fields,"required":names,"additionalProperties":false})
}

/// The catalog with a namespace, for a thread that also has other tools. The
/// persisted meeting thread carries none, so it also works without Minuta.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Persisted threads register no Minuta tools")
)]
pub(in crate::desktop) fn tools() -> Vec<ToolSpec> {
    vec![ToolSpec::Namespace {
        name: NAMESPACE.into(),
        description: "Read and patch the live meeting.".into(),
        tools: catalog().into_iter().map(NamespaceTool::Function).collect(),
    }]
}
