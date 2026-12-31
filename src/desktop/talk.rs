//! Explicit voice input and actions on an existing transcript turn.
use super::actions::{Intent, VoiceAction};
use super::view::{column, icon, left_row, row};
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum UseTurn {
    Ask,
    Thread,
    Command,
    Note,
    Action,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Destination {
    Command,
    Question,
    Note,
}

/// How much of its name a hold button shows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TalkLabel {
    Full,
    Short,
    Icon,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Entry {
    pub ms: u64,
    pub text: String,
    pub destination: Destination,
    pub reply: Option<usize>,
    pub topic_id: Option<String>,
}

impl Entry {
    pub fn label(&self) -> &'static str {
        match self.destination {
            Destination::Question => tr("Private question", "Pytanie prywatne"),
            Destination::Note => tr("Dictation", "Dyktowanie"),
            Destination::Command => tr("Private command", "Polecenie prywatne"),
        }
    }
}

pub(super) fn read(dir: &Path) -> Result<Vec<Entry>> {
    match fs::read(dir.join("voice-input.json")) {
        Ok(data) => serde_json::from_slice(&data).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.to_string()),
    }
}

pub(super) struct Talk {
    pub holding: bool,
    destination: Destination,
    feed: live::Feed,
    release: Option<tokio::sync::oneshot::Sender<()>>,
    // The words in the last frame.
    shown: String,
}

impl Talk {
    #[cfg(test)]
    pub fn holding(feed: live::Feed) -> Self {
        Self {
            holding: true,
            destination: Destination::Command,
            feed,
            release: None,
            shown: String::new(),
        }
    }

    fn words(&self) -> String {
        let f = self.feed.lock().unwrap();
        f.lines
            .values()
            .cloned()
            .chain(
                f.preview()
                    .lines()
                    .map(|l| actions::split_line(l).2.to_owned()),
            )
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Dictation has its own feed, which the meeting sample says nothing about.
    pub fn changed(&mut self) -> bool {
        let words = self.words();
        let changed = words != self.shown;
        self.shown = words;
        changed
    }
}

/// Words for a command, with their clip when the agent hears it itself.
pub(super) struct Spoken {
    pub text: String,
    pub clip: Option<Vec<i16>>,
    /// The history entry that holds the text.
    entry: Option<usize>,
    /// When the user started to speak.
    ms: Option<u64>,
}

impl Spoken {
    pub fn new(text: String, clip: Option<Vec<i16>>) -> Self {
        Self {
            text,
            clip,
            entry: None,
            ms: None,
        }
    }
}

impl Desktop {
    pub(super) fn voice_target(&self, cx: &App) -> QuestionDraft {
        QuestionDraft {
            text: String::new(),
            image: None,
            topic_id: self
                .session
                .ask_topic
                .clone()
                .or_else(|| self.questions.get(self.reply?)?.topic_id.clone()),
            ..self.question_state(cx)
        }
    }
    pub(super) fn fresh_voice_question(&self, cx: &App) -> QuestionDraft {
        QuestionDraft {
            reply: None,
            topic_id: None,
            ..self.voice_target(cx)
        }
    }
    fn thread_target(&self, cx: &App) -> QuestionDraft {
        let mut target = self.voice_target(cx);
        if target.reply.is_none() && target.topic_id.is_none() {
            target.reply = self.questions.iter().rposition(|q| q.answer.is_some());
            target.topic_id = target
                .reply
                .and_then(|i| self.questions[i].topic_id.clone());
        }
        target
    }
    pub(super) fn spoken_question(
        &mut self,
        text: String,
        mut draft: QuestionDraft,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        draft.text = text;
        if self.recording {
            if !self.ui.visible(Page::Ask) {
                self.select_panel(Page::Ask, w, cx);
            }
        } else {
            self.session.tab = Tab::Questions;
        }
        if !self.can_ask() {
            return Err(tr(
                "Finish the current question first.",
                "Najpierw dokończ bieżące pytanie.",
            )
            .into());
        }
        self.request_with("ask", Some(draft), false, w, cx)
    }
    pub(super) fn dispatch_voice(
        &mut self,
        ms: u64,
        destination: Destination,
        text: String,
        target: QuestionDraft,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.dispatch_spoken(ms, destination, Spoken::new(text, None), target, w, cx)
    }

