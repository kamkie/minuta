use super::actions::entries;
use super::settings::{PROVIDERS, brand, language, language_matches, norm};
use super::view::{column, heading, left_row, row};
use super::*;
impl Desktop {
    pub(super) fn menu(
        &self,
        choice: fn(String) -> A,
        current: &str,
        options: Vec<(&str, String)>,
        cx: &Context<Self>,
    ) -> Div {
        let key = format!("{:?}", choice(String::new()));
        let enabled = !matches!(
            choice(String::new()),
            A::Profile(_) | A::Speech(_) | A::Delay(_) | A::KeyAccount(_)
        ) || self.idle();
        let label = options
            .iter()
            .find(|(k, _)| *k == current)
            .map_or(current, |o| o.1.as_str());
        let trigger = Button::new(format!("choose-{key}"))
            .label(label.to_owned())
            .w_full()
            .dropdown_caret(true)
            .disabled(!enabled);
        let view = cx.entity().downgrade();
        let options = options
            .into_iter()
            .map(|(k, v)| (choice(k.to_owned()), v, current == k))
            .collect::<Vec<_>>();
        column().flex_shrink_0().child(
            gpui_kit::component::popover::Popover::new(format!("options-{key}"))
                .trigger(trigger)
                .open(enabled && self.ui.menu == key)
                .on_open_change(cx.listener(move |v, open, _, cx| {
                    if *open && enabled {
                        v.ui.menu = key.clone();
                    } else if v.ui.menu == key {
                        v.ui.menu.clear();
                    }
                    cx.notify()
                }))
                .content(move |_, _, _| {
                    column()
                        .id("options")
                        .min_w(px(210.))
                        .max_w(px(420.))
                        .max_h(px(320.))
                        .children(options.iter().map(|(action, label, selected)| {
                            let action = action.clone();
                            let view = view.clone();
                            Button::new(format!("{action:?}"))
                                .small()
                                .ghost()
                                .selected(*selected)
                                .toggled(*selected)
                                .accessibility_label(label.clone())
                                .w_full()
                                .child(left_row().child(div().truncate().child(label.clone())))
                                .on_click(move |_, w, cx| {
                                    let _ = view.update(cx, |v, cx| {
                                        v.ui.menu.clear();
                                        v.click(action.clone(), w, cx)
                                    });
                                })
                        }))
                        .overflow_y_scrollbar()
                }),
        )
    }