    pub(super) fn dispatch_spoken(
        &mut self,
        ms: u64,
        destination: Destination,
        mut spoken: Spoken,
        target: QuestionDraft,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        spoken.ms = Some(ms);
        // Without recognized words the entry waits for what the agent hears.
        let saved = if spoken.text.trim().is_empty() {
            Ok(())
        } else {
            let saved = self.remember_voice(ms, destination, &spoken.text, &target);
            if saved.is_ok() {
                spoken.entry = self.session.voice_entries.len().checked_sub(1);
            }
            saved
        };
        self.meeting_event(
            json!({"kind":"voice_input","input_ms":ms,"destination":destination,
            "history_saved":saved.is_ok(),"reply":target.reply,"topic":target.topic_id}),
        );
        match destination {
            Destination::Question => self.spoken_question(spoken.text, target, w, cx),
            Destination::Note => self.execute_voice(
                Intent {
                    action: VoiceAction::Note,
                    topic_ids: vec![],
                    text: spoken.text,
                },
                w,
                cx,
            ),
            Destination::Command => self.interpret_spoken(spoken, target, w, cx),
        }?;
        if let Err(error) = saved {
            self.message = format!(
                "{} {error}",
                tr(
                    "Voice history could not be saved.",
                    "Nie udało się zapisać historii głosowej."
                )
            );
        }
        Ok(())
    }

    pub(super) fn remember_voice(
        &mut self,
        ms: u64,
        destination: Destination,
        text: &str,
        target: &QuestionDraft,
    ) -> Result<()> {
        let Some(id) = &self.id else { return Ok(()) };
        let dir = store::folder(&self.backend.root, id)?;
        let mut entries = read(&dir)?;
        entries.push(Entry {
            ms,
            text: text.to_owned(),
            reply: target.reply,
            topic_id: target.topic_id.clone(),
            destination,
        });
        self.save_voice(&dir, entries)
    }

    fn save_voice(&mut self, dir: &Path, entries: Vec<Entry>) -> Result<()> {
        store::replace(
            &dir.join("voice-input.json"),
            serde_json::to_vec_pretty(&entries).map_err(|e| e.to_string())?,
        )?;
        self.session.voice_entries = entries;
        self.list.remeasure_items(0..self.lines.len() + 1);
        Ok(())
    }

    /// Keep the words the agent heard, so that the user can edit and repeat them.
    fn heard_voice(
        &mut self,
        ms: u64,
        entry: Option<usize>,
        heard: &str,
        target: &QuestionDraft,
    ) -> Result<()> {
        let Some(at) = entry else {
            return self.remember_voice(ms, Destination::Command, heard, target);
        };
        let Some(id) = &self.id else { return Ok(()) };
        let dir = store::folder(&self.backend.root, id)?;
        let mut entries = read(&dir)?;
        match entries.get_mut(at) {
            Some(entry) if entry.text != heard => entry.text = heard.to_owned(),
            _ => return Ok(()),
        }
        self.save_voice(&dir, entries)
    }
    pub(super) fn talk_button(
        &self,
        destination: Destination,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        self.talk_control(destination, TalkLabel::Full, cx)
    }
    pub(super) fn talk_control(
        &self,
        destination: Destination,
        size: TalkLabel,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = self
            .session
            .talk
            .as_ref()
            .is_some_and(|t| t.holding && t.destination == destination);
        let ready = self.session.talk.is_none() && !self.session.voice_pending && self.can_ask();
        let label = if destination == Destination::Note {
            tr("Hold to dictate", "Przytrzymaj, by dyktować")
        } else if destination == Destination::Question {
            if self.thread_target(cx).reply.is_some() {
                tr("Hold to reply", "Przytrzymaj, by odpowiedzieć")
            } else {
                tr("Hold to ask", "Przytrzymaj, by zapytać")
            }
        } else {
            tr("Hold for command", "Polecenie głosowe")
        };
        let c = cx.theme().colors;
        let command = destination == Destination::Command;
        row()
            .id(match destination {
                Destination::Question => "hold-ask",
                Destination::Command => "hold-talk",
                Destination::Note => "hold-note",
            })
            .test_support()
            .role(Role::Button)
            .aria_label(label)
            .rounded_md()
            .flex_shrink_0()
            .gap_1()
            .px_2()
            .h(px(if command { view::DECK_BUTTON } else { 23. }))
            .bg(if active {
                c.success.opacity(0.25)
            } else {
                c.primary.opacity(0.14)
            })
            .text_color(if active { c.success } else { c.primary })
            .text_xs()
            // Without its text a microphone would read as a mute button.
            .child(view::icon(
                if size == TalkLabel::Full {
                    Glyph::Mic
                } else {
                    Glyph::Sparkles
                },
                14.,
                cx,
            ))
            .when(size == TalkLabel::Full, |d| d.child(label))
            .when(size == TalkLabel::Short, |d| {
                d.child(tr("Command", "Polecenie"))
            })
            .when(command, |d| {
                let tip = tr(
                    "Hold and speak a private command for the assistant",
                    "Przytrzymaj i wypowiedz prywatne polecenie dla asystenta",
                );
                d.tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip).build(w, cx))
            })
            .when(!ready && !active, |d| d.opacity(0.55))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |v, _, _, cx| {
                    if v.session
                        .talk
                        .as_ref()
                        .is_some_and(|t| t.holding && t.destination == destination)
                    {
                        v.end_talk(false, cx);
                    }
                }),
            )
            .when(ready, |d| {
                d.cursor_pointer().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, _, w, cx| {
                        if let Err(e) = v.start_talk(destination, w, cx) {
                            v.message = e;
                        }
                        cx.notify();
                    }),
                )
            })
    }
    pub(super) fn talk_status(&self, talk: &Talk, cx: &App) -> Div {
        let words = talk.words();
        let state = if talk.holding {
            tr(
                "Release to send · Esc cancels",
                "Puść, by wysłać · Esc anuluje",
            )
        } else {
            tr(
                "Processing voice… · Esc cancels",
                "Przetwarzanie głosu… · Esc anuluje",
            )
        };
        row()
            .gap_2()
            .p_2()
            .bg(cx.theme().colors.primary.opacity(0.12))
            .child(self.small(state).truncate())
            .child(div().min_w_0().flex_1().truncate().child(words))
            .child(
                self.small(tr("Teams mic unchanged", "Mikrofon Teams bez zmian"))
                    .truncate(),
            )
    }
    /// Who hears the clip of a voice input. One session hears the command
    /// itself. Next to a separate audio session, a temporary one checks the
    /// wording first. Questions and dictation never keep a clip.
    pub(super) fn command_listener(&self, destination: Destination) -> Option<agent::AgentAudio> {
        let audio = self.prefs.agent_audio;
        (destination == Destination::Command
            && self.agent().is_some()
            && audio != agent::AgentAudio::Off)
            .then_some(audio)
    }

    fn start_talk(
        &mut self,
        destination: Destination,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if self.session.talk.is_some()
            || !self.recording
            || self.paused
            || !self.analysis_enabled()
            || self.session.voice_pending
            || !self.can_ask()
        {
            return Ok(());
        }
        let (audio, settings, meeting, engine) = {
            let slot = self.backend.recording.lock().unwrap();
            let s = slot
                .as_ref()
                .filter(|s| Some(&s.meeting.id) == self.id.as_ref())
                .ok_or_else(|| tr("No active meeting.", "Brak aktywnego spotkania.").to_owned())?;
            let settings = s.settings.borrow().clone();
            (
                s.recorder.hold()?,
                settings,
                s.feed.clone(),
                s.engine.clone(),
            )
        };
        let ms = self.ms();
        let target = if destination == Destination::Question {
            self.thread_target(cx)
        } else {
            self.voice_target(cx)
        };
        let feed = live::Feed::default();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.session.talk = Some(Talk {
            destination,
            holding: true,
            feed: feed.clone(),
            release: Some(tx),
            shown: String::new(),
        });
        let listener = self.command_listener(destination);
        let direct = listener == Some(agent::AgentAudio::Single);
        let correction = (listener == Some(agent::AgentAudio::Ephemeral))
            .then(|| self.id.clone())
            .flatten();
        let worker = feed.clone();
        let generation = self.generation;
        self.message.clear();
        self.task(
            w,
            cx,
            move |b| async move {
                let listen = live::dictate(
                    audio,
                    settings.clone(),
                    &worker,
                    engine,
                    direct || correction.is_some(),
                );
                let (result, clip) = finish_dictation(listen, rx, &worker, &meeting).await;
                if direct && clip.is_some() {
                    // A failed local recognition does not matter to the agent.
                    return Ok(Ok(Spoken::new(result.unwrap_or_default(), clip)));
                }
                if let (Some(id), Some(pcm)) = (correction, clip) {
                    let dir = store::folder(&b.root, &id)?;
                    let provisional = result.as_deref().unwrap_or_default();
                    let reading =
                        crate::quality::read_clip(&pcm, &settings, Some(provisional), |charge| {
                            crate::update_bill(&b, &dir, &id, |report| {
                                report.astra(charge, true);
                                Ok(())
                            })
                        });
                    return Ok(check_clip(reading, Duration::from_secs(9))
                        .await
                        .map_or(result, Ok)
                        .map(|text| Spoken::new(text, None)));
                }
                Ok(result.map(|text| Spoken::new(text, None)))
            },
            move |v, result, w, cx| {
                if generation != v.generation
                    || !v
                        .session
                        .talk
                        .as_ref()
                        .is_some_and(|t| Arc::ptr_eq(&t.feed, &feed))
                {
                    return;
                }
                let sent = v.session.talk.as_ref().is_some_and(|t| !t.holding);
                v.end_talk(true, cx);
                let result = result.flatten().and_then(|spoken| {
                    if !sent
                        || target.account != v.prefs.account
                        || !v.analysis_enabled()
                        || !v.recording
                        || v.paused
                    {
                        return Err(tr("Voice input cancelled.", "Anulowano głos.").into());
                    }
                    if spoken.text.trim().is_empty() && spoken.clip.is_none() {
                        return Err(tr(
                            "Nothing heard. Hold and try again.",
                            "Nie wykryto mowy. Przytrzymaj i spróbuj ponownie.",
                        )
                        .into());
                    }
                    v.dispatch_spoken(ms, destination, spoken, target, w, cx)
                });
                if let Err(e) = result {
                    v.message = e;
                }
            },
        );
        Ok(())
    }

    pub(super) fn end_talk(&mut self, cancel: bool, cx: &mut Context<Self>) {
        let Some(talk) = self.session.talk.as_mut() else {
            return;
        };
        if talk.holding {
            if let Some(s) = self.backend.recording.lock().unwrap().as_ref() {
                s.recorder
                    .release(!cancel && talk.destination == Destination::Command);
            }
            talk.holding = false;
            if !cancel && let Some(tx) = talk.release.take() {
                let _ = tx.send(());
            }
        }
        if cancel {
            self.session.talk = None;
        }
        cx.notify();
    }

    pub(super) fn run_edited_command(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let words = self.get("question", cx).trim().to_owned();
        if self.session.voice_pending
            || !self.can_ask()
            || words.is_empty()
            || self.session.image.is_some()
        {
            return Ok(());
        }
        self.dispatch_voice(
            self.ms(),
            Destination::Command,
            words,
            self.voice_target(cx),
            w,
            cx,
        )?;
        self.session.editing_command = None;
        self.set("question", "", w, cx);
        Ok(())
    }

    pub(super) fn interpret_turn(
        &mut self,
        text: String,
        target: QuestionDraft,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.interpret_spoken(Spoken::new(text, None), target, w, cx)
    }

    fn interpret_spoken(
        &mut self,
        spoken: Spoken,
        target: QuestionDraft,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let Spoken {
            text,
            clip,
            entry,
            ms: spoken_ms,
        } = spoken;
        if self.session.voice_pending || !self.analysis_enabled() {
            return Err(tr(
                "Voice commands unavailable.",
                "Polecenia głosowe są niedostępne.",
            )
            .into());
        }
        let Some(id) = self.id.clone() else {
            return Ok(());
        };
        let command_ms = self.ms();
        if let Some(agent) = self.agent().cloned().filter(|_| self.recording) {
            if self.paused || self.session.stopping || !self.can_ask() {
                return Err(tr(
                    "Voice commands unavailable.",
                    "Polecenia głosowe są niedostępne.",
                )
                .into());
            }
            let generation = self.generation;
            self.session.voice_pending = true;
            self.session.command_feedback = Some((
                text.clone(),
                tr("Running command…", "Wykonuję polecenie…").into(),
            ));
            if !self.ui.visible(Page::Ask) {
                self.select_panel(Page::Ask, w, cx);
            }
            let command = crate::quality::Command {
                words: text.clone(),
                clip,
            };
            self.task(w,cx,move |b| async move {
                let dir=store::folder(&b.root,&id)?;
                agent.command(&b,&dir,&id,command).await.map_err(crate::notes::Failure::message)
            },move |v,result,_,_| {
                if generation!=v.generation {return;}
                v.session.voice_pending=false;
                let mut words=text;
                let feedback=match result {
                    Ok(done)=>{
                        if let Some(heard)=done.heard {
                            if let Err(error)=v.heard_voice(spoken_ms.unwrap_or(command_ms),entry,&heard,&target) {
                                v.message=error;
                            }
                            words=heard;
                        }
                        command_result(done.answer,&done.receipts)
                    }
                    Err(error)=>error
                };
                v.meeting_event(json!({"kind":"command_route","command_ms":command_ms,"action":"astra_agent"}));
                v.session.command_feedback=Some((words,feedback));
                v.ui.answer_scroll.scroll_to_bottom();
            });
            return Ok(());
        }
        if text.trim().is_empty() {
            return Err(tr(
                "Nothing heard. Hold and try again.",
                "Nie wykryto mowy. Przytrzymaj i spróbuj ponownie.",
            )
            .into());
        }
        let model = self.get("memory_model", cx);
        let generation = self.generation;
        let account = target.account.clone();
        let saved = id.clone();
        let recording = self.recording;
        let topics = self.command_topics();
        let extra = crate::notes::Extra {
            context: json!({"topics":topics}),
            ..Default::default()
        };
        self.session.voice_pending = true;
        self.task(
            w,
            cx,
            move |b| async move {
                let key = crate::notes::Account {
                    root: &b.root,
                    profile: &account,
                };
                let reply = crate::notes::ask(
                    &key,
                    &model,
                    "voice",
                    "explicit",
                    "",
                    &text,
                    "",
                    &extra,
                    |_| {},
                )
                .await
                .map_err(crate::notes::Failure::message)?;
                crate::update_bill(&b, &b.root.join(&saved), &saved, |report| {
                    report.record("voice", &model, reply.charge, reply.plan);
                    Ok(())
                })?;
                Intent::parse(&reply.text?)
            },
            move |v, result, w, cx| {
                if v.generation != generation || v.id.as_ref() != Some(&id) {
                    return;
                }
                v.session.voice_pending = false;
                let intent = match result {
                    Ok(intent) => intent,
                    Err(error) => {
                        v.meeting_event(json!({"kind":"command_route","command_ms":command_ms,"result":"interpretation_failed"}));
                        v.message = error;
                        return;
                    }
                };
                if !v.analysis_enabled()
                    || v.prefs.account != target.account
                    || v.session.stopping
                    || v.recording != recording
                    || (recording && v.paused)
                    || v.busy.is_some()
                {
                    v.meeting_event(json!({"kind":"command_route","command_ms":command_ms,"result":"skipped","action":intent.action}));
                    v.message = tr(
                        "Meeting state changed. Voice command skipped.",
                        "Stan spotkania się zmienił. Pominięto polecenie głosowe.",
                    )
                    .into();
                    return;
                }
                let action=intent.action;
                let result = if !v.targets_current(&intent,&topics) {
                    Err(tr("The topics have changed. Repeat the command.","Tematy się zmieniły. Powtórz polecenie.").into())
                } else if intent.action == VoiceAction::Ask {
                    v.spoken_question(intent.text, target, w, cx)
                } else {
                    v.execute_voice(intent, w, cx)
                };
                v.meeting_event(json!({"kind":"command_route","command_ms":command_ms,"action":action,
                    "result":if action==VoiceAction::Ignore{"unrecognized"}else if result.is_err(){"failed"}else{"dispatched"}}));
                if action == VoiceAction::Ignore {
                    v.ui.confirm(tr("No command recognized. Try again or type a question.", "Nie rozpoznano polecenia. Spróbuj ponownie lub wpisz pytanie."));
                    v.ui.command_notice = true;
                } else if let Err(e) = result {
                    v.message = e;
                }
            },
        );
        Ok(())
    }
    pub(super) fn execute_command_ops(
        &mut self,
        args: &Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Value {
        let current = self
            .orientation()
            .is_some_and(|delta| delta["state"]["board_rev"] == args["base_rev"]);
        let mut results = Vec::new();
        for op in args["ops"].as_array().into_iter().flatten() {
            let text = op["text"].as_str().unwrap_or_default().trim();
            let action = match op["op"].as_str() {
                Some("dismiss_hints") => VoiceAction::DismissHints,
                Some("undo_merge") if current => VoiceAction::UndoMerge,
                Some("undo_merge") => {
                    let message = tr(
                        "The topics have changed. Repeat the command.",
                        "Tematy się zmieniły. Powtórz polecenie.",
                    );
                    results.push(json!({"status":"stale","message":message}));
                    continue;
                }
                Some("add_task") if !text.is_empty() => VoiceAction::AddAction,
                Some("add_personal_note") if !text.is_empty() => VoiceAction::Note,
                _ => {
                    let message = tr("Invalid voice command.", "Nieprawidłowe polecenie głosowe.");
                    results.push(json!({"status":"invalid","message":message}));
                    continue;
                }
            };
            let intent = Intent {
                action,
                text: text.into(),
                topic_ids: vec![],
            };
            results.push(match self.execute_voice(intent, w, cx) {
                Ok(()) => json!({"op":op["op"],"status":"ok"}),
                Err(message) => json!({"op":op["op"],"status":"error","message":message}),
            });
        }
        json!({"results":results})
    }

    pub(super) fn dismiss_cues(&mut self, cx: &App) -> Result<()> {
        for i in 0..self.hints.len() {
            if !self.hints[i].hidden && !self.hints[i].pinned {
                self.change_hint(i, false, cx)?;
            }
        }
        Ok(())
    }
    pub(super) fn turn_menu(&self, w: &Window, cx: &Context<Self>) -> Div {
        let Some((index, line)) = &self.speaker_target else {
            return div();
        };
        let (stamp, speaker, _) = actions::split_line(line);
        let c = cx.theme().colors;
        let actions = self.session.turn_actions;
        let mut menu = column().w(px(306.)).text_sm().gap_1p5();
        let mut bar = row().gap_1().border_b_1().border_color(c.border).pb_1p5();
        for (tab, label) in [
            (false, tr("Speaker", "Mówca")),
            (true, tr("Actions", "Akcje")),
        ] {
            bar = bar.child(
                self.control(A::TurnActions(tab), label, actions == tab, true, cx)
                    .label(label),
            );
        }
        menu = menu.child(
            bar.child(div().flex_1())
                .child(self.small(stamp.to_owned())),
        );
        if self
            .turns
            .get(*index)
            .is_some_and(|r| !r.parts(line).is_empty())
        {
            menu = menu.child(self.small(tr(
                "Saving the whole turn replaces every speaker. Editing across speakers can remove the split.",
                "Zapis całej wypowiedzi zastąpi wszystkich mówców. Edycja na granicy głosów może usunąć podział.",
            )));
        }
        if actions {
            menu = menu.child(self.turn_actions(cx));
        } else if live::local(speaker) {
            let lang = crate::i18n::current();
            for (label, detail) in [
                ("Ja", tr("Part of the conversation", "Wypowiedź w rozmowie")),
                (
                    live::MUTED,
                    tr(
                        "Private speech while muted",
                        "Prywatna wypowiedź po wyciszeniu",
                    ),
                ),
                (
                    live::COMMAND,
                    tr("Addressed to Minuta", "Wypowiedź do Minuty"),
                ),
            ] {
                let active = speaker == label;
                let title = lang.speaker(label);
                menu = menu.child(
                    self.control(A::MicLabel(label), title, active, true, cx)
                        .w_full()
                        .h_auto()
                        .py_1p5()
                        .child(
                            left_row()
                                .child(
                                    column()
                                        .flex_1()
                                        .items_start()
                                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                                        .child(self.small(detail)),
                                )
                                .when(active, |r| r.child(div().text_color(c.primary).child("✓"))),
                        ),
                );
            }
            menu = menu.child(self.small(tr(
                "Changing the label won’t run a command.",
                "Zmiana oznaczenia nie uruchamia polecenia.",
            )));
        } else {
            menu = menu
                .child(self.field("speaker", tr("Speaker name", "Imię mówcy")))
                .child(
                    row()
                        .gap_1p5()
                        .child(self.button(A::Unknown, t("Others"), cx))
                        .child(div().flex_1())
                        .child(
                            self.button(
                                A::Speaker,
                                tr("Save whole turn", "Zapisz całą wypowiedź"),
                                cx,
                            )
                            .primary(),
                        ),
                );
            if self.recording
                && let Some(choices) = self.meter["voiceChoices"].as_array()
                && !choices.is_empty()
            {
                menu = menu.child(self.small(tr(
                    "Apply this name to earlier and future speech in this recording",
                    "Przypisz imię do wcześniejszych i kolejnych wypowiedzi w tym nagraniu",
                )));
                for choice in choices {
                    if let Some(number) = choice[0].as_u64() {
                        let mut label = format!("{} {number}", tr("Name Speaker", "Nazwij mówcę"));
                        if let Some(name) = choice[1].as_str() {
                            label.push_str(&format!(" · {name}"));
                        }
                        menu = menu.child(self.button(A::NameVoice(number), label, cx).w_full());
                    }
                }
            }
            menu = menu.child(
                column()
                    .border_t_1()
                    .border_color(c.border)
                    .pt_1p5()
                    .child(self.button(
                        A::Channel,
                        tr(
                            "Name all remote turns (1:1)",
                            "Przypisz do całego kanału (1:1)",
                        ),
                        cx,
                    ))
                    .child(self.small(tr("Keeps manual edits.", "Zachowuje ręczne zmiany."))),
            );
        }
        column().child(
            column()
                .id("turn-menu")
                .test_support()
                .max_h(w.viewport_size().height - px(70.))
                .child(menu.flex_shrink_0())
                .overflow_y_scrollbar(),
        )
    }

    fn turn_actions(&self, cx: &Context<Self>) -> Div {
        let mut menu = column().gap_1();
        if self.session.reinterpret.is_some() {
            return menu.child(self.audio_retry_control(cx)).child(self.button(
                A::CloseTurn,
                t("Cancel"),
                cx,
            ));
        }
        for (op, label) in [
            (UseTurn::Ask, tr("Ask Minuta", "Zapytaj Minutę")),
            (
                UseTurn::Thread,
                tr("Ask in current thread", "Zapytaj w bieżącym wątku"),
            ),
            (UseTurn::Note, tr("Add as note", "Dodaj jako notatkę")),
            (UseTurn::Action, tr("Create action item", "Utwórz zadanie")),
            (UseTurn::Command, tr("Run as command", "Wykonaj polecenie")),
        ] {
            if op == UseTurn::Thread
                && self.thread_target(cx).reply.is_none()
                && self.session.ask_topic.is_none()
            {
                continue;
            }
            if matches!(op, UseTurn::Ask | UseTurn::Thread | UseTurn::Command)
                && !self.analysis_enabled()
            {
                continue;
            }
            let glyph = match op {
                UseTurn::Ask => Glyph::Sparkles,
                UseTurn::Thread => Glyph::MessageSquareText,
                UseTurn::Note => Glyph::NotebookPen,
                UseTurn::Action => Glyph::ClipboardCheck,
                UseTurn::Command => Glyph::SquareTerminal,
            };
            menu = menu.child(
                self.control(A::UseTurn(op), label, false, true, cx)
                    .w_full()
                    .child(left_row().child(icon(glyph, 16., cx)).child(label)),
            );
        }
        menu.child(
            self.audio_retry_control(cx)
                .border_t_1()
                .border_color(cx.theme().border)
                .pt_1p5(),
        )
    }
    pub(super) fn use_turn(
        &mut self,
        op: UseTurn,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let Some((i, line)) = self.speaker_target.clone() else {
            return Ok(());
        };
        let text = actions::split_line(&line).2.to_owned();
        if self.lines.get(i) != Some(&line) {
            return Err(tr(
                "Select the updated turn.",
                "Wybierz zaktualizowaną wypowiedź.",
            )
            .into());
        }
        self.close_turn_menu();
        match op {
            UseTurn::Ask => self.spoken_question(text, self.fresh_voice_question(cx), w, cx),
            UseTurn::Thread => self.spoken_question(text, self.thread_target(cx), w, cx),
            UseTurn::Note => self.execute_voice(
                Intent {
                    action: VoiceAction::Note,
                    topic_ids: vec![],
                    text,
                },
                w,
                cx,
            ),
            UseTurn::Action => self.add_task(text, self.turns.get(i).map(|t| t.turn_id), cx),
            UseTurn::Command => self.interpret_turn(text, self.voice_target(cx), w, cx),
        }
    }
}