    fn account(&self, keys: bool, cx: &Context<Self>) -> Div {
        let mut choices = vec![
            ("personal", t("Personal").into()),
            ("work", t("Work").into()),
        ];
        if !keys {
            choices.insert(0, ("", t("Choose an account").into()));
        }
        self.menu(
            if keys { A::KeyAccount } else { A::Profile },
            if keys {
                &self.ui.key_profile
            } else {
                &self.prefs.account
            },
            choices,
            cx,
        )
    }
    pub(super) fn audio(&self, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let mut d = column().gap_2().flex_shrink_0().child(self.small(t(
            "Select one or more devices. Minuta mixes each group into one channel.",
        )));
        for mic in [true, false] {
            d = d.child(
                row()
                    .justify_between()
                    .mt_2()
                    .child(heading(
                        t(if mic {
                            "Microphones · Me"
                        } else {
                            "Computer audio · Others"
                        }),
                        c.muted_foreground,
                    ))
                    .when(mic, |d| d.child(self.button(A::Refresh, t("Refresh"), cx))),
            );
            for (n, (key, title, _)) in self.devices.iter().enumerate().filter(|(_, r)| r.2 == mic)
            {
                d = d.child(self.check(
                    A::Device(n),
                    title.clone(),
                    self.ui.devices.contains(key),
                    self.busy.is_none(),
                    cx,
                ));
            }
        }
        if self
            .ui
            .devices
            .iter()
            .any(|id| !self.devices.iter().any(|d| d.0 == *id))
        {
            d = d.child(self.small(t("Device disconnected. Choose available sources.")));
        }
        d.child(self.small(t(
            "Select the output used by Teams. All sounds on the selected outputs will be recorded.",
        )))
        .child(
            self.button(A::ApplyAudio, t("Apply"), cx)
                .primary()
                .h(px(40.)),
        )
    }
    pub(super) fn keys(&self, cx: &Context<Self>) -> Div {
        let mut d = column()
            .gap_2p5()
            .flex_shrink_0()
            .child(self.account(true, cx));
        for (i, (key, label)) in PROVIDERS.iter().enumerate() {
            let status = self.accounts[&self.ui.key_profile][i]
                .as_str()
                .filter(|v| !v.is_empty())
                .unwrap_or(t("no key"));
            let field = match *key {
                "claude" => "claude_key",
                "gemini" => "gemini_key",
                _ => "openai_key",
            };
            d = d
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("{label} · {status}")),
                )
                .child(
                    Input::new(&self.fields[field]).aria_label(format!("{}{label}", t("Key for "))),
                )
                .child(
                    row()
                        .gap_1p5()
                        .child(
                            self.control(A::SaveKey(key), t("Save"), true, self.idle(), cx)
                                .child(t("Save")),
                        )
                        .when(status == "Windows", |r| {
                            r.child(
                                self.control(
                                    A::RemoveKey(key),
                                    t("Remove"),
                                    false,
                                    self.idle(),
                                    cx,
                                )
                                .child(t("Remove")),
                            )
                        }),
                );
        }
        d
    }
    fn model_picker(&self, cx: &Context<Self>) -> Div {
        let mut d = column()
            .gap_2()
            .flex_shrink_0()
            .child(
                row()
                    .justify_between()
                    .child(self.button(A::Picker(""), t("Back"), cx))
                    .child(self.button(A::Models, t("Refresh"), cx)),
            )
            .child(self.field(
                "model_search",
                t(if self.ui.picker == "browse" {
                    "Search provider models"
                } else {
                    "Search or enter a model ID"
                }),
            ));
        let mut services = row().flex_wrap().gap_1().child(
            self.button(A::Provider("all"), t("All"), cx)
                .when(self.provider == "all", |b| b.primary()),
        );
        for (key, label) in PROVIDERS {
            if !self.configured_services().any(|k| k == key) {
                continue;
            }
            services = services.child(
                self.button(A::Provider(key), label, cx)
                    .when(key == self.provider, |b| b.primary())
                    .px_1p5(),
            );
        }
        if self.configured_services().count() > 1 {
            d = d.child(services);
        }
        if self.ui.picker == "browse" {
            let mut tabs = row().flex_wrap();
            for (key, label) in [
                ("all", "All"),
                ("analysis", "Analysis"),
                ("speech", "Transcript"),
                ("other", "Other"),
            ] {
                tabs = tabs.child(
                    self.button(A::Kind(key), t(label), cx)
                        .when(self.ui.filter == key, |b| b.primary())
                        .px_1(),
                );
            }
            d = d.child(tabs);
        }
        if self.ui.loading.is_some() {
            d = d.child(self.small(t("Loading models…")));
        }
        if !self.ui.catalog_error.is_empty() {
            d = d.child(self.small(self.ui.catalog_error.clone()));
        }
        let raw = self.get("model_search", cx);
        let browse = self.ui.picker == "browse";
        let mut last = None;
        let choices = self.model_choices(cx);
        let empty = choices.is_empty();
        for (id, kind, group) in choices {
            let name = if group < 2 {
                t("Selected and recommended")
            } else {
                brand(id)
            };
            if last != Some(name) {
                d = d.child(self.small(name));
                last = Some(name);
            }
            let choose = if browse {
                kind == "speech" && self.idle()
            } else {
                kind == "analysis"
            };
            let cost = &self.prices["text"][id];
            let subtitle = if let Some(rate) = self.prices["audio"][id]["rate"].as_f64() {
                format!("{} · {rate} USD/min", brand(id))
            } else if !cost.is_null() {
                format!(
                    "{} · {} / {} USD · 1M",
                    brand(id),
                    cost["input"],
                    cost["output"]
                )
            } else {
                format!(
                    "{} · {}",
                    brand(id),
                    t(match kind {
                        "speech" => "Transcript",
                        "analysis" => "Analysis",
                        _ => "Other",
                    })
                )
            };
            d = d.child(
                self.control(
                    A::Choose(id.to_owned()),
                    id.to_owned(),
                    group == 0,
                    choose,
                    cx,
                )
                .h(px(54.))
                .child(left_row().child(self.captioned(
                    if group == 0 {
                        format!("✓ {id}")
                    } else {
                        id.to_owned()
                    },
                    subtitle,
                ))),
            );
        }
        if self.prefs.account.is_empty() {
            d = d.child(self.small(t("Choose an API account.")));
        } else if !browse && raw.trim().eq_ignore_ascii_case("whisper") {
            d = d.child(self.small(t("Whisper is for transcription only.")));
        } else if !browse
            && settings::custom_id(raw.trim())
            && !self.models.contains_key(raw.trim())
        {
            d = d.child(self.button(
                A::CustomModel,
                format!("{}{}", t("Use custom ID · "), raw.trim()),
                cx,
            ));
        } else if empty && self.ui.loading.is_none() {
            d = d.child(self.small(t(if browse {
                "No matching provider models."
            } else {
                "No matching models. Enter a custom model ID."
            })));
        }
        if !self.prefs.account.is_empty() && self.configured_services().next().is_none() {
            d = d.child(self.button(A::Panel(Page::Keys), t("Set API key"), cx));
        }

        d
    }
    pub(super) fn models_panel(&self, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let p = &self.prefs;
        if !self.ui.picker.is_empty() {
            return self.model_picker(cx);
        }
        let speech = self.get("speech", cx);
        let mut options = vec![
            ("gpt-live-transcribe", "OpenAI · gpt-live-transcribe".into()),
            (
                "gpt-transcribe",
                t("OpenAI · gpt-transcribe (per phrase)").into(),
            ),
            (
                "gemini-transcribe-live-1",
                "Gemini · gemini-transcribe-live-1".into(),
            ),
            (
                "gemini-3.5-transcribe-live",
                "Gemini · gemini-3.5-transcribe-live".into(),
            ),
            ("whisper", t("Whisper · local, per phrase").into()),
        ];
        if !options.iter().any(|o| o.0 == speech) {
            options.insert(0, (&speech, format!("{} · {speech}", t("Saved selection"))));
        }
        let mut d = column()
            .gap_2()
            .flex_shrink_0()
            .child(t("API account"))
            .child(self.account(false, cx))
            .child(t("Transcript"))
            .child(self.menu(A::Speech, &speech, options, cx));
        if speech != "whisper" {
            let info = &self.prices["audio"][&speech];
            let mut labels = vec![];
            if let Some(rate) = info["rate"].as_f64() {
                labels.push(format!("{rate:.6} {}", t("USD/min per channel")));
                if info["live"] != true {
                    labels.push(t("Built-in rates").into());
                }
            } else {
                labels.push(t("unpriced").into());
            }
            if self.models.keys().any(|id| brand(id) == brand(&speech)) {
                labels.push(
                    t(if self.models.get(&speech) == Some(&"speech") {
                        "Listed by provider"
                    } else {
                        "Not listed by provider"
                    })
                    .into(),
                );
            }
            d = d.child(self.small(labels.join(" · ")));
        }
        d = d.child(self.button(A::Picker("browse"), t("Browse all provider models"), cx));
        if speech.starts_with("gpt-") && speech.contains("live") {
            d=d.child(t("Latency")).child(self.menu(A::Delay,&self.get("delay",cx),[("minimal","Minimal"),("low","Low"),("medium","Medium"),("high","High · more context"),("xhigh","Highest")].map(|(k,v)|(k,t(v).into())).to_vec(),cx))
          .child(self.small(t("For multilingual meetings, start with medium latency. Higher latency gives the model more context before it displays text.")));
        }
        d = d.child(self.field("context", t("Meeting context")));
        if speech.starts_with("gpt-") || speech == "whisper" {
            d = d.child(self.toggle(Flag::Adaptive, t("Detect quiet speech"), p.adaptive, cx));
        }
        if self.recording {
            let reason = t(
                "Speaker settings are locked while recording or paused. Stop recording to change them.",
            );
            d = d.child(
                div()
                    .id("speaker-settings-locked")
                    .test_support()
                    .aria_label(reason)
                    .text_xs()
                    .line_height(px(18.))
                    .rounded_md()
                    .bg(c.secondary)
                    .p_2()
                    .child(reason),
            );
        }
        let installed = self.accounts["voices"] == true;
        d = d
            .child(self.toggle(Flag::Teams, t("Speaker names from the Teams transcript"), p.teams, cx))
            .child(self.small(t("Open the transcript in Teams to match names to speech.")))
            .child(self.check(
                A::Toggle(Flag::Voices),
                t("Local speaker detection · pyannote").into(),
                p.voices && installed,
                !self.recording && installed,
                cx,
            ))
            .child(self.small(t(if installed {
                "Numbers voices in computer audio after a few seconds. Teams names and manual edits take priority."
            } else {
                "Run pyannote.ps1 to install speaker detection, then restart Minuta."
            })))
            .child(self.check(A::Pair, t("One-on-one").into(), self.ui.pair, self.idle(), cx));
        if self.ui.pair {
            d = d.child(self.field("pair", t("Remote speaker")));
        }
        if speech.starts_with("gpt-") {
            d = d.child(self.toggle(
                Flag::AutoRepair,
                t("Repair transcript before generating notes"),
                p.auto_repair,
                cx,
            ));
        }
        d = d
            .child(heading(t("Meeting analysis"), c.muted_foreground).mt_3())
            .child(self.toggle(
                Flag::Analysis,
                t("Hints, questions and summaries"),
                p.analysis,
                cx,
            ));
        if p.analysis {
            for (id, title) in [
                ("memory_model", "Conversation analysis"),
                ("hint_model", "Hints"),
                ("ask_model", "Questions during and after meetings"),
                ("summary_model", "Live notes"),
                ("final_model", "Final summary"),
            ] {
                let value = self.get(id, cx);
                let label = if value.is_empty() {
                    t("Choose a model").to_owned()
                } else {
                    format!("{} · {value}", brand(&value))
                };
                d = d
                    .child(
                        div()
                            .mt_2()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t(title)),
                    )
                    .child(self.button(A::Picker(id), label, cx).dropdown_caret(true));
                if id == "memory_model" {
                    d=d.child(self.small(t("Analysis reads new turns before hints. Both models incur charges. On demand runs both manually.")));
                }
            }
        }
        if let Some(reason) = self.needs(cx) {
            d = d.child(self.small(reason));
        }
        d.child(
            self.button(A::Panel(Page::Keys), t("Set up API keys"), cx)
                .primary(),
        )
    }
    pub(super) fn terms(&self, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let mut d = column().gap_2().flex_shrink_0();
        let cfg = self.config(cx);
        for (key, label, mode) in [
            ("lang-mode", "Spoken languages", &self.prefs.lang_mode),
            ("term-mode", "Vocabulary", &self.prefs.term_mode),
        ] {
            d = d
                .child(heading(t(label), c.muted_foreground))
                .child(self.menu(
                    if key == "lang-mode" {
                        A::LangMode
                    } else {
                        A::TermMode
                    },
                    mode,
                    vec![
                        ("auto", t("Add automatically").into()),
                        ("suggest", t("Suggest").into()),
                        ("off", t("Manual only").into()),
                    ],
                    cx,
                ));
            if key == "lang-mode" {
                let mut tags = row().gap_1().flex_wrap();
                for (i, code) in cfg.languages.iter().enumerate() {
                    tags = tags.child(
                        self.button(A::LangRemove(i), format!("{}  ×", language(code)), cx)
                            .bg(c.secondary)
                            .h(px(27.)),
                    );
                }
                d = d.child(tags);
                if cfg.model.starts_with("gpt-")
                    && ["pl", "en"]
                        .iter()
                        .all(|s| cfg.languages.iter().any(|v| v == s))
                {
                    d = d.child(self.toggle(
                        Flag::Polish,
                        t("Mainly Polish with switches to English"),
                        self.prefs.polish_context,
                        cx,
                    ));
                }
                d = d.child(self.field("language_search", t("Find a language")));
                let query = self.get("language_search", cx);
                if !query.trim().is_empty() {
                    for (id, _, _) in language_matches(&query) {
                        d = d.child(
                            self.control(A::LanguageAdd(id), language(id), false, true, cx)
                                .child(left_row().child(format!("{} · {id}", language(id)))),
                        );
                    }
                }
            } else {
                d = d.child(
                    row()
                        .gap_1p5()
                        .child(div().min_w_0().flex_1().child(
                            Input::new(&self.fields["term_input"]).aria_label(t("Add terms")),
                        ))
                        .child(self.button(A::TermAdd, t("Add"), cx).primary()),
                );
                let query = norm(&self.get("term_filter", cx));
                let words = entries(&self.get("words", cx));
                if !words.is_empty() {
                    d = d.child(self.field("term_filter", t("Search vocabulary")));
                    let mut filtered = words
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| norm(s).contains(&query))
                        .collect::<Vec<_>>();
                    filtered.sort_by_cached_key(|(_, s)| norm(s));
                    d = d.child(self.small(format!("{} / {}", filtered.len(), words.len())));
                    if words.len() > 1000 && cfg.model.starts_with("gemini") {
                        d=d.child(self.small(t("Gemini transcription uses the first 1,000 terms added. The remaining terms stay in your vocabulary.")));
                    }
                    for (i, word) in filtered {
                        d = d.child(
                            row()
                                .child(div().flex_1().child(word.clone()))
                                .child(self.button(A::TermRemove(i), "×", cx)),
                        );
                    }
                }
            }
        }
        for (i, (_, word)) in self.session.learned.iter().enumerate() {
            d = d.child(self.button(
                A::Forget(i),
                format!("{}{}{}", t("Added "), word, t(" · Undo")),
                cx,
            ));
        }
        for (i, word) in self.pending_terms(cx) {
            d = d.child(
                row()
                    .child(div().flex_1().child(word))
                    .child(self.button(A::Add(i), t("Add"), cx))
                    .child(self.button(A::Ignore(i), t("Skip"), cx)),
            );
        }
        d
    }
    pub(super) fn prompts(&self, cx: &Context<Self>) -> Div {
        let mut d = column().gap_2().flex_shrink_0().child(self.toggle(
            Flag::Metrics,
            t("Show live costs, response times and audio levels"),
            self.prefs.metrics,
            cx,
        ));
        for (id, label) in [
            ("hint", "Hints"),
            ("ask", "Questions"),
            ("summary", "Live notes"),
            ("final", "Full notes"),
        ] {
            let open = self.ui.prompt.split_whitespace().any(|p| p == id);
            let model = self.get(&format!("{id}_model"), cx);
            d = d.child(
                self.control(A::Prompt(id), t(label), open, true, cx)
                    .h(px(58.))
                    .child(
                        left_row()
                            .child(if open { "⌄" } else { "›" })
                            .child(self.captioned(t(label), model)),
                    ),
            );
            if open {
                if id == "hint" || id == "summary" {
                    let values = if id == "hint" {
                        vec!["3", "5", "8", "15", "30", "0"]
                    } else {
                        vec!["20", "40", "45", "90", "120", "180", "300", "600", "0"]
                    };
                    d = d.child(t("Frequency")).child(
                        self.menu(
                            if id == "hint" {
                                A::HintTime
                            } else {
                                A::NoteTime
                            },
                            &self.get(&format!("{id}_seconds"), cx),
                            values
                                .into_iter()
                                .map(|n| {
                                    (
                                        n,
                                        if n == "0" {
                                            t("On demand").into()
                                        } else {
                                            format!("{} {n} s", tr("Every", "Co"))
                                        },
                                    )
                                })
                                .collect(),
                            cx,
                        ),
                    );
                }
                if id == "final" {
                    d = d.child(self.toggle(
                        Flag::Final,
                        t("Summarize when the meeting ends"),
                        self.prefs.final_notes,
                        cx,
                    ));
                }
                let key = format!("{id}_prompt");
                d = d
                    .child(
                        Textarea::new(&self.areas[key.as_str()])
                            .h(px(130.))
                            .aria_label(t(label)),
                    )
                    .child(self.button(A::Reset(key.to_owned()), t("Restore defaults"), cx));
                if id == "hint" {
                    d=d.child(self.toggle(Flag::UseQa,t("Use the latest question and answer in hints"),self.prefs.use_qa,cx))
               .child(self.toggle(Flag::Listen,t("Suggest follow-ups while listening"),self.prefs.listen,cx))
               .child(self.small(t("Uses live captions during long turns. Additional hints can increase API costs.")));
                }
            }
        }
        d
    }
}