type Dictation = (Result<String>, Option<Vec<i16>>);

async fn finish_dictation(
    listen: impl Future<Output = Dictation>,
    mut release: tokio::sync::oneshot::Receiver<()>,
    worker: &live::Feed,
    meeting: &live::Feed,
) -> Dictation {
    tokio::pin!(listen);
    let cancelled = || (Ok(String::new()), None);
    let result = tokio::select! {
        result=&mut listen=>{
            // Keep the microphone isolated until release even on early failure.
            if release.await.is_ok(){result}else{cancelled()}
        },
        released=&mut release=>match released {
            Err(_)=>cancelled(),
            Ok(())=>tokio::time::timeout(Duration::from_secs(60),listen)
                .await.unwrap_or_else(|_| (Err(tr("Voice input timed out.", "Upłynął czas rozpoznawania mowy.").into()),None))
        }
    };
    let ms = worker.lock().unwrap().sent_ms[0];
    meeting.lock().unwrap().sent_ms[0] += ms;
    result
}

async fn check_clip(
    reading: impl Future<Output = Result<String>>,
    limit: Duration,
) -> Option<String> {
    tokio::time::timeout(limit, reading).await.ok()?.ok()
}

fn command_result(answer: Option<String>, receipts: &Value) -> String {
    let mut lines = Vec::new();
    if let Some(answer) = answer.filter(|a| !a.trim().is_empty()) {
        lines.push(answer);
    }
    for (field, label) in [
        ("command_ops", tr("Private command", "Polecenie prywatne")),
        ("note_ops", tr("Working note", "Notatka robocza")),
        ("board_ops", tr("Topics", "Tematy")),
        ("hint_ops", tr("Hints", "Podpowiedzi")),
    ] {
        let receipt = &receipts[field];
        if receipt.is_null() {
            continue;
        }
        let rows = receipt
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(receipt));
        let mut applied = 0;
        for row in rows {
            if row["status"] != "ok" {
                let reason = row["message"]
                    .as_str()
                    .or_else(|| row["code"].as_str())
                    .unwrap_or_else(|| tr("Change rejected", "Zmiana odrzucona"));
                lines.push(format!("{label} · {reason}"));
            } else if field == "command_ops" {
                lines.push(
                    match row["op"].as_str() {
                        Some("dismiss_hints") => tr("Hints dismissed", "Ukryto podpowiedzi"),
                        Some("add_task") => tr("Action added", "Dodano zadanie"),
                        Some("add_personal_note") => tr("Note added", "Dodano notatkę"),
                        Some("undo_merge") => tr("Merge undone", "Cofnięto połączenie"),
                        _ => label,
                    }
                    .into(),
                );
            } else {
                applied += 1;
            }
        }
        if applied > 0 {
            lines.push(format!(
                "{label} · {applied} {}",
                tr("applied", "zastosowano")
            ));
        }
    }
    if lines.is_empty() {
        lines.push(tr("No changes applied.", "Nie wprowadzono zmian.").into());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{Duration, check_clip, command_result, finish_dictation, live};
    use serde_json::json;

    #[tokio::test]
    async fn early_failure_then_escape_still_accounts_for_sent_audio() {
        let worker = live::Feed::default();
        let meeting = live::Feed::default();
        worker.lock().unwrap().sent_ms[0] = 325;
        meeting.lock().unwrap().sent_ms[0] = 100;
        let (send, release) = tokio::sync::oneshot::channel();
        let wait = finish_dictation(
            async { (Err("offline".into()), Some(vec![1])) },
            release,
            &worker,
            &meeting,
        );
        tokio::pin!(wait);
        assert!(futures_util::poll!(&mut wait).is_pending());
        drop(send);
        let (text, clip) = wait.await;
        assert!(text.unwrap().is_empty() && clip.is_none());
        assert_eq!(meeting.lock().unwrap().sent_ms[0], 425);
    }

    #[tokio::test]
    async fn private_reading_falls_back_on_failure_or_timeout() {
        let deadline = Duration::from_millis(5);
        assert_eq!(
            check_clip(async { Ok("jabłko rower zegar".into()) }, deadline)
                .await
                .as_deref(),
            Some("jabłko rower zegar")
        );
        assert!(
            check_clip(async { Err("offline".into()) }, deadline)
                .await
                .is_none()
        );
        assert!(check_clip(std::future::pending(), deadline).await.is_none());
    }

    #[test]
    fn answer_and_rejected_operations_are_both_visible() {
        let feedback = command_result(
            Some("Forty.".into()),
            &json!({"note_ops":[{"status":"ok"},{"status":"invalid","message":"Unknown section"}],"board_ops":{"status":"error","code":"save_failed"}}),
        );
        assert!(
            feedback.contains("Forty.")
                && feedback.contains("Unknown section")
                && feedback.contains("save_failed")
                && feedback.contains('1')
        );
    }
}
